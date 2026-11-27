//! Executor thread — the single writer of `EngineEvent` (REMAP_ENGINE_DESIGN
//! §5.2). Runs macro playback, `Launch`, `DpiStage` callback invocation, the
//! macro recorder state machine, the heartbeat pinger, and forwards device /
//! hook-health events. A separate watchdog thread monitors heartbeat
//! freshness and re-arms the hook (§8.5).

use crate::clock;
use crate::inject;
use crate::macros::{close_held, play, RecorderState};
use crate::state::Shared;
use crate::MacroAction;
use rsyn_core::device::DeviceId;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Internal job queue (hook / rawin / dispatcher → executor). Uses
/// crossbeam-channel so the hook can `try_send` from inside the hook proc
/// without a mutex (std mpsc `Sender` is not `Sync`).
pub enum Job {
    MacroRun { id: String },
    Launch { program: String, args: Option<String> },
    DpiStage { device: DeviceId, index: u8 },
    /// rawin → InputObserved (Down events only)
    Observe { device: Option<DeviceId>, trigger: rsyn_core::config::Trigger },
    /// first attribution of a device this session
    DeviceSeen { device: DeviceId, name: String, kind: rsyn_core::device::DeviceKind },
    DeviceChange { added: bool, device: DeviceId },
    HookProblem { detail: String },
    Fatal(String),
    /// hook → recorder: physical event capture (§9)
    RecordEvent { trigger: rsyn_core::config::Trigger, phase: crate::engine::Phase, t_us: u64 },
    /// dispatcher → recorder: Control::StartMacroRecord
    RecordArm { device: DeviceId },
    /// dispatcher → recorder: Control::CancelMacroRecord
    RecordStop,
    /// InputEngine::register_macro (flagged contract addition)
    RegisterMacro { id: String, frames: Vec<crate::MacroFrame> },
    Quit,
}

const HEARTBEAT_PERIOD: Duration = Duration::from_millis(1000);
/// watchdog thresholds (§8.5): stale > 5 s twice → ReArm; ReArm unprocessed
/// for a further 5 s → Fatal.
const WATCHDOG_STALE: u64 = 5_000_000;
const WATCHDOG_REARM_TIMEOUT: u64 = 5_000_000;
/// cooldown so a genuinely dead pump doesn't spam Fatal every second
const FATAL_COOLDOWN_US: u64 = 60_000_000;

pub(crate) fn spawn(
    shared: Arc<Shared>,
    dpi_stage_cb: Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    ev_tx: std::sync::mpsc::Sender<crate::EngineEvent>,
    jobs_rx: crossbeam_channel::Receiver<Job>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("rsyn-executor".into())
        .spawn(move || executor_loop(shared, dpi_stage_cb, ev_tx, jobs_rx))
        .expect("spawn executor thread")
}

fn emit(ev_tx: &std::sync::mpsc::Sender<crate::EngineEvent>, ev: crate::EngineEvent) {
    // never block the engine on a slow UI (§5.2); a disconnected receiver
    // means the app is gone
    let _ = ev_tx.send(ev);
}

fn executor_loop(
    shared: Arc<Shared>,
    dpi_stage_cb: Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    ev_tx: std::sync::mpsc::Sender<crate::EngineEvent>,
    jobs_rx: crossbeam_channel::Receiver<Job>,
) {
    let mut recorder = RecorderState::default();
    let mut macro_frames: HashMap<String, Arc<Vec<crate::MacroFrame>>> = HashMap::new();
    let mut next_heartbeat = Instant::now() + HEARTBEAT_PERIOD;
    let mut ping_fail_reported = false;

    loop {
        // 100 ms poll keeps heartbeat + recorder-deadline cadence while idle
        match jobs_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(job) => handle_job(
                job,
                &shared,
                &ev_tx,
                &dpi_stage_cb,
                &mut recorder,
                &mut macro_frames,
            ),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }

        if shared.stopping() {
            shared.playback_cancel.store(true, Ordering::Release);
            if recorder.is_armed() {
                recorder.cancel();
                shared.recording.store(false, Ordering::Release);
            }
            break;
        }

        // heartbeat pinger (§8.5) — F15 down+up with MARKER_PING, swallowed by
        // our hook; SendInput failure is inconclusive, never "hook dead" (§11.6)
        if Instant::now() >= next_heartbeat {
            next_heartbeat = Instant::now() + HEARTBEAT_PERIOD;
            let ok = inject::ping();
            shared.ping_ok.store(ok, Ordering::Release);
            // Pump-liveness stamp (UIPI-proof): the hook thread stamps the
            // heartbeat when it receives this thread message. The injected
            // F15 is silent-dropped when an elevated window has focus, which
            // previously produced a false "hook pump unresponsive" Fatal.
            let tid = shared.hook_tid.load(Ordering::Acquire) as u32;
            if tid != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        crate::hook::WM_APP_PING,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
            if !ok && !ping_fail_reported {
                ping_fail_reported = true;
                emit(
                    &ev_tx,
                    crate::EngineEvent::HookProblem {
                        detail: "heartbeat SendInput returned 0 (UIPI/elevated focus?) — \
                                 treating hook health as inconclusive"
                            .into(),
                    },
                );
            } else if ok {
                ping_fail_reported = false;
            }
        }

        // recorder deadline: 60 s / 512 frames auto-stop even without events
        if recorder.is_armed() {
            if let Some(frames) = recorder.deadline_check(clock::qpc_us()) {
                shared.recording.store(false, Ordering::Release);
                if let Some(device) = recorder.device.clone() {
                    emit(&ev_tx, crate::EngineEvent::MacroRecorded { device, frames });
                }
            }
        }
    }
}

