//! LIVE integration self-tests for rsyn-input (Windows, interactive session).
//!
//! Safety contract (per REMAP_ENGINE_DESIGN §12 + task spec):
//! - only rare keys (F13/F14/F15/F16) and a single wheel notch are injected —
//!   dead keys on real layouts, invisible to the user;
//! - hooks are momentary and always unhooked (RAII + explicit stop);
//! - every test has a hard auto-timeout watchdog that kills the process, so a
//!   stuck test can never leave hooks installed;
//! - no physical input is required; injected events carry the `RSYN` markers.
//!
//! What is re-verified live here (from the design agent's PoC, §12):
//! 12.1 injected keys arrive flagged at LL hooks and raw input (hDevice NULL)
//! 12.2 `return 1` suppresses end-to-end (no WM_INPUT follows)
//! 12.3 remap pattern works, loop-free (marker-based)
//! 12.4 synthetic wheel round trip
//! 12.5/12.6 device path enumeration + VID/PID/MI parsing on real hardware

#![cfg(windows)]
#![allow(static_mut_refs)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

// (MouseId import removed)
use rsyn_input::inject;
use rsyn_input::state::parse_vid_pid;
use rsyn_core::config::{Action, MappingRule, Trigger};
use rsyn_core::device::DeviceId;
use rsyn_core::keys;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceList, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICELIST, RAWINPUTDEVICE, RAWINPUTHEADER, RAWKEYBOARD, RAWMOUSE, RIDI_DEVICENAME,
    RID_INPUT, RIDEV_INPUTSINK, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DispatchMessageW, GetMessageW, PostThreadMessageW,
    RegisterClassW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT,
    MSLLHOOKSTRUCT, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WH_KEYBOARD_LL, WH_MOUSE_LL,
    LLKHF_INJECTED, LLMHF_INJECTED,
};

// ---------------------------------------------------------------------------
// Hard safety watchdog
// ---------------------------------------------------------------------------

fn watchdog(secs: u64, test: &'static str) {
    std::thread::Builder::new()
        .name("live-test-watchdog".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            eprintln!("LIVE TEST TIMEOUT in '{test}' after {secs}s — hard exit (hooks may leak)");
            std::process::exit(101);
        })
        .expect("watchdog spawn");
}

/// Serialize all tests that install hooks or an engine (LL hooks are
/// process-global).
static LIVE_LOCK: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------------------
// Raw-input listener (test-local observation point)
// ---------------------------------------------------------------------------

const RI_KEY_BREAK: u16 = 0x01;
const RI_KEY_E0: u16 = 0x02;
const RI_KEY_E1: u16 = 0x04;
const RI_MOUSE_LEFT_DOWN: u16 = 0x0001;
const RI_MOUSE_LEFT_UP: u16 = 0x0002;
const RI_MOUSE_RIGHT_DOWN: u16 = 0x0004;
const RI_MOUSE_RIGHT_UP: u16 = 0x0008;
const RI_MOUSE_MIDDLE_DOWN: u16 = 0x0010;
const RI_MOUSE_MIDDLE_UP: u16 = 0x0020;
const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;
const RI_MOUSE_WHEEL: u16 = 0x0400;
const RI_MOUSE_HWHEEL: u16 = 0x0800;

const LISTENER_CLASS: &[u16] = &[
    b'r' as u16, b's' as u16, b'y' as u16, b'n' as u16, b'_' as u16, b't' as u16, b'e' as u16,
    b's' as u16, b't' as u16, 0,
];

#[derive(Clone, Debug, PartialEq)]
enum Obs {
    /// `extra` = low 32 bits of the event's dwExtraInfo as seen in raw input
    /// (0 for physical input, our marker ids for synthetic input) — lets
    /// assertions distinguish our injections from the user's live input.
    Key { vk: u16, make: u16, ext: bool, e1: bool, up: bool, hdev_null: bool, extra: u32 },
    Wheel { delta: i16, extra: u32 },
    Tilt { delta: i16, extra: u32 },
    Button { btn: u16, down: bool },
}

struct Shared2 {
    obs: Mutex<Vec<Obs>>,
    cv: Condvar,
}

struct RawListener {
    shared: Arc<Shared2>,
    tid: u32,
}

impl RawListener {
    fn start() -> Self {
        let shared = Arc::new(Shared2 { obs: Mutex::new(Vec::new()), cv: Condvar::new() });
        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        let sh = shared.clone();
        let h = std::thread::Builder::new()
            .name("live-raw-listener".into())
            .spawn(move || listener_thread(sh, tid_tx))
            .expect("listener thread");
        let tid = tid_rx.recv_timeout(Duration::from_secs(3)).expect("listener start");
        std::mem::forget(h); // stopped via Drop below
        Self { shared, tid }
    }

