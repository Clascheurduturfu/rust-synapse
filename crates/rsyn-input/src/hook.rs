//! LL hook thread: `WH_KEYBOARD_LL` + `WH_MOUSE_LL`, the decision fast path,
//! heartbeat swallowing, latch bookkeeping, and the verified-correct pump
//! (REMAP_ENGINE_DESIGN §5, §8).
//!
//! Hard constraints (§5.3): the hook proc loads an `Arc` snapshot (atomic),
//! reads the attribution cache (atomics), `try_lock`s the latch, and injects
//! fast-path replacements synchronously — no blocking, no I/O, no allocation
//! on the hot path (the only allocation is the `arc_swap::Guard`-free snapshot
//! load, which is pointer-bump only).
//!
//! Pump pitfalls [VERIFIED §12.8]: thread messages never reach `wndproc`, so
//! stop/rearm are checked in the pump loop; `GetMessageW(None, …)` must be
//! used so thread messages are seen at all.

use crate::attrib::CacheDev;
use crate::clock;
use crate::engine::{
    decide, DeviceSlot, InputEvent, KeyId, MouseId, Phase, TriggerId, PAUSE_MAKE_CODE,
};
use crate::inject::{self, MARKER_REMAP};
use crate::state::Shared;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_APP, LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED,
};

// message constants (not exported by windows-rs)
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_MOUSEHWHEEL: u32 = 0x020E;
/// dispatcher → hook thread: uninstall + reinstall both hooks (§8.5)
pub const WM_APP_REARM: u32 = WM_APP + 1;
/// Pump-liveness stamp (2026-11-24): the executor posts this once per
/// heartbeat; the pump stamps `last_ping_us`. Unlike the injected F15 ping
/// this cannot be swallowed by UIPI — an elevated foreground window silently
/// drops SendInput, and that must never be reported as "hook dead".
pub const WM_APP_PING: u32 = WM_APP + 3;
/// dispatcher → hook thread: quit the pump
pub const WM_APP_STOP: u32 = WM_APP + 2;

const VK_PAUSE: u16 = 0x13;

pub(crate) struct HookCtx {
    pub shared: Arc<Shared>,
    pub jobs: crossbeam_channel::Sender<crate::executor::Job>,
}

/// Swapped per engine instance (a process may start/stop engines sequentially
/// — tests do). Hook procs load it with one atomic Acquire — no locks.
static CTX: std::sync::atomic::AtomicPtr<HookCtx> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

fn ctx() -> Option<&'static HookCtx> {
    let ptr = CTX.load(std::sync::atomic::Ordering::Acquire);
    if ptr.is_null() {
        None
    } else {
        // SAFETY: the Box<HookCtx> is only freed after the hook thread has
        // been joined (dispatcher shutdown joins before the next engine can
        // start — single-engine guard).
        Some(unsafe { &*ptr })
    }
}

pub(crate) fn spawn(
    shared: Arc<Shared>,
    jobs: crossbeam_channel::Sender<crate::executor::Job>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("rsyn-hook".into())
        .spawn(move || hook_thread(shared, jobs))
        .expect("spawn hook thread")
}