fn handle_job(
    job: Job,
    shared: &Arc<Shared>,
    ev_tx: &std::sync::mpsc::Sender<crate::EngineEvent>,
    dpi_stage_cb: &Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    recorder: &mut RecorderState,
    macro_frames: &mut HashMap<String, Arc<Vec<crate::MacroFrame>>>,
) {
    match job {
        Job::Quit => {
            shared.stop.store(true, Ordering::Release);
        }
        Job::RegisterMacro { id, frames } => {
            macro_frames.insert(id, Arc::new(frames));
        }
        Job::MacroRun { id } => match macro_frames.get(&id).cloned() {
            Some(frames) => {
                shared.playback_cancel.store(false, Ordering::Release);
                play(
                    &frames,
                    || shared.playback_cancel.load(Ordering::Acquire) || shared.stopping(),
                    inject_macro_action,
                    |held| close_held(held, inject_macro_action),
                );
            }
            None => emit(
                ev_tx,
                crate::EngineEvent::HookProblem {
                    detail: format!(
                        "macro '{id}' not registered — provide frames via \
                         InputEngine::register_macro before mapping Action::Macro"
                    ),
                },
            ),
        },
        Job::Launch { program, args } => {
            launch(&program, args.as_deref());
        }
        Job::DpiStage { device, index } => {
            // contract: the app wires this callback to the device protocol;
            // the engine stays protocol-agnostic (§10)
            dpi_stage_cb(&device, index);
        }
        Job::Observe { device, trigger } => {
            emit(ev_tx, crate::EngineEvent::InputObserved { device, trigger });
        }
        Job::DeviceSeen { device, name, kind } => {
            emit(ev_tx, crate::EngineEvent::DeviceSeen { device, name, kind });
        }
        Job::DeviceChange { added, device } => {
            emit(ev_tx, crate::EngineEvent::DeviceChange { added, device });
        }
        Job::HookProblem { detail } => {
            emit(ev_tx, crate::EngineEvent::HookProblem { detail });
        }
        Job::Fatal(detail) => {
            emit(ev_tx, crate::EngineEvent::Fatal(detail));
        }
        Job::RecordArm { device } => {
            recorder.arm(device);
            shared.recording.store(true, Ordering::Release);
        }
        Job::RecordStop => {
            recorder.cancel();
            shared.recording.store(false, Ordering::Release);
        }
        Job::RecordEvent { trigger, phase, t_us } => {
            if !recorder.is_armed() {
                return;
            }
            let trigger_id = contract_trigger_to_id(&trigger);
            match recorder.feed(trigger_id, phase, t_us) {
                crate::macros::FeedOutcome::Captured => {}
                crate::macros::FeedOutcome::Stopped(frames) => {
                    shared.recording.store(false, Ordering::Release);
                    if let Some(device) = recorder.device.clone() {
                        emit(ev_tx, crate::EngineEvent::MacroRecorded { device, frames });
                    }
                }
            }
        }
    }
}