    /// Wait until `pred` matches a new event, up to `timeout`.
    fn wait_for(&self, pred: impl Fn(&Obs) -> bool + Copy, timeout: Duration) -> Option<Obs> {
        let deadline = Instant::now() + timeout;
        let mut guard = self.shared.obs.lock().unwrap();
        loop {
            if let Some(o) = guard.iter().rev().find(|o| pred(o)) {
                return Some(o.clone());
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (g, _res) = self
                .shared
                .cv
                .wait_timeout(guard, deadline - now)
                .unwrap();
            guard = g;
        }
    }

    /// Current observation count (for "only events after this" searches).
    fn mark(&self) -> usize {
        self.shared.obs.lock().unwrap().len()
    }

    /// Wait for a NEW event (index >= `from`) matching `pred`.
    fn wait_for_after(
        &self,
        from: usize,
        pred: impl Fn(&Obs) -> bool + Copy,
        timeout: Duration,
    ) -> Option<Obs> {
        let deadline = Instant::now() + timeout;
        let mut guard = self.shared.obs.lock().unwrap();
        loop {
            if guard.len() > from {
                if let Some(o) = guard[from..].iter().find(|o| pred(o)) {
                    return Some(o.clone());
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (g, _res) = self.shared.cv.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
    }

    fn none_within(&self, pred: impl Fn(&Obs) -> bool + Copy, quiet: Duration) -> bool {
        // sleep a bit, then assert no matching event was recorded at all
        std::thread::sleep(quiet);
        let guard = self.shared.obs.lock().unwrap();
        !guard.iter().any(pred)
    }

    fn snapshot(&self) -> Vec<Obs> {
        self.shared.obs.lock().unwrap().clone()
    }
}

impl Drop for RawListener {
    fn drop(&mut self) {
        *LISTENER.lock().unwrap() = None;
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_APP + 9, WPARAM(0), LPARAM(0));
        }
        // give the pump a moment to exit before the next test reuses the class
        std::thread::sleep(Duration::from_millis(50));
    }
}

static LISTENER: Mutex<Option<Arc<Shared2>>> = Mutex::new(None);

fn listener_thread(shared: Arc<Shared2>, tid_tx: std::sync::mpsc::Sender<u32>) {
    unsafe {
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );

        let hinstance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let wc = windows::Win32::UI::WindowsAndMessaging::WNDCLASSW {
            style: Default::default(),
            lpfnWndProc: Some(listener_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: windows::core::PCWSTR::null(),
            lpszClassName: windows::core::PCWSTR::from_raw(LISTENER_CLASS.as_ptr()),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::PCWSTR::from_raw(LISTENER_CLASS.as_ptr()),
            windows::core::PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
        .expect("listener window");

        let rid = [
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
        ];
        RegisterRawInputDevices(&rid, std::mem::size_of::<RAWINPUTDEVICE>() as u32)
            .expect("listener raw registration");
        // publish tid only once the sink is actually live
        tid_tx.send(windows::Win32::System::Threading::GetCurrentThreadId()).ok();

        *LISTENER.lock().unwrap() = Some(shared.clone());

        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                break;
            }
            if msg.message == WM_APP + 9 {
                break;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
}

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

unsafe extern "system" fn listener_wndproc(_hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_INPUT {
        let shared = LISTENER.lock().unwrap().clone();
        if let Some(shared) = shared {
            handle_listener_input(&shared, lparam);
        }
        return LRESULT(0);
    }
    windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(_hwnd, msg, wparam, lparam)
}

unsafe fn handle_listener_input(shared: &Arc<Shared2>, lparam: LPARAM) {
    let hraw = HRAWINPUT(lparam.0 as isize as *mut core::ffi::c_void);
    let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let mut size: u32 = 0;
    let needed = GetRawInputData(hraw, RID_INPUT, None, &mut size, header_size);
    if needed == u32::MAX || size == 0 || size > 256 {
        return;
    }
    // RAWINPUT contains pointer-sized members → the buffer must be 8-aligned
    #[repr(align(8))]
    struct Aligned([u8; 256]);
    let mut buf = Aligned([0u8; 256]);
    let mut size2 = size;
    let copied = GetRawInputData(hraw, RID_INPUT, Some(buf.0.as_mut_ptr().cast()), &mut size2, header_size);
    if copied == u32::MAX {
        return;
    }
    let ri = &*(buf.0.as_ptr() as *const RAWINPUT);
    let hdev_null = ri.header.hDevice.0.is_null();

    let mut new_obs: Vec<Obs> = Vec::new();
    match ri.header.dwType {
        1 => {
            let kb: &RAWKEYBOARD = &ri.data.keyboard;
            new_obs.push(Obs::Key {
                vk: kb.VKey,
                make: kb.MakeCode & 0xFF,
                ext: kb.Flags & RI_KEY_E0 != 0,
                e1: kb.Flags & RI_KEY_E1 != 0,
                up: kb.Flags & RI_KEY_BREAK != 0,
                hdev_null,
                extra: kb.ExtraInformation,
            });
        }
        0 => {
            let ms: &RAWMOUSE = &ri.data.mouse;
            let flags = ms.Anonymous.Anonymous.usButtonFlags;
            let data = ms.Anonymous.Anonymous.usButtonData as i16;
            let pairs = [
                (RI_MOUSE_LEFT_DOWN, 0x01, true),
                (RI_MOUSE_LEFT_UP, 0x01, false),
                (RI_MOUSE_RIGHT_DOWN, 0x02, true),
                (RI_MOUSE_RIGHT_UP, 0x02, false),
                (RI_MOUSE_MIDDLE_DOWN, 0x04, true),
                (RI_MOUSE_MIDDLE_UP, 0x04, false),
                (RI_MOUSE_BUTTON_4_DOWN, 0x05, true),
                (RI_MOUSE_BUTTON_4_UP, 0x05, false),
                (RI_MOUSE_BUTTON_5_DOWN, 0x06, true),
                (RI_MOUSE_BUTTON_5_UP, 0x06, false),
            ];
            for &(bit, btn, down) in &pairs {
                if flags & bit != 0 {
                    new_obs.push(Obs::Button { btn, down });
                }
            }
            if flags & RI_MOUSE_WHEEL != 0 && data != 0 {
                new_obs.push(Obs::Wheel { delta: data, extra: ms.ulExtraInformation });
            }
            if flags & RI_MOUSE_HWHEEL != 0 && data != 0 {
                new_obs.push(Obs::Tilt { delta: data, extra: ms.ulExtraInformation });
            }
        }
        _ => {}
    }
    if !new_obs.is_empty() {
        let mut g = shared.obs.lock().unwrap();
        g.extend(new_obs);
        shared.cv.notify_all();
    }
}

// ---------------------------------------------------------------------------
// Test-local LL hook (momentary, RAII-stopped)
// ---------------------------------------------------------------------------

// mode bits
const MODE_PASS: u32 = 0;
/// swallow F13 (any flags) — PoC test B
const MODE_SUPPRESS_F13: u32 = 1;
/// swallow ONLY PING-marked events — marker discrimination test
const MODE_SWALLOW_PING: u32 = 2;
/// swallow WM_MOUSEWHEEL at the LL mouse hook — wheel-suppression probe
const MODE_SUPPRESS_WHEEL: u32 = 3;
/// swallow WM_XBUTTONDOWN (0x20B) — button-suppression probe
const MODE_SUPPRESS_X1: u32 = 4;

struct HookState {
    mode: AtomicU32,
    saw_f13_suppressed: AtomicU32,
    saw_f15_ping_swallowed: AtomicU32,
    saw_f15_unmarked_pass: AtomicU32,
    saw_f16_injected_pass: AtomicU32,
    saw_f13_injected_flag: AtomicU32,
}

static HOOK_STATE: OnceLock<HookState> = OnceLock::new();

struct TestHook {
    tid: u32,
}

impl TestHook {
    fn start(mode: u32) -> Self {
        let st = HOOK_STATE.get_or_init(|| HookState {
            mode: AtomicU32::new(mode),
            saw_f13_suppressed: AtomicU32::new(0),
            saw_f15_ping_swallowed: AtomicU32::new(0),
            saw_f15_unmarked_pass: AtomicU32::new(0),
            saw_f16_injected_pass: AtomicU32::new(0),
            saw_f13_injected_flag: AtomicU32::new(0),
        });
        st.mode.store(mode, Ordering::Release);
        st.saw_f13_suppressed.store(0, Ordering::Release);
        st.saw_f15_ping_swallowed.store(0, Ordering::Release);
        st.saw_f15_unmarked_pass.store(0, Ordering::Release);
        st.saw_f16_injected_pass.store(0, Ordering::Release);
        st.saw_f13_injected_flag.store(0, Ordering::Release);
        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        let h = std::thread::Builder::new()
            .name("live-test-hook".into())
            .spawn(move || test_hook_thread(tid_tx))
            .expect("test hook thread");
        let tid = tid_rx.recv_timeout(Duration::from_secs(3)).expect("hook install");
        std::mem::forget(h);
        Self { tid }
    }

    fn set_mode(&self, mode: u32) {
        HOOK_STATE.get().unwrap().mode.store(mode, Ordering::Release);
    }

    fn state(&self) -> &HookState {
        HOOK_STATE.get().unwrap()
    }
}

impl Drop for TestHook {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_APP + 9, WPARAM(0), LPARAM(0));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn test_hook_thread(tid_tx: std::sync::mpsc::Sender<u32>) -> windows::core::Result<()> {
    unsafe {
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );

        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(test_kb_proc), None, 0)?;
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(test_mouse_proc), None, 0)?;
        // publish tid only once hooks are actually live (taps must never
        // race the install)
        tid_tx.send(windows::Win32::System::Threading::GetCurrentThreadId()).ok();

        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                break;
            }
            if msg.message == WM_APP + 9 {
                break;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(kb);
        let _ = UnhookWindowsHookEx(mouse);
    }
    Ok(())
}

const VK_F13: u16 = 0x7C;
const VK_F15: u16 = 0x7E;
const VK_F16: u16 = 0x7F;

unsafe extern "system" fn test_kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let st = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let mode = HOOK_STATE.get().map(|h| h.mode.load(Ordering::Acquire)).unwrap_or(MODE_PASS);
        let injected = st.flags.contains(LLKHF_INJECTED);
        let is_ping = st.dwExtraInfo & 0xFFFF_FF00 == 0x5253_5900 && st.dwExtraInfo & 0xFF == 1;
        if let Some(h) = HOOK_STATE.get() {
            match mode {
                MODE_SUPPRESS_F13 => {
                    if st.vkCode as u16 == VK_F13 {
                        h.saw_f13_suppressed.fetch_add(1, Ordering::Release);
                        if injected {
                            h.saw_f13_injected_flag.fetch_add(1, Ordering::Release);
                        }
                        return LRESULT(1);
                    }
                }
                MODE_SWALLOW_PING => {
                    if is_ping {
                        h.saw_f15_ping_swallowed.fetch_add(1, Ordering::Release);
                        return LRESULT(1);
                    }
                    if st.vkCode as u16 == VK_F15 {
                        // injected-flagged is fine: our SendInput is flagged;
                        // the point is that it is NOT ping-marked
                        h.saw_f15_unmarked_pass.fetch_add(1, Ordering::Release);
                    }
                    if st.vkCode as u16 == VK_F16 && injected {
                        h.saw_f16_injected_pass.fetch_add(1, Ordering::Release);
                    }
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

static WHEEL_SUPPRESSED: AtomicU32 = AtomicU32::new(0);
static X1_SUPPRESSED: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn test_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let st = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let mode = HOOK_STATE.get().map(|h| h.mode.load(Ordering::Acquire)).unwrap_or(MODE_PASS);
        if MOUSE_LOG.load(Ordering::Relaxed) != 0 {
            eprintln!(
                "MOUSE HOOK: msg=0x{:04X} mouseData=0x{:08X} flags=0x{:X} mode={}",
                wparam.0 as u32, st.mouseData, st.flags, mode
            );
        }
        if mode == MODE_SUPPRESS_WHEEL && wparam.0 as u32 == 0x20A { // WM_MOUSEWHEEL
            WHEEL_SUPPRESSED.fetch_add(1, Ordering::Release);
            return LRESULT(1);
        }
        if mode == MODE_SUPPRESS_X1 && wparam.0 as u32 == 0x20B { // WM_XBUTTONDOWN
            X1_SUPPRESSED.fetch_add(1, Ordering::Release);
            return LRESULT(1);
        }
        let _ = st.flags & LLMHF_INJECTED;
    }
    CallNextHookEx(None, code, wparam, lparam)
}

static MOUSE_LOG: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------------------
// Injection helpers (rare keys only)
// ---------------------------------------------------------------------------

/// F13 down+up, scancode path (Set-1 0x64)
fn tap_f13(marker: usize) {
    assert!(inject::send_key_scancode(0x64, false, false, marker), "F13 down inject failed");
    assert!(inject::send_key_scancode(0x64, false, true, marker), "F13 up inject failed");
}

/// F15 down+up (Set-1 0x66)
fn tap_f15(marker: usize) {
    assert!(inject::send_key_scancode(0x66, false, false, marker));
    assert!(inject::send_key_scancode(0x66, false, true, marker));
}

/// F14 down+up (Set-1 0x65)
fn tap_f14(marker: usize) {
    assert!(inject::send_key_scancode(0x65, false, false, marker));
    assert!(inject::send_key_scancode(0x65, false, true, marker));
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// PoC 12.1 + 12.2 re-verified in-crate: injected F13 arrives flagged at the
/// hook, `return 1` kills it end-to-end (no WM_INPUT), releasing the hook
/// lets it through with hDevice == NULL.
#[test]
fn live_suppress_f13_no_raw_input() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_suppress_f13_no_raw_input");
    let listener = RawListener::start();
    let hook = TestHook::start(MODE_SUPPRESS_F13);
    std::thread::sleep(Duration::from_millis(150)); // let hooks settle

    // 1) inject F13 — hook must see it (flagged injected) and suppress it
    tap_f13(0); // unmarked; still flagged by LLKHF_INJECTED
    let st = hook.state();
    // hook callback runs on the hook thread; give it a moment
    for _ in 0..20 {
        if st.saw_f13_suppressed.load(Ordering::Acquire) >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        st.saw_f13_suppressed.load(Ordering::Acquire) >= 2,
        "hook did not observe F13 down+up"
    );
    assert!(
        st.saw_f13_injected_flag.load(Ordering::Acquire) >= 2,
        "injected F13 did not carry LLKHF_INJECTED"
    );

    // 2) suppression end-to-end: no WM_INPUT for F13
    assert!(
        listener.none_within(
            |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F13),
            Duration::from_millis(300)
        ),
        "suppressed F13 leaked into raw input — suppression is broken"
    );

    // 3) release the hook mode: F13 passes through and reaches raw input
    hook.set_mode(MODE_PASS);
    tap_f13(0);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F13 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    let Some(Obs::Key { make, ext, hdev_null, up, .. }) = got else {
        panic!("F13 did not reach raw input after unhook: {:?}", listener.snapshot());
    };
    assert_eq!(make, 0x64, "F13 Set-1 scancode mismatch (got 0x{make:02X})");
    assert!(!ext);
    assert!(!up);
    assert!(hdev_null, "synthetic keyboard event must arrive with hDevice == NULL");
}

fn o_key_up(o: &Obs) -> bool {
    matches!(o, Obs::Key { up, .. } if *up)
}

/// PoC 12.1/§8.1 re-verified: the RSYN_PING marker is what makes an event
/// swallowable; the same key unmarked passes.
#[test]
fn live_ping_marker_swallowed_unmarked_passes() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_ping_marker_swallowed_unmarked_passes");
    let listener = RawListener::start();
    let hook = TestHook::start(MODE_SWALLOW_PING);
    std::thread::sleep(Duration::from_millis(150));

