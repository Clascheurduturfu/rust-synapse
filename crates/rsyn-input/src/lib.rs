//! rsyn-input — the remap engine: low-level hooks, per-device attribution via
//! raw input, macro record/playback, action execution.
//!
//! Public contract (`docs/ARCHITECTURE.md` §rsyn-input): [`Control`],
//! [`EngineEvent`], [`MacroFrame`]/[`MacroAction`], [`InputEngine::start`].
//! Everything else ([`engine`], [`keys_map`], [`state`], [`attrib`],
//! [`inject`], …) is internal machinery, public only for integration tests
//! and the diagnostics described in `docs/REMAP_ENGINE_DESIGN.md`.
//!
//! Thread topology (design §5.2): dispatcher (owns `ctrl_rx`) → hook thread
//! (LL hooks + pump) / rawin thread (sink window + WM_INPUT) / executor
//! thread (single `EngineEvent` writer) / watchdog.

pub mod attrib;
pub mod clock;
pub mod engine;
pub mod executor;
pub mod hook;
pub mod inject;
pub mod keys_map;
pub mod macros;
pub mod rawin;
pub mod state;

use rsyn_core::config::{MappingRule, MouseButton, Trigger};
use rsyn_core::device::{Device, DeviceId, DeviceKind};
use rsyn_core::keys::KeyCode;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// App → engine control channel (contract).
pub enum Control {
    /// App re-syncs devices after hotplug/scan.
    SyncDevices(Vec<Device>),
    SetMappings { device: DeviceId, rules: Vec<MappingRule> },
    ClearMappings { device: DeviceId },
    /// Remap pause-switch (e.g. while gaming UI).
    Suspend(bool),
    StartMacroRecord { device: DeviceId },
    CancelMacroRecord,
    Shutdown,
}

/// Engine → app events (contract). Only the executor thread sends these.
pub enum EngineEvent {
    DeviceSeen { device: DeviceId, name: String, kind: DeviceKind },
    DeviceChange { added: bool, device: DeviceId },
    /// `None` device = unattributed (first press / virtual device).
    InputObserved { device: Option<DeviceId>, trigger: Trigger },
    MacroRecorded { device: DeviceId, frames: Vec<MacroFrame> },
    HookProblem { detail: String },
    Fatal(String),
}

/// One macro frame (contract): relative delay to the previous frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroFrame {
    pub action: MacroAction,
    pub delay_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroAction {
    KeyDown(KeyCode),
    KeyUp(KeyCode),
    MouseDown(MouseButton),
    MouseUp(MouseButton),
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("an engine instance is already running in this process")]
    AlreadyRunning,
    #[error("channel closed: engine stopped")]
    Stopped,
    #[error("{0}")]
    Other(String),
}

// The crate's substance is Win32 (LL hooks, raw input, SendInput); other
// targets are out of contract scope.
#[cfg(not(windows))]
compile_error!("rsyn-input is Windows-only (LL hooks / raw input / SendInput)");

