//! The one seam between the GUI and the remap engine.
//!
//! `crates/rsyn-input` is implemented in a parallel wave and is not imported
//! by the GUI yet. Everything the GUI needs from the engine goes through the
//! [`EngineBridge`] trait below, and the engine-owned types ([`Control`],
//! [`EngineEvent`], [`MacroFrame`], [`MacroAction`]) are local mirrors of
//! `docs/ARCHITECTURE.md` §"Engine — rsyn-input" (the source of truth —
//! matched variant-for-variant; canonical data types `Trigger`, `Action`,
//! `KeyCode`, `MouseButton`, `DeviceId`, `DeviceKind` are re-used from
//! `rsyn-core` exactly as the contract says).
//!
//! Integration wave: implement `EngineBridge` for a thin wrapper around
//! `rsyn_input::InputEngine::start(ctrl_rx, ev_tx, dpi_stage_cb)` and add two
//! `From` conversions (rsyn-input Control/EngineEvent ⇄ these mirrors). No UI
//! code changes needed beyond choosing the bridge in `app.rs`.

use serde::{Deserialize, Serialize};

use rsyn_core::{Device, DeviceId, DeviceKind, MouseButton, Trigger};
use rsyn_core::keys::KeyCode;

// ---------------------------------------------------------------------------
// Mirrored engine-owned types (ARCHITECTURE.md §Engine — source of truth)
// ---------------------------------------------------------------------------

/// Contract mirror — some payloads are unused by the mock but kept for the
/// rsyn-input swap (one conversion seam).
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum Control {
    /// App re-syncs after hotplug/scan.
    SyncDevices(Vec<Device>),
    SetMappings { device: DeviceId, rules: Vec<rsyn_core::MappingRule> },
    ClearMappings { device: DeviceId },
    /// Remap pause-switch (e.g. while gaming the UI).
    Suspend(bool),
    StartMacroRecord { device: DeviceId },
    CancelMacroRecord,
    Shutdown,
}

/// Contract mirror of rsyn-input's EngineEvent — variants the mock never
/// emits (DeviceChange / HookProblem / Fatal) stay for the integration swap.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum EngineEvent {
    DeviceSeen { device: DeviceId, name: String, kind: DeviceKind },
    DeviceChange { added: bool, device: DeviceId },
    /// `None` = unattributed input.
    InputObserved { device: Option<DeviceId>, trigger: Trigger },
    MacroRecorded { device: DeviceId, frames: Vec<MacroFrame> },
    HookProblem { detail: String },
    Fatal(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroFrame {
    pub action: MacroAction,
    pub delay_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroAction {
    KeyDown(KeyCode),
    KeyUp(KeyCode),
    MouseDown(MouseButton),
    MouseUp(MouseButton),
}

// ---------------------------------------------------------------------------
// Bridge trait — the only thing the GUI knows about the engine
// ---------------------------------------------------------------------------

/// Hook health shown in the status line (placeholder until the real engine
/// reports heartbeat/liveness).
/// Placeholder variants Degraded/Down surface real hook problems post-integration.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookHealth {
    Healthy,
    Degraded(String),
    Down(String),
}

impl HookHealth {
    #[allow(dead_code)]
    pub fn label(&self) -> String {
        match self {
            HookHealth::Healthy => "healthy".into(),
            HookHealth::Degraded(d) => format!("degraded — {d}"),
            HookHealth::Down(d) => format!("down — {d}"),
        }
    }
}

/// One object, one set of conversions: the GUI holds `Box<dyn EngineBridge>`.
pub trait EngineBridge: Send {
    /// Shown in the status line, e.g. "Mock engine" / "rsyn-input 0.1.0".
    fn label(&self) -> String;
    fn send_control(&mut self, ctrl: Control);
    /// Drain all pending engine events (non-blocking).
    fn poll_events(&mut self, out: &mut Vec<EngineEvent>);
    fn hook_health(&self) -> HookHealth;
    /// Stop engine threads (called once, on app exit).
    fn shutdown(&mut self);

    /// Provide frames for `Action::Macro { id }` rules. No-op for engines
    /// that don't play macros (the mock); the real engine requires it before
    /// `SetMappings` containing Macro rules.
    fn register_macro(&mut self, _id: &str, _frames: Vec<MacroFrame>) {}
}