fn hook_thread(shared: Arc<Shared>, jobs: crossbeam_channel::Sender<crate::executor::Job>) {
    // Create the message queue before publishing the thread id so the
    // dispatcher's PostThreadMessageW never races an empty queue.
    unsafe {
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );
    }
    shared.hook_tid.store(
        unsafe { windows::Win32::System::Threading::GetCurrentThreadId() } as u64,
        Ordering::Release,
    );

    CTX.store(Box::into_raw(Box::new(HookCtx { shared: shared.clone(), jobs })), std::sync::atomic::Ordering::Release);

    unsafe {
        let kb_res = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0);
        let mouse_res = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
        let (kb_ok, mouse_ok) = (kb_res.is_ok(), mouse_res.is_ok());
        if !kb_ok || !mouse_ok {
            let detail = format!(
                "hook install failed (keyboard={}, mouse={}: {})",
                kb_ok,
                mouse_ok,
                kb_res
                    .err()
                    .or(mouse_res.err())
                    .map(|e| e.to_string())
                    .unwrap_or_default()
            );
            fatal(detail);
            shared.stop.store(true, Ordering::Release);
            shared.hook_tid.store(0, Ordering::Release);
            return;
        }
        let mut kb = kb_res.unwrap();
        let mut mouse = mouse_res.unwrap();

        // The only correct pump shape (§8.6/§12.8).
        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                break; // WM_QUIT (0) or error (-1)
            }
            if msg.message == WM_APP_STOP {
                break;
            }
            if msg.message == WM_APP_PING {
                shared.last_ping_us.store(clock::qpc_us(), Ordering::Release);
                continue;
            }
            if msg.message == WM_APP_REARM {
                let _ = UnhookWindowsHookEx(kb);
                let _ = UnhookWindowsHookEx(mouse);
                let kb2 = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0);
                let mouse2 = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
                match (kb2, mouse2) {
                    (Ok(k), Ok(m)) => {
                        kb = k;
                        mouse = m;
                        report("hook re-armed");
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        fatal(format!("hook re-arm failed: {e}"));
                        break;
                    }
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        let _ = UnhookWindowsHookEx(kb);
        let _ = UnhookWindowsHookEx(mouse);
    }
    // hooks are unhooked; no proc can run after this point
    CTX.store(std::ptr::null_mut(), std::sync::atomic::Ordering::Release);
    shared.hook_tid.store(0, Ordering::Release);
}

fn report(detail: impl Into<String>) {
    if let Some(ctx) = ctx() {
        let _ = ctx
            .jobs
            .try_send(crate::executor::Job::HookProblem { detail: detail.into() });
    }
}

fn fatal(detail: String) {
    if let Some(ctx) = ctx() {
        let _ = ctx.jobs.try_send(crate::executor::Job::Fatal(detail));
    }
}

// ---------------------------------------------------------------------------
// Hook procs
// ---------------------------------------------------------------------------

unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let st = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if let Some(suppress) = process_keyboard(
            st.vkCode,
            st.scanCode,
            st.flags,
            wparam.0 as u32,
            st.dwExtraInfo,
        ) {
            return LRESULT(suppress as isize);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let st = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if let Some(suppress) = process_mouse(wparam.0 as u32, st.mouseData, st.flags, st.dwExtraInfo) {
            return LRESULT(suppress as isize);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

// ---------------------------------------------------------------------------
// Event processing (hook thread only)
// ---------------------------------------------------------------------------

fn phase_of_kb(msg: u32) -> Phase {
    if msg == WM_KEYUP || msg == WM_SYSKEYUP {
        Phase::Up
    } else {
        Phase::Down
    }
}

#[allow(clippy::too_many_arguments)]
fn process_keyboard(
    vk_code: u32,
    scan_code: u32,
    flags: windows::Win32::UI::WindowsAndMessaging::KBDLLHOOKSTRUCT_FLAGS,
    msg: u32,
    extra_info: usize,
) -> Option<i32> {
    let Some(ctx) = ctx() else { return None };
    let shared = &ctx.shared;
    let t_us = clock::qpc_us();

    // Heartbeat echo: swallow entirely and stamp liveness (§8.5). Suppressed
    // events produce no WM_INPUT and reach no application [VERIFIED].
    if inject::is_ours(extra_info) && inject::marker_id(extra_info) == 1 {
        shared.last_ping_us.store(t_us, Ordering::Release);
        return Some(1);
    }

    let injected = flags.contains(LLKHF_INJECTED);
    let ours = inject::is_ours(extra_info);
    let phys_like = !injected || (ours && inject::marker_id(extra_info) == 3);
    if !phys_like {
        return None; // never remap synthetic input, ours or not (§8.1)
    }

    let extended = flags.contains(LLKHF_EXTENDED);
    let key_id = if vk_code as u16 == VK_PAUSE {
        KeyId {
            make_code: PAUSE_MAKE_CODE,
            extended: false,
        }
    } else {
        KeyId {
            make_code: (scan_code & 0xFF) as u16,
            extended,
        }
    };
    let trigger = TriggerId::Key(key_id);
    let phase = phase_of_kb(msg);

    // Macro recording capture — physical events only (§9). Suppressed keys
    // are captured too (this path runs before suppression).
    if shared.recording.load(Ordering::Acquire) {
        if let Some(code) = crate::keys_map::keyid_to_keycode(key_id) {
            let _ = ctx.jobs.try_send(crate::executor::Job::RecordEvent {
                trigger: rsyn_core::config::Trigger::Key { code },
                phase,
                t_us,
            });
        }
    }

    let device = to_slot(shared.attrib.latest(trigger, phase, t_us));
    let ev = InputEvent {
        trigger,
        phase,
        vk: vk_code as u16,
        device,
        injected: false,
        ours: false,
        t_us,
    };

    execute(ctx, trigger, phase, device, ev)
}

fn process_mouse(msg: u32, mouse_data: u32, flags: u32, extra_info: usize) -> Option<i32> {
    let Some(ctx) = ctx() else { return None };
    let shared = &ctx.shared;
    let t_us = clock::qpc_us();

    if inject::is_ours(extra_info) && inject::marker_id(extra_info) == 1 {
        shared.last_ping_us.store(t_us, Ordering::Release);
        return Some(1);
    }

    // Moves are the hottest path: no trigger, no decision — pass instantly.
    if msg == WM_MOUSEMOVE {
        return None;
    }

    let injected = flags & LLMHF_INJECTED != 0;
    let ours = inject::is_ours(extra_info);
    let phys_like = !injected || (ours && inject::marker_id(extra_info) == 3);
    if !phys_like {
        return None;
    }

    // XBUTTON index and wheel deltas live in the HIGH word of mouseData —
    // not in flags (§8.3).
    let hi = (mouse_data >> 16) as u16;
    let delta = hi as i16;
    let (mouse_id, phase) = match msg {
        WM_LBUTTONDOWN => (MouseId::Left, Phase::Down),
        WM_LBUTTONUP => (MouseId::Left, Phase::Up),
        WM_RBUTTONDOWN => (MouseId::Right, Phase::Down),
        WM_RBUTTONUP => (MouseId::Right, Phase::Up),
        WM_MBUTTONDOWN => (MouseId::Middle, Phase::Down),
        WM_MBUTTONUP => (MouseId::Middle, Phase::Up),
        WM_XBUTTONDOWN => (MouseId::X(hi.max(1) as u8), Phase::Down),
        WM_XBUTTONUP => (MouseId::X(hi.max(1) as u8), Phase::Up),
        WM_MOUSEWHEEL if delta != 0 => (MouseId::Wheel(delta.signum()), Phase::Down),
        WM_MOUSEHWHEEL if delta != 0 => (MouseId::Tilt(delta.signum()), Phase::Down),
        _ => return None, // unknown message / zero-delta wheel noise
    };
    let trigger = TriggerId::Mouse(mouse_id);

    if shared.recording.load(Ordering::Acquire) {
        let _ = ctx.jobs.try_send(crate::executor::Job::RecordEvent {
            trigger: rsyn_core::config::Trigger::Mouse { button: mouse_id.to_button() },
            phase,
            t_us,
        });
    }

    let device = to_slot(shared.attrib.latest_mouse(mouse_id, phase, t_us));
    let ev = InputEvent {
        trigger,
        phase,
        vk: 0,
        device,
        injected: false,
        ours: false,
        t_us,
    };

    execute(ctx, trigger, phase, device, ev)
}

fn to_slot(d: CacheDev) -> DeviceSlot {
    match d {
        CacheDev::Device { idx, ptr } => DeviceSlot::Device { idx, ptr },
        CacheDev::Unknown => DeviceSlot::Unknown,
    }
}

/// Execute a decision inside the hook: fast-path injection + latch
/// bookkeeping, or defer to the executor. Returns Some(1) = suppress.
fn execute(
    ctx: &HookCtx,
    trigger: TriggerId,
    phase: Phase,
    device: DeviceSlot,
    ev: InputEvent,
) -> Option<i32> {
    let shared = &ctx.shared;

    // Latch first on Up: a held replacement must be released even if the
    // mapping vanished mid-press (§1 #11). try_lock per §5.3 — on contention
    // fall through to the rules (release-all is in flight; it handles ups).
    if !phase.is_down() {
        if let Ok(mut latch) = shared.latch.try_lock() {
            if let Some(repl) = latch.remove(&trigger) {
                inject_trigger_up(repl);
                return Some(1);
            }
        }
    }

    let table = shared.table.load();
    match decide(&table, &ev) {
        crate::engine::Decision::Pass => None,
        crate::engine::Decision::Swallow => Some(1),
        crate::engine::Decision::FastPath { replacement } => {
            inject_trigger(&replacement, phase);
            if phase.is_down() && trigger.latchable() {
                if let Ok(mut latch) = shared.latch.try_lock() {
                    latch.insert(trigger, replacement);
                }
            }
            Some(1)
        }
        crate::engine::Decision::Defer(d) => {
            use crate::executor::Job;
            let job = match d {
                crate::engine::Deferred::Macro(id) => Job::MacroRun { id },
                crate::engine::Deferred::Launch { program, args } => Job::Launch { program, args },
                crate::engine::Deferred::DpiStage { index } => {
                    // DeviceId comes from the cache's immortal registry pointer
                    let Some(device_id) = device_id_from_slot(device) else {
                        return Some(1);
                    };
                    Job::DpiStage { device: device_id, index }
                }
            };
            let _ = ctx.jobs.try_send(job);
            Some(1)
        }
    }
}

pub(crate) fn device_id_from_slot(slot: DeviceSlot) -> Option<rsyn_core::device::DeviceId> {
    match slot {
        DeviceSlot::Device { ptr, .. } if ptr != 0 => {
            // Registry entries are append-only and freed only after the hook
            // thread has been joined — see state.rs::DeviceRegistry.
            let arc: Arc<rsyn_core::device::DeviceId> =
                unsafe { Arc::clone(&*(ptr as *const Arc<rsyn_core::device::DeviceId>)) };
            Some((*arc).clone())
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Replacement injection (fast path, synchronous inside the callback)
// ---------------------------------------------------------------------------

/// Inject the replacement for a decided event (§8.4 "Key/Mouse/Media — return
/// 1 + inject replacement synchronously").
pub(crate) fn inject_trigger(repl: &TriggerId, phase: Phase) {
    let up = !phase.is_down();
    match repl {
        TriggerId::Key(k) => inject_key_id(k, up, MARKER_REMAP),
        TriggerId::Mouse(m) => inject_mouse_id(*m, phase, MARKER_REMAP),
    }
}

/// Latch release: inject the replacement's Up phase (wheel/tilt have none).
pub(crate) fn inject_trigger_up(repl: TriggerId) {
    match repl {
        TriggerId::Key(k) => inject_key_id(&k, true, MARKER_REMAP),
        TriggerId::Mouse(m) => {
            if m.latchable() {
                inject_mouse_id(m, Phase::Up, MARKER_REMAP);
            }
        }
    }
}

fn inject_key_id(k: &KeyId, up: bool, marker: usize) {
    if k.make_code == PAUSE_MAKE_CODE {
        inject::send_key_vk(VK_PAUSE, up, marker);
    } else {
        inject::send_key_scancode(k.make_code as u8, k.extended, up, marker);
    }
}

fn inject_mouse_id(m: MouseId, phase: Phase, marker: usize) {
    match m {
        MouseId::Left | MouseId::Right | MouseId::Middle | MouseId::X(_) => {
            inject::send_button(m.to_button(), phase.is_down(), marker);
        }
        // wheel/tilt: notch on Down, nothing on Up
        MouseId::Wheel(n) => {
            if phase.is_down() {
                inject::send_wheel(n, marker);
            }
        }
        MouseId::Tilt(n) => {
            if phase.is_down() {
                inject::send_tilt(n, marker);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Test/diagnostic helpers
// ---------------------------------------------------------------------------

