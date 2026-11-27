//! Raw-input thread: hidden sink window, `RegisterRawInputDevices` with
//! `RIDEV_INPUTSINK` (keyboards + mice), `WM_INPUT` handler feeding the
//! attribution cache, and HID hotplug via `RegisterDeviceNotificationW`
//! (`WM_DEVICECHANGE`) with LRU invalidation (REMAP_ENGINE_DESIGN §7.2).
//!
//! Observation only — `RIDEV_NOLEGACY` is never set, nothing is consumed.
//! [VERIFIED PoC] a plain hidden top-level window receives `WM_INPUT` while
//! unfocused; message-only windows don't receive `WM_DEVICECHANGE` broadcasts.

use crate::clock;
use crate::engine::{KeyId, MouseId, Phase, TriggerId, PAUSE_MAKE_CODE};
use crate::executor::Job;
use crate::state::{parse_vid_pid, HandleLru, Shared};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::core::GUID;
use windows::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RAWKEYBOARD, RAWMOUSE, RIDI_DEVICENAME, RID_INPUT,
    RIDEV_INPUTSINK,
};
use windows::Win32::UI::WindowsAndMessaging::WM_INPUT as WM_INPUT_RAW;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, TranslateMessage, DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR, MSG,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_DEVICECHANGE, WNDCLASSW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DBT_DEVTYP_DEVICEINTERFACE, DEVICE_NOTIFY_WINDOW_HANDLE, RegisterDeviceNotificationW,
    UnregisterDeviceNotification,
};

// raw-input flag constants (SDK values; not exported by windows-rs 0.62)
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

/// dispatcher → rawin thread: quit the pump (window message).
pub const WM_APP_STOP: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;

pub(crate) const RAWIN_CLASS: &[u16] = &[
    b'r' as u16, b's' as u16, b'y' as u16, b'n' as u16, b'_' as u16, b'r' as u16, b'a' as u16,
    b'w' as u16, b'i' as u16, b'n' as u16, 0,
];

struct RawinCtx {
    shared: Arc<Shared>,
    jobs: crossbeam_channel::Sender<Job>,
    /// hDevice → resolved attribution (invalidated on hotplug).
    lru: Mutex<HandleLru<Resolved>>,
    /// DeviceIds we already announced via DeviceSeen (per session).
    seen: Mutex<HashSet<String>>,
}

#[derive(Clone, Debug)]
struct Resolved {
    /// None = unattributable (virtual device without VID/PID).
    dev: Option<Arc<rsyn_core::device::DeviceId>>,
    idx: u32,
    ptr: usize,
    name: String,
    kind_hint: Option<rsyn_core::device::DeviceKind>,
}


static CTX: std::sync::atomic::AtomicPtr<RawinCtx> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

fn ctx() -> Option<&'static RawinCtx> {
    let ptr = CTX.load(std::sync::atomic::Ordering::Acquire);
    if ptr.is_null() {
        None
    } else {
        // SAFETY: freed only after the rawin thread has been joined.
        Some(unsafe { &*ptr })
    }
}

/// Spawn the raw-input thread; delivers the sink HWND through `hwnd_tx`
/// (used by the dispatcher to post `WM_APP_STOP` on shutdown).
pub(crate) fn spawn(
    shared: Arc<Shared>,
    jobs: crossbeam_channel::Sender<Job>,
    hwnd_tx: std::sync::mpsc::Sender<usize>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("rsyn-rawin".into())
        .spawn(move || rawin_thread(shared, jobs, hwnd_tx))
        .expect("spawn rawin thread")
}