static ENGINE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Engine handle. Dropping it shuts the engine down (or send
/// `Control::Shutdown` yourself first — both paths are safe and idempotent).
pub struct InputEngine {
    shared: Arc<state::Shared>,
    jobs: Option<crossbeam_channel::Sender<executor::Job>>,
    dispatcher: Option<std::thread::JoinHandle<()>>,
}

impl InputEngine {
    /// Spawns the engine threads; consumes `ctrl_rx`, emits `ev_tx`.
    /// `dpi_stage_cb` is invoked for DpiStage actions (app wires it to the
    /// device protocol; engine stays protocol-agnostic).
    pub fn start(
        ctrl_rx: mpsc::Receiver<Control>,
        ev_tx: mpsc::Sender<EngineEvent>,
        dpi_stage_cb: Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    ) -> Result<Self, EngineError> {
        if ENGINE_RUNNING.swap(true, Ordering::AcqRel) {
            return Err(EngineError::AlreadyRunning);
        }

        let (jobs_tx, jobs_rx) = crossbeam_channel::unbounded::<executor::Job>();
        let shared = Arc::new(state::Shared::new());

        let executor_h = executor::spawn(shared.clone(), dpi_stage_cb, ev_tx.clone(), jobs_rx);
        let hook_h = hook::spawn(shared.clone(), jobs_tx.clone());
        let (hwnd_tx, hwnd_rx) = mpsc::channel();
        let rawin_h = rawin::spawn(shared.clone(), jobs_tx.clone(), hwnd_tx);
        let watchdog_h = executor::spawn_watchdog(shared.clone(), ev_tx, Some(jobs_tx.clone()));

        let dispatcher_shared = shared.clone();
        let dispatcher_jobs = jobs_tx.clone();
        let dispatcher_h = std::thread::Builder::new()
            .name("rsyn-dispatcher".into())
            .spawn(move || {
                dispatcher_loop(ctrl_rx, dispatcher_shared, dispatcher_jobs, hwnd_rx, [
                    executor_h, hook_h, rawin_h, watchdog_h,
                ]);
                ENGINE_RUNNING.store(false, Ordering::Release);
            })
            .map_err(|e| EngineError::Other(format!("dispatcher spawn failed: {e}")))?;

        Ok(Self {
            shared,
            jobs: Some(jobs_tx),
            dispatcher: Some(dispatcher_h),
        })
    }

    /// Provide frames for `Action::Macro { id }` rules. **Flagged contract
    /// addition** (see report): the contract's `Control` enum has no way to
    /// deliver macro frames, but `Action::Macro` rules must play them.
    /// Call before/with `SetMappings` for each macro id.
    pub fn register_macro(&self, id: &str, frames: Vec<MacroFrame>) -> Result<(), EngineError> {
        self.jobs
            .as_ref()
            .ok_or(EngineError::Stopped)?
            .send(executor::Job::RegisterMacro {
                id: id.to_string(),
                frames,
            })
            .map_err(|_| EngineError::Stopped)
    }

    /// Whether a macro recording is currently armed.
    pub fn is_recording(&self) -> bool {
        self.shared.recording.load(Ordering::Acquire)
    }

    /// QPC µs stamp of the last swallowed heartbeat ping (diagnostics;
    /// heartbeat is alive when this advances ~1×/s).
    #[doc(hidden)]
    pub fn debug_last_heartbeat_us(&self) -> u64 {
        self.shared.last_ping_us.load(Ordering::Acquire)
    }

    /// Release all held (latched) replacements — exposed for the GUI's
    /// "panic release" button; also runs automatically on SetMappings /
    /// Suspend(true) / Shutdown (design §11.7).
    pub fn release_latched_keys(&self) {
        release_latch(&self.shared);
    }
}

impl Drop for InputEngine {
    fn drop(&mut self) {
        // idempotent: Shutdown via Control or disconnect path may already
        // have run the dispatcher down
        self.jobs = None;
        self.shared.stop.store(true, Ordering::Release);
        if let Some(h) = self.dispatcher.take() {
            let _ = h.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

struct DispatchState {
    rules: HashMap<DeviceId, Vec<MappingRule>>,
    suspended: bool,
}

#[allow(clippy::needless_pass_by_value)]
fn dispatcher_loop(
    ctrl_rx: mpsc::Receiver<Control>,
    shared: Arc<state::Shared>,
    jobs: crossbeam_channel::Sender<executor::Job>,
    hwnd_rx: mpsc::Receiver<usize>,
    handles: [std::thread::JoinHandle<()>; 4],
) {
    let [executor_h, hook_h, rawin_h, watchdog_h] = handles;
    let mut hwnd: Option<usize> = None;
    let mut st = DispatchState {
        rules: HashMap::new(),
        suspended: false,
    };
    let mut problems_reported = false;

    loop {
        if shared.stopping() {
            break;
        }
        match ctrl_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(control) => {
                match control {
                    Control::SyncDevices(devices) => {
                        shared
                            .devices
                            .store(Arc::new(state::DeviceTable::from_devices(&devices)));
                    }
                    Control::SetMappings { device, rules } => {
                        release_latch(&shared);
                        st.rules.insert(device, rules);
                        swap_table(&shared, &mut st, &mut problems_reported, &jobs);
                    }
                    Control::ClearMappings { device } => {
                        release_latch(&shared);
                        st.rules.remove(&device);
                        swap_table(&shared, &mut st, &mut problems_reported, &jobs);
                    }
                    Control::Suspend(true) => {
                        release_latch(&shared);
                        shared.playback_cancel.store(true, Ordering::Release);
                        st.suspended = true;
                        swap_table(&shared, &mut st, &mut problems_reported, &jobs);
                    }
                    Control::Suspend(false) => {
                        shared.playback_cancel.store(false, Ordering::Release);
                        st.suspended = false;
                        swap_table(&shared, &mut st, &mut problems_reported, &jobs);
                    }
                    Control::StartMacroRecord { device } => {
                        let _ = jobs.send(executor::Job::RecordArm { device });
                    }
                    Control::CancelMacroRecord => {
                        let _ = jobs.send(executor::Job::RecordStop);
                    }
                    Control::Shutdown => break,
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    shutdown_sequence(&shared, &jobs, &hwnd_rx, &mut hwnd, [
        executor_h, hook_h, rawin_h, watchdog_h,
    ]);
}

fn swap_table(
    shared: &Arc<state::Shared>,
    st: &mut DispatchState,
    problems_reported: &mut bool,
    jobs: &crossbeam_channel::Sender<executor::Job>,
) {
    let mut problems = Vec::new();
    let table = state::build_table(&st.rules, &shared.registry, st.suspended, &mut problems);
    shared.table.store(Arc::new(table));
    // one-shot report of unmappable triggers/actions per rebuild
    if !problems.is_empty() && !*problems_reported {
        *problems_reported = true;
        let detail = problems.join("; ");
        let _ = jobs.send(executor::Job::HookProblem { detail });
    }
}

/// Release all latched replacements: inject replacement Ups, clear the table
/// (design §11.7 — on SetMappings, Suspend(true), Shutdown). Runs on the
/// dispatcher thread, so a plain lock is fine here (hook uses try_lock).
fn release_latch(shared: &Arc<state::Shared>) {
    let drained: Vec<(engine::TriggerId, engine::TriggerId)> = shared
        .latch
        .lock()
        .unwrap()
        .drain()
        .collect();
    for (_trigger, repl) in drained {
        hook::inject_trigger_up(repl);
    }
}

fn shutdown_sequence(
    shared: &Arc<state::Shared>,
    jobs: &crossbeam_channel::Sender<executor::Job>,
    hwnd_rx: &mpsc::Receiver<usize>,
    hwnd_slot: &mut Option<usize>,
    handles: [std::thread::JoinHandle<()>; 4],
) {
    let [executor_h, hook_h, rawin_h, watchdog_h] = handles;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, PostThreadMessageW};

    shared.stop.store(true, Ordering::Release);
    shared.playback_cancel.store(true, Ordering::Release);
    release_latch(shared);
    let _ = jobs.send(executor::Job::Quit);

    // wake the hook pump (thread message — checked in the pump loop, never
    // reaches a wndproc [VERIFIED §12.8])
    let tid = shared.hook_tid.load(Ordering::Acquire) as u32;
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, hook::WM_APP_STOP, WPARAM(0), LPARAM(0));
        }
    }
    // wake the rawin pump (window message → wndproc → PostQuitMessage)
    if hwnd_slot.is_none() {
        if let Ok(h) = hwnd_rx.recv_timeout(std::time::Duration::from_millis(300)) {
            *hwnd_slot = Some(h);
        }
    }
    if let Some(h) = hwnd_slot {
        let hwnd = windows::Win32::Foundation::HWND(*h as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), rawin::WM_APP_STOP, WPARAM(0), LPARAM(0));
        }
    }

    let _ = executor_h.join();
    let _ = hook_h.join();
    let _ = rawin_h.join();
    let _ = watchdog_h.join();
}

// ---------------------------------------------------------------------------
// Non-Windows targets are rejected by the compile_error! above; the crate's
// substance (LL hooks, raw input, SendInput) has no user-mode equivalent.
// ---------------------------------------------------------------------------