/// Macro playback injection — every SendInput carries MARKER_REMAP so our
/// hook passes the echoes untouched (§8.1).
fn inject_macro_action(action: &MacroAction) {
    match action {
        MacroAction::KeyDown(code) => {
            inject::send_keycode(*code, false, inject::MARKER_REMAP);
        }
        MacroAction::KeyUp(code) => {
            inject::send_keycode(*code, true, inject::MARKER_REMAP);
        }
        MacroAction::MouseDown(b) => {
            inject::send_button(*b, true, inject::MARKER_REMAP);
        }
        MacroAction::MouseUp(b) => {
            inject::send_button(*b, false, inject::MARKER_REMAP);
        }
    }
}

fn contract_trigger_to_id(t: &rsyn_core::config::Trigger) -> crate::engine::TriggerId {
    use crate::engine::{KeyId, TriggerId};
    match t {
        rsyn_core::config::Trigger::Key { code } => TriggerId::Key(
            crate::keys_map::keycode_to_keyid(*code).unwrap_or(KeyId {
                make_code: 0xFFFF,
                extended: false,
            }),
        ),
        rsyn_core::config::Trigger::Mouse { button } => {
            TriggerId::Mouse(crate::engine::MouseId::from_button(*button))
        }
    }
}

/// `ShellExecuteW` on the executor thread — never in the hook (§8.4).
fn launch(program: &str, args: Option<&str>) {
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let file = wide(program);
    let params = args.map(wide);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR::from_raw(wide("open").as_ptr()),
            PCWSTR::from_raw(file.as_ptr()),
            params
                .as_ref()
                .map(|p| PCWSTR::from_raw(p.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

// ---------------------------------------------------------------------------
// Watchdog (§8.5)
// ---------------------------------------------------------------------------

pub(crate) fn spawn_watchdog(
    shared: Arc<Shared>,
    ev_tx: std::sync::mpsc::Sender<crate::EngineEvent>,
    jobs_tx: Option<crossbeam_channel::Sender<Job>>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("rsyn-watchdog".into())
        .spawn(move || watchdog_loop(shared, ev_tx, jobs_tx))
        .expect("spawn watchdog thread")
}

fn watchdog_loop(
    shared: Arc<Shared>,
    ev_tx: std::sync::mpsc::Sender<crate::EngineEvent>,
    jobs_tx: Option<crossbeam_channel::Sender<Job>>,
) {
    let mut stale_count: u32 = 0;
    let mut rearm_sent_at: Option<u64> = None;
    let mut last_fatal: u64 = 0;

    while !shared.stopping() {
        std::thread::sleep(Duration::from_millis(500));
        if shared.stopping() {
            break;
        }
        // Injection failing (UIPI / elevated focus / RDP) makes heartbeat
        // staleness inconclusive — never fatal on that (§11.6).
        if !shared.ping_ok.load(Ordering::Acquire) {
            stale_count = 0;
            rearm_sent_at = None;
            continue;
        }
        let now = clock::qpc_us();
        let last = shared.last_ping_us.load(Ordering::Acquire);
        if last == 0 || now.saturating_sub(last) > WATCHDOG_STALE {
            stale_count += 1;
            if stale_count == 2 {
                let tid = shared.hook_tid.load(Ordering::Acquire) as u32;
                if tid != 0 {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                            tid,
                            crate::hook::WM_APP_REARM,
                            windows::Win32::Foundation::WPARAM(0),
                            windows::Win32::Foundation::LPARAM(0),
                        );
                    }
                }
                rearm_sent_at = Some(now);
            }
            if let Some(sent) = rearm_sent_at {
                if now.saturating_sub(sent) > WATCHDOG_REARM_TIMEOUT
                    && now.saturating_sub(last_fatal) > FATAL_COOLDOWN_US
                {
                    last_fatal = now;
                    stale_count = 0;
                    rearm_sent_at = None;
                    let detail = "hook pump unresponsive: re-arm did not restore the heartbeat; \
                                  restart the application"
                        .to_string();
                    // Prefer the executor (single-writer rule); fall back to a
                    // direct send if the queue is gone — a dead-pump report
                    // must not die with the queue (flagged deviation).
                    match &jobs_tx {
                        Some(tx) => {
                            let d2 = detail.clone();
                            if tx.send(Job::Fatal(detail)).is_err() {
                                let _ = ev_tx.send(crate::EngineEvent::Fatal(d2));
                            }
                        }
                        None => {
                            let _ = ev_tx.send(crate::EngineEvent::Fatal(detail));
                        }
                    }
                }
            }
        } else {
            stale_count = 0;
            rearm_sent_at = None;
        }
    }
}