fn rawin_thread(shared: Arc<Shared>, jobs: crossbeam_channel::Sender<Job>, hwnd_tx: std::sync::mpsc::Sender<usize>) {
    let ctx = RawinCtx {
        shared: shared.clone(),
        jobs,
        lru: Mutex::new(HandleLru::new(256)),
        seen: Mutex::new(HashSet::new()),
    };
    CTX.store(Box::into_raw(Box::new(ctx)), std::sync::atomic::Ordering::Release);

    let hwnd = match create_sink_window() {
        Ok(h) => h,
        Err(e) => {
            fatal(format!("raw input sink window failed: {e}"));
            return;
        }
    };
    let _ = hwnd_tx.send(hwnd.0 as usize);

    // RIDEV_INPUTSINK keyboards + mice (PoC-verified registration shape).
    let rid = [
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
    ];
    if let Err(e) = unsafe { RegisterRawInputDevices(&rid, std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        fatal(format!("RegisterRawInputDevices failed: {e}"));
        return;
    }

    // Hotplug notifications: WM_DEVICECHANGE with dbcc_name (no handle needed
    // on removal — the raw handle may already be gone).
    let filter = device_interface_filter(&GUID_DEVINTERFACE_HID);
    let notify = unsafe {
        RegisterDeviceNotificationW(
            HANDLE(hwnd.0),
            &filter as *const _ as *const core::ffi::c_void,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    };
    if let Err(e) = &notify {
        report(format!("RegisterDeviceNotification failed: {e}"));
    }

    let mut msg = MSG::default();
    unsafe {
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        if let Ok(n) = notify {
            let _ = UnregisterDeviceNotification(n);
        }
    }
    CTX.store(std::ptr::null_mut(), std::sync::atomic::Ordering::Release);
}

fn fatal(detail: String) {
    if let Some(ctx) = ctx() {
        let _ = ctx.jobs.try_send(Job::Fatal(detail));
    }
}

fn report(detail: String) {
    if let Some(ctx) = ctx() {
        let _ = ctx.jobs.try_send(Job::HookProblem { detail });
    }
}

fn create_sink_window() -> windows::core::Result<HWND> {
    unsafe {
        let hinstance = HINSTANCE(GetModuleHandleW(None)?.0);
        let wc = WNDCLASSW {
            style: Default::default(),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: windows::core::PCWSTR::null(),
            lpszClassName: windows::core::PCWSTR::from_raw(RAWIN_CLASS.as_ptr()),
        };
        RegisterClassW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::PCWSTR::from_raw(RAWIN_CLASS.as_ptr()),
            windows::core::PCWSTR::from_raw(RAWIN_CLASS.as_ptr()),
            WINDOW_STYLE(0), // hidden: never shown
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
}

#[allow(non_snake_case)]
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT_RAW => handle_wm_input(wparam, lparam),
        WM_DEVICECHANGE => {
            handle_device_change(wparam, lparam);
            LRESULT(0)
        }
        WM_APP_STOP => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// WM_INPUT
// ---------------------------------------------------------------------------

#[allow(non_snake_case)]
unsafe fn handle_wm_input(_wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(ctx) = ctx() else { return LRESULT(0) };
    let hraw = HRAWINPUT(lparam.0 as isize as *mut core::ffi::c_void);
    let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;

    let mut size: u32 = 0;
    let needed =
        GetRawInputData(hraw, RID_INPUT, None, &mut size, header_size);
    if needed == u32::MAX || size == 0 || size > 256 {
        return LRESULT(0);
    }
    // RAWINPUT contains pointer-sized members → the buffer must be 8-aligned
    #[repr(align(8))]
    struct Aligned([u8; 256]);
    let mut buf = Aligned([0u8; 256]);
    let mut size2 = size;
    let copied = GetRawInputData(
        hraw,
        RID_INPUT,
        Some(buf.0.as_mut_ptr() as *mut core::ffi::c_void),
        &mut size2,
        header_size,
    );
    if copied == u32::MAX || copied < std::mem::size_of::<RAWINPUTHEADER>() as u32 {
        return LRESULT(0);
    }
    let ri = &*(buf.0.as_ptr() as *const RAWINPUT);
    let t_us = clock::qpc_us();
    let hdev_raw = ri.header.hDevice.0 as u64;

    match ri.header.dwType {
        1 => {
            // RIM_TYPEKEYBOARD
            let kb: &RAWKEYBOARD = &ri.data.keyboard;
            handle_raw_keyboard(ctx, hdev_raw, kb, t_us);
        }
        0 => {
            // RIM_TYPEMOUSE
            let ms: &RAWMOUSE = &ri.data.mouse;
            handle_raw_mouse(ctx, hdev_raw, ms, t_us);
        }
        _ => {}
    }
    LRESULT(0)
}

fn handle_raw_keyboard(ctx: &RawinCtx, hdev: u64, kb: &RAWKEYBOARD, t_us: u64) {
    let shared = &ctx.shared;
    // Synthetic injection arrives with hDevice == NULL [VERIFIED §12.3].
    if hdev == 0 {
        return;
    }
    let make = kb.MakeCode & 0xFF;
    let e0 = kb.Flags & RI_KEY_E0 != 0;
    let e1 = kb.Flags & RI_KEY_E1 != 0;
    let up = kb.Flags & RI_KEY_BREAK != 0;
    let phase = if up { Phase::Up } else { Phase::Down };
    let key_id = if e1 {
        KeyId {
            make_code: PAUSE_MAKE_CODE,
            extended: false,
        }
    } else {
        KeyId {
            make_code: make,
            extended: e0,
        }
    };
    let trigger = TriggerId::Key(key_id);

    let resolved = resolve_device(ctx, hdev);
    write_cache(shared, trigger, phase, &resolved, t_us);
    if phase.is_down() {
        observe(ctx, trigger, &resolved, t_us);
    }
}

fn handle_raw_mouse(ctx: &RawinCtx, hdev: u64, ms: &RAWMOUSE, t_us: u64) {
    if hdev == 0 {
        return;
    }
    let shared = &ctx.shared;
    let resolved = resolve_device(ctx, hdev);

    // buttons
    let flags = unsafe { ms.Anonymous.Anonymous.usButtonFlags };
    let data = unsafe { ms.Anonymous.Anonymous.usButtonData } as i16;
    let pairs: &[(u16, MouseId, Phase)] = &[
        (RI_MOUSE_LEFT_DOWN, MouseId::Left, Phase::Down),
        (RI_MOUSE_LEFT_UP, MouseId::Left, Phase::Up),
        (RI_MOUSE_RIGHT_DOWN, MouseId::Right, Phase::Down),
        (RI_MOUSE_RIGHT_UP, MouseId::Right, Phase::Up),
        (RI_MOUSE_MIDDLE_DOWN, MouseId::Middle, Phase::Down),
        (RI_MOUSE_MIDDLE_UP, MouseId::Middle, Phase::Up),
        (RI_MOUSE_BUTTON_4_DOWN, MouseId::X(1), Phase::Down),
        (RI_MOUSE_BUTTON_4_UP, MouseId::X(1), Phase::Up),
        (RI_MOUSE_BUTTON_5_DOWN, MouseId::X(2), Phase::Down),
        (RI_MOUSE_BUTTON_5_UP, MouseId::X(2), Phase::Up),
    ];
    for &(bit, id, phase) in pairs {
        if flags & bit != 0 {
            let trigger = TriggerId::Mouse(id);
            write_cache(shared, trigger, phase, &resolved, t_us);
            if phase.is_down() {
                observe(ctx, trigger, &resolved, t_us);
            }
        }
    }
    // wheel / tilt (usButtonData = ±120 per notch; high-res wheels may report
    // smaller increments — normalize by sign, §8.3)
    if flags & RI_MOUSE_WHEEL != 0 && data != 0 {
        let id = MouseId::Wheel(data.signum());
        write_cache(shared, TriggerId::Mouse(id), Phase::Down, &resolved, t_us);
        observe(ctx, TriggerId::Mouse(id), &resolved, t_us);
    }
    if flags & RI_MOUSE_HWHEEL != 0 && data != 0 {
        let id = MouseId::Tilt(data.signum());
        write_cache(shared, TriggerId::Mouse(id), Phase::Down, &resolved, t_us);
        observe(ctx, TriggerId::Mouse(id), &resolved, t_us);
    }
    // EVERY mouse event (incl. moves) refreshes the mouse-any slot so button
    // attribution is effectively live (§7.3).
    shared.attrib.write_mouse_any(dev_of(&resolved), t_us);
}

fn dev_of(r: &Resolved) -> crate::attrib::CacheDev {
    if r.idx == 0 || r.dev.is_none() {
        crate::attrib::CacheDev::Unknown
    } else {
        crate::attrib::CacheDev::Device { idx: r.idx, ptr: r.ptr }
    }
}

fn write_cache(
    shared: &Shared,
    trigger: TriggerId,
    phase: Phase,
    resolved: &Resolved,
    t_us: u64,
) {
    shared.attrib.write(trigger, phase, dev_of(resolved), t_us);
}

/// Forward physical Down events to the executor as `InputObserved`
/// (contract: `None` device = unattributed).
fn observe(ctx: &RawinCtx, trigger: TriggerId, resolved: &Resolved, _t_us: u64) {
    // keys must map to a contract KeyCode; unmapped scancodes are skipped
    let contract_trigger = match trigger {
        TriggerId::Key(k) => match crate::keys_map::keyid_to_keycode(k) {
            Some(code) => rsyn_core::config::Trigger::Key { code },
            None => return,
        },
        TriggerId::Mouse(m) => rsyn_core::config::Trigger::Mouse { button: m.to_button() },
    };
    if let Some(arc) = &resolved.dev {
        announce_seen(ctx, resolved);
        let _ = ctx.jobs.try_send(Job::Observe {
            device: Some((**arc).clone()),
            trigger: contract_trigger,
        });
    } else {
        let _ = ctx.jobs.try_send(Job::Observe {
            device: None,
            trigger: contract_trigger,
        });
    }
}

fn announce_seen(ctx: &RawinCtx, resolved: &Resolved) {
    let Some(arc) = &resolved.dev else { return };
    let newly = ctx.seen.lock().unwrap().insert(arc.0.clone());
    if newly {
        let _ = ctx.jobs.try_send(Job::DeviceSeen {
            device: (**arc).clone(),
            name: resolved.name.clone(),
            kind: resolved.kind_hint.unwrap_or(rsyn_core::device::DeviceKind::Other),
        });
    }
}

// ---------------------------------------------------------------------------
// hDevice → path → DeviceId resolution (LRU, §7.2 step 4)
// ---------------------------------------------------------------------------

fn resolve_device(ctx: &RawinCtx, hdev: u64) -> Resolved {
    {
        let lru = ctx.lru.lock().unwrap();
        if let Some(r) = lru.get(hdev) {
            return r.clone();
        }
    }
    let resolved = resolve_slow(ctx, hdev);
    ctx.lru.lock().unwrap().insert(hdev, resolved.clone());
    resolved
}

fn resolve_slow(ctx: &RawinCtx, hdev: u64) -> Resolved {
    let path = device_path(hdev);
    let table = ctx.shared.devices.load();
    let (vid, pid) = path.as_deref().map(parse_vid_pid).unwrap_or((None, None));

    let mut entry = path
        .as_deref()
        .and_then(|p| table.by_path(&p.to_lowercase()))
        .cloned();
    if entry.is_none() {
        if let (Some(v), Some(p)) = (vid, pid) {
            entry = table.by_vid_pid(v, p).cloned();
        }
    }

    match entry {
        Some(e) => {
            let idx = ctx.shared.registry.intern(&e.id);
            let arc = ctx.shared.registry.get(idx).expect("just interned");
            Resolved {
                dev: Some(arc),
                idx,
                ptr: ctx.shared.registry.stable_ptr(idx),
                name: e.name,
                kind_hint: Some(e.kind),
            }
        }
        None => match (vid, pid) {
            (Some(v), Some(p)) => {
                // Device not synced by the app yet — synthesize a stable id so
                // InputObserved still identifies it ("press to identify").
                let id = rsyn_core::device::DeviceId(format!("USB\\VID_{v:04X}&PID_{p:04X}"));
                let idx = ctx.shared.registry.intern(&id);
                let arc = ctx.shared.registry.get(idx).expect("just interned");
                Resolved {
                    dev: Some(arc),
                    idx,
                    ptr: Arc::as_ptr(&ctx.shared.registry.get(idx).unwrap()) as usize,
                    name: format!("VID_{v:04X} PID_{p:04X}"),
                    kind_hint: None,
                }
            }
            // Virtual devices (`\\?\Microsoft Keyboard RID\0`) have no VID/PID
            // [VERIFIED] — honestly unattributed.
            _ => Resolved {
                dev: None,
                idx: 0,
                ptr: 0,
                name: String::new(),
                kind_hint: None,
            },
        },
    }
}

/// `GetRawInputDeviceInfoW(RIDI_DEVICENAME)` — hDevice handles are unstable
/// across replugs, hence the LRU + hotplug invalidation.
///
/// pcbSize unit trap [VERIFIED the hard way — heap corruption]: the docs say
/// bytes, but builds disagree (chars on this one). The bulletproof pattern is
/// to allocate far more than either interpretation needs AND offer a
/// pcbSize (in bytes) that is at least as large as the API's requirement
/// under *both* readings — the API can then never write past the buffer.
fn device_path(hdev: u64) -> Option<String> {
    if hdev == 0 {
        return None;
    }
    unsafe {
        let handle = HANDLE(hdev as *mut core::ffi::c_void);
        let mut size: u32 = 0;
        let needed = GetRawInputDeviceInfoW(Some(handle), RIDI_DEVICENAME, None, &mut size);
        if needed == u32::MAX || size == 0 {
            return None;
        }
        // generous: covers `size` interpreted as bytes OR as chars
        let pad = 64u32;
        let chars = size + pad;
        let mut buf = vec![0u16; chars as usize];
        let mut buf_bytes = chars * 2;
        let got = GetRawInputDeviceInfoW(
            Some(handle),
            RIDI_DEVICENAME,
            Some(buf.as_mut_ptr().cast()),
            &mut buf_bytes,
        );
        if got == u32::MAX {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

// ---------------------------------------------------------------------------
// WM_DEVICECHANGE (hotplug)
// ---------------------------------------------------------------------------

unsafe fn handle_device_change(wparam: WPARAM, lparam: LPARAM) {
    let Some(ctx) = ctx() else { return };
    match wparam.0 as u32 {
        // DBT_DEVICEARRIVAL / DBT_DEVICEREMOVECOMPLETE
        0x8000 | 0x8004 => {
            let added = (wparam.0 as u32) == 0x8000;
            // Handles churned — invalidate everything and re-resolve lazily
            // (§7.2); a replug must not leave a stale handle → path mapping.
            ctx.lru.lock().unwrap().clear();
            ctx.seen.lock().unwrap().clear();

            if lparam.0 == 0 {
                return;
            }
            let hdr = &*(lparam.0 as *const DEV_BROADCAST_HDR);
            if hdr.dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE {
                return;
            }
            let dif = &*(lparam.0 as *const DEV_BROADCAST_DEVICEINTERFACE_W);
            if dif.dbcc_classguid != GUID_DEVINTERFACE_HID {
                return;
            }
            let name_ptr = &dif.dbcc_name as *const u16;
            let mut len = 0usize;
            while *name_ptr.add(len) != 0 {
                len += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(name_ptr, len));

            let live = ctx.shared.devices.load();
            let (vid, pid) = parse_vid_pid(&name);
            let entry = live
                .by_path(&name.to_lowercase())
                .cloned()
                .or_else(|| match (vid, pid) {
                    (Some(v), Some(p)) => live.by_vid_pid(v, p).cloned(),
                    _ => None,
                });
            let device = match entry {
                Some(e) => {
                    let idx = ctx.shared.registry.intern(&e.id);
                    let arc = ctx.shared.registry.get(idx).expect("just interned");
                    (*arc).clone()
                }
                None => match (vid, pid) {
                    (Some(v), Some(p)) => rsyn_core::device::DeviceId(format!("USB\\VID_{v:04X}&PID_{p:04X}")),
                    _ => return, // unidentifiable — skip the event
                },
            };
            let _ = ctx.jobs.try_send(Job::DeviceChange { added, device });
        }
        _ => {}
    }
}

fn device_interface_filter(guid: &GUID) -> DEV_BROADCAST_DEVICEINTERFACE_W {
    DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        dbcc_reserved: 0,
        dbcc_classguid: *guid,
        dbcc_name: [0],
    }
}