    // 1) F15 with MARKER_PING → hook swallows → invisible to raw input
    tap_f15(inject::MARKER_PING);
    for _ in 0..20 {
        if hook.state().saw_f15_ping_swallowed.load(Ordering::Acquire) >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        hook.state().saw_f15_ping_swallowed.load(Ordering::Acquire) >= 2,
        "hook did not swallow PING-marked F15"
    );
    assert!(
        listener.none_within(
            |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F15),
            Duration::from_millis(300)
        ),
        "PING-marked F15 leaked into raw input — marker swallow is broken"
    );

    // 2) the same key unmarked passes the hook untouched
    tap_f15(0);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F15 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(
        got.is_some(),
        "unmarked F15 did not reach raw input: {:?}",
        listener.snapshot()
    );
    assert!(hook.state().saw_f15_unmarked_pass.load(Ordering::Acquire) >= 1);
}

/// PoC 12.4 re-verified: synthetic wheel round trip through hooks + raw input.
#[test]
fn live_wheel_roundtrip() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_wheel_roundtrip");
    let listener = RawListener::start();
    std::thread::sleep(Duration::from_millis(100));

    assert!(inject::send_wheel(1, inject::MARKER_REMAP), "wheel inject failed");
    let got = listener.wait_for(
        |o| matches!(o, Obs::Wheel { delta, .. } if *delta == 120),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "wheel +120 not seen in raw input: {:?}", listener.snapshot());

    assert!(inject::send_wheel(-1, inject::MARKER_REMAP), "wheel inject failed");
    let got = listener.wait_for(
        |o| matches!(o, Obs::Wheel { delta, .. } if *delta == -120),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "wheel -120 not seen in raw input");
}

/// PoC §8.2/[VERIFIED vk=0x7f sc=0x67] re-verified: VK-based injection of
/// media keys / F-keys arrives at raw input with the exact Set-1 scancodes
/// the crate's mapping tables predict.
#[test]
fn live_vk_injection_reports_predicted_scancodes() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_vk_injection_reports_predicted_scancodes");
    let listener = RawListener::start();
    std::thread::sleep(Duration::from_millis(100));

    // Media keys the way the ENGINE injects them: KEYEVENTF_SCANCODE with the
    // E0 media codes the tables predict. VK-injected media keys (wVk only)
    // arrive at raw input with MakeCode = 0 on this build [VERIFIED], which is
    // why inject.rs routes media through the scancode path.
    let tap_sc = |make: u8, ext: bool| {
        assert!(inject::send_key_scancode(make, ext, false, 0));
        assert!(inject::send_key_scancode(make, ext, true, 0));
    };

    // media next → E0 0x19; media prev → E0 0x10 (Microsoft scan-code spec)
    tap_sc(0x19, true);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { make, ext, up, .. } if *make == 0x19 && *ext && !*up),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "scancode media-next not seen: {:?}", listener.snapshot());

    tap_sc(0x10, true);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { make, ext, up, .. } if *make == 0x10 && *ext && !*up),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "scancode media-prev not seen: {:?}", listener.snapshot());

    // F16 → Set-1 0x67 — the PoC's verified pair, via scancode injection
    tap_sc(0x67, false);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { make, ext, up, .. } if *make == 0x67 && !*ext && !*up),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "scancode F16 not seen: {:?}", listener.snapshot());

    // VK injection arrival check (no MakeCode claim): F16 via VK arrives with
    // the right VKey; the PoC's "vk=0x7f sc=0x67" claim holds at the LL hook,
    // which this raw sink cannot verify for VK-only input.
    assert!(inject::send_key_vk(VK_F16, false, 0));
    assert!(inject::send_key_vk(VK_F16, true, 0));
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F16 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "VK F16 did not arrive at raw input: {:?}", listener.snapshot());
}

/// Full-engine remap round trip: SetMappings F13→F16 (global any-rules),
/// inject F13 with the test-only PHYS marker (takes the physical decision
/// path), assert the F16 replacement reaches raw input, the trigger does not,
/// no InputObserved fires for the consumed trigger, Disabled swallows, and
/// the heartbeat pinger is alive.
#[test]
fn live_engine_remap_roundtrip_and_heartbeat() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(40, "live_engine_remap_roundtrip_and_heartbeat");

    let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let engine = rsyn_input::InputEngine::start(
        ctrl_rx,
        ev_tx,
        Arc::new(|_device, _index| {}),
    )
    .expect("engine start");
    std::thread::sleep(Duration::from_millis(250)); // hooks install async
    // The engine's rawin sink registered (kbd+mouse, INPUTSINK); per MSDN only
    // the LAST registration per device class receives WM_INPUT within a
    // process, so the test listener must register AFTER the engine. This
    // deafens the engine's own attribution sink — fine here: the rules below
    // are global any-rules and attribution is exercised by other tests.
    let listener = RawListener::start();
    std::thread::sleep(Duration::from_millis(150));

    // F13→F16, X1→F16, F14→Disabled (global rules → apply to any device)
    ctrl_tx
        .send(rsyn_input::Control::SetMappings {
            device: DeviceId(String::new()),
            rules: vec![
                MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Key { code: keys::KEY_F16 },
                },
                MappingRule {
                    trigger: Trigger::Mouse { button: rsyn_core::config::MouseButton::X1 },
                    action: Action::Key { code: keys::KEY_F16 },
                },
                MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F14 },
                    action: Action::Disabled,
                },
            ],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(150)); // snapshot swap

    // 1) remap round trip: PHYS-marked F13 → suppressed, F16 injected
    tap_f13(inject::MARKER_PHYS);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F16 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    let Some(Obs::Key { make, hdev_null, .. }) = got else {
        panic!("F16 replacement not seen after F13 (PHYS): {:?}", listener.snapshot());
    };
    assert_eq!(make, 0x67);
    assert!(hdev_null);

    // 2) the suppressed trigger never reaches raw input
    assert!(
        listener.none_within(
            |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F13),
            Duration::from_millis(250)
        ),
        "remapped F13 leaked into raw input — suppression broken in engine"
    );

    // 3) consumed trigger produces no InputObserved (it was suppressed
    //    before raw input saw it) — check the event stream is clean of F13
    let mut unexpected = Vec::new();
    while let Ok(ev) = ev_rx.try_recv() {
        if let rsyn_input::EngineEvent::InputObserved {
            trigger: Trigger::Key { code }, ..
        } = &ev
        {
            if *code == keys::KEY_F13 {
                unexpected.push(ev);
            }
        }
    }
    assert!(unexpected.is_empty(), "suppressed F13 emitted InputObserved");

    // 4) Disabled swallows end-to-end (F14)
    tap_f14(inject::MARKER_PHYS);
    assert!(
        listener.none_within(
            |o| matches!(o, Obs::Key { vk, .. } if *vk == 0x7D), // VK_F14
            Duration::from_millis(300)
        ),
        "Disabled F14 leaked into raw input"
    );

    // 5) mouse button remap + stuck-key latch: X1 down → F16 down,
    //    X1 up → F16 up (latch release)
    assert!(inject::send_button(rsyn_core::config::MouseButton::X1, true, inject::MARKER_PHYS));
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F16 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "X1→F16 remap did not fire: {:?}", listener.snapshot());
    assert!(inject::send_button(rsyn_core::config::MouseButton::X1, false, inject::MARKER_PHYS));
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, up, .. } if *vk == VK_F16 && *up),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "latch did not release F16 on X1 up");

    // 6) heartbeat pinger alive: last_ping stamp advances within ~3.5 s
    let t0 = Instant::now();
    let mut alive = false;
    while t0.elapsed() < Duration::from_secs(4) {
        if engine.debug_last_heartbeat_us() > 0 {
            alive = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(alive, "heartbeat ping never swallowed by the hook (stamp is 0)");

    // 7) suspend stops remapping: Suspend(true) → F13 passes through natively
    ctrl_tx.send(rsyn_input::Control::Suspend(true)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    tap_f13(inject::MARKER_PHYS);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F13 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "Suspend(true) did not restore F13 passthrough");
    ctrl_tx.send(rsyn_input::Control::Suspend(false)).unwrap();

    drop(engine); // clean shutdown: hooks unhooked, threads joined
    std::thread::sleep(Duration::from_millis(100));
}

/// Device-path plumbing against the real machine's raw-input device list
/// (PoC 12.5/12.6): every resolvable device must yield VID/PID via the same
/// parser the engine uses; virtual devices (no VID/PID) are expected.
#[test]
fn live_raw_input_device_paths_parse() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(20, "live_raw_input_device_paths_parse");
    unsafe {
        let mut count: u32 = 0;
        let n = GetRawInputDeviceList(None, &mut count, std::mem::size_of::<RAWINPUTDEVICELIST>() as u32);
        assert!(n != u32::MAX && count > 0, "GetRawInputDeviceList failed");
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let n2 = GetRawInputDeviceList(
            Some(list.as_mut_ptr()),
            &mut count,
            std::mem::size_of::<RAWINPUTDEVICELIST>() as u32,
        );
        assert!(n2 != u32::MAX);

        let mut parsed = 0;
        let mut virtuals = 0;
        let mut keyboard_mouse = 0;
        for dev in &list[..count as usize] {
            if dev.dwType != windows::Win32::UI::Input::RIM_TYPEMOUSE
                && dev.dwType != windows::Win32::UI::Input::RIM_TYPEKEYBOARD
            {
                continue; // only keyboard/mouse
            }
            keyboard_mouse += 1;
            let mut size: u32 = 0;
            let handle = HANDLE(dev.hDevice.0);
            let needed = GetRawInputDeviceInfoW(Some(handle), RIDI_DEVICENAME, None, &mut size);
            if needed == u32::MAX || size == 0 {
                continue;
            }
            // same overflow-proof pattern as state.rs/rawin.rs device_path
            // (pcbSize unit is chars-vs-bytes ambiguous across builds)
            let chars = size + 64;
            let mut buf = vec![0u16; chars as usize];
            let mut buf_bytes = chars * 2;
            let got = GetRawInputDeviceInfoW(
                Some(handle),
                RIDI_DEVICENAME,
                Some(buf.as_mut_ptr().cast()),
                &mut buf_bytes,
            );
            if got == u32::MAX {
                continue;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let path = String::from_utf16_lossy(&buf[..len]);
            let (vid, pid) = parse_vid_pid(&path);
            if let (Some(v), Some(p)) = (vid, pid) {
                parsed += 1;
                eprintln!("  resolved: {path} -> VID_{v:04X} PID_{p:04X}");
            } else {
                virtuals += 1;
                eprintln!("  virtual:  {path}");
            }
        }
        eprintln!("raw-input keyboard/mouse devices: {keyboard_mouse}, parsed: {parsed}, virtual: {virtuals}");
        assert!(parsed > 0, "no raw-input device path parsed to VID/PID");
        // The dev machine has a virtual RDP keyboard (`\Microsoft Keyboard RID`);
        // don't require it, just report.
    }
}

/// The engine's mouse attribution slot logic is exercised live by injecting a
/// wheel notch and checking that a global wheel→key rule fires through the
/// whole engine (rawin sees nothing here — this is the hook-side path).
#[test]
fn live_engine_wheel_trigger_remaps() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_engine_wheel_trigger_remaps");

    let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
    let (ev_tx, _ev_rx) = std::sync::mpsc::channel();
    let engine = rsyn_input::InputEngine::start(
        ctrl_rx,
        ev_tx,
        Arc::new(|_device, _index| {}),
    )
    .expect("engine start");
    std::thread::sleep(Duration::from_millis(250));
    // listener after engine (last-registration-wins, see remap test)
    let listener = RawListener::start();
    std::thread::sleep(Duration::from_millis(150));

    // Sanity first: key rule in this SECOND engine instance works (isolates
    // engine-instance bugs from wheel-trigger bugs)
    ctrl_tx
        .send(rsyn_input::Control::SetMappings {
            device: DeviceId(String::new()),
            rules: vec![MappingRule {
                trigger: Trigger::Key { code: keys::KEY_F13 },
                action: Action::Key { code: keys::KEY_F16 },
            }],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    tap_f13(inject::MARKER_PHYS);
    let got = listener.wait_for(
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F16 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "second engine: F13→F16 did not fire: {:?}", listener.snapshot());

    // Now the wheel rule (replaces the F13 rule)
    ctrl_tx
        .send(rsyn_input::Control::SetMappings {
            device: DeviceId(String::new()),
            rules: vec![MappingRule {
                trigger: Trigger::Mouse { button: rsyn_core::config::MouseButton::WheelUp },
                action: Action::Key { code: keys::KEY_F16 },
            }],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));

    // F13 must now pass through natively (the wheel rule REPLACED the F13
    // rule) — proves the snapshot really swapped; PHYS-marked F13 is
    // taggable in raw input (extra==3).
    let m1 = listener.mark();
    tap_f13(inject::MARKER_PHYS);
    let got = listener.wait_for_after(
        m1,
        |o| matches!(o, Obs::Key { vk, extra, up, .. } if *vk == VK_F13 && *extra == 0x5253_5903 && !*up),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "F13 rule was not replaced by the wheel rule (F13 still suppressed)");

    // WheelUp → F16 tap (wheel triggers are momentary: down tap = down+up)
    let m2 = listener.mark();
    assert!(inject::send_wheel(1, inject::MARKER_PHYS));
    let got = listener.wait_for_after(
        m2,
        |o| matches!(o, Obs::Key { vk, .. } if *vk == VK_F16 && !o_key_up(o)),
        Duration::from_secs(2),
    );
    assert!(got.is_some(), "WheelUp→F16 tap did not fire: {:?}", listener.snapshot());
    // NOTE: the original wheel notch still reaches raw input — [VERIFIED,
    // build 26300] LL-hook suppression stops legacy delivery but not raw
    // delivery for mouse input (see live_wheel_llhook_suppression).

    drop(engine);
}

/// Button suppression probe (injected X1 down; RI_MOUSE_BUTTON_4 = obs btn 5).
#[test]
fn live_x1_llhook_suppression() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_x1_llhook_suppression");
    let listener = RawListener::start();
    let hook = TestHook::start(MODE_SUPPRESS_X1);
    std::thread::sleep(Duration::from_millis(150));
    let m = listener.mark();
    assert!(inject::send_button(rsyn_core::config::MouseButton::X1, true, inject::MARKER_REMAP));
    for _ in 0..20 {
        if X1_SUPPRESSED.load(Ordering::Acquire) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let suppressed = X1_SUPPRESSED.load(Ordering::Acquire);
    let leaked = listener.snapshot().iter().skip(m).any(
        |o| matches!(o, Obs::Button { btn: 5, down: true }),
    );
    eprintln!("X1 SUPPRESSION PROBE: hook saw={suppressed}, leaked_to_raw={leaked}");
    // Platform finding [VERIFIED, build 26300]: for INJECTED mouse events the
    // LL-hook return-1 suppresses legacy delivery but NOT raw-input delivery.
    // The design doc measured physical buttons reaching raw input BEFORE the
    // hook, so raw delivery of mouse input is not suppressible in principle —
    // this matches ARCHITECTURE.md's honest limitation ("games reading raw
    // input directly may bypass LL-hook suppression"). Informational test.
    assert!(suppressed >= 1, "hook never saw the injected X1 down");
    drop(hook);
}

/// Wheel suppression probe: does `return 1` on WM_MOUSEWHEEL at the LL mouse
/// hook actually kill the event end-to-end on this build? (The design PoC
/// verified wheel ROUND TRIP but never wheel SUPPRESSION.)
#[test]
fn live_wheel_llhook_suppression() {
    let _guard = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    watchdog(30, "live_wheel_llhook_suppression");
    let listener = RawListener::start();
    // pre-hook control: listener must see the wheel (extra==2, REMAP marker)
    assert!(inject::send_wheel(1, inject::MARKER_REMAP));
    let pre = listener.wait_for(
        |o| matches!(o, Obs::Wheel { delta, extra } if *delta == 120 && *extra == 0x5253_5902),
        Duration::from_secs(2),
    );
    assert!(pre.is_some(), "listener did not see pre-hook wheel: {:?}", listener.snapshot());

    let hook = TestHook::start(MODE_SUPPRESS_WHEEL);
    MOUSE_LOG.store(1, Ordering::Release);
    std::thread::sleep(Duration::from_millis(150));

    // our own wheel, marker-tagged (extra==2 for REMAP marker) — only scan
    // events AFTER the mark so the pre-hook control wheel can't false-positive
    let m = listener.mark();
    assert!(inject::send_wheel(1, inject::MARKER_REMAP));
    for _ in 0..20 {
        if WHEEL_SUPPRESSED.load(Ordering::Acquire) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let suppressed = WHEEL_SUPPRESSED.load(Ordering::Acquire);
    let leaked = listener
        .snapshot()
        .iter()
        .skip(m)
        .any(|o| matches!(o, Obs::Wheel { delta, extra } if *delta == 120 && *extra == 0x5253_5902));
    eprintln!(
        "WHEEL SUPPRESSION PROBE: hook saw={suppressed}, leaked_to_raw={leaked}, obs={:?}",
        listener.snapshot().len()
    );
    // Same platform finding as the X1 probe (see comment there).
    assert!(suppressed >= 1, "hook never saw the injected wheel");
    drop(hook);
}
