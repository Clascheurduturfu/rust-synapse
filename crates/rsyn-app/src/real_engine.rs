//! The real engine bridge: wraps `rsyn_input::InputEngine` behind the
//! [`EngineBridge`] seam (see `engine_bridge.rs`). All GUI code keeps talking
//! to the mirror types; the per-variant conversions live here and nowhere
//! else — this is the one integration file.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rsyn_core::DeviceId;

use crate::engine_bridge::{
    Control, EngineBridge, EngineEvent, HookHealth, MacroAction, MacroFrame,
};

pub struct RealEngine {
    engine: Option<rsyn_input::InputEngine>,
    ctrl_tx: Sender<rsyn_input::Control>,
    ev_rx: Receiver<rsyn_input::EngineEvent>,
    /// Heartbeat liveness sampling: the engine exposes a QPC µs stamp that
    /// advances ~1×/s while the hook loop is alive.
    last_hb: u64,
    hb_changed_at: Option<Instant>,
    fatal: Option<String>,
}

impl RealEngine {
    pub fn start(
        dpi_stage_cb: Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    ) -> Result<Self, rsyn_input::EngineError> {
        let (ctrl_tx, ctrl_rx) = channel::<rsyn_input::Control>();
        let (ev_tx, ev_rx) = channel::<rsyn_input::EngineEvent>();
        let engine = rsyn_input::InputEngine::start(ctrl_rx, ev_tx, dpi_stage_cb)?;
        Ok(Self {
            engine: Some(engine),
            ctrl_tx,
            ev_rx,
            last_hb: 0,
            hb_changed_at: None,
            fatal: None,
        })
    }
}

fn ctrl_to_real(ctrl: Control) -> rsyn_input::Control {
    match ctrl {
        Control::SyncDevices(d) => rsyn_input::Control::SyncDevices(d),
        Control::SetMappings { device, rules } => {
            rsyn_input::Control::SetMappings { device, rules }
        }
        Control::ClearMappings { device } => rsyn_input::Control::ClearMappings { device },
        Control::Suspend(s) => rsyn_input::Control::Suspend(s),
        Control::StartMacroRecord { device } => {
            rsyn_input::Control::StartMacroRecord { device }
        }
        Control::CancelMacroRecord => rsyn_input::Control::CancelMacroRecord,
        Control::Shutdown => rsyn_input::Control::Shutdown,
    }
}

fn frame_to_real(f: MacroFrame) -> rsyn_input::MacroFrame {
    rsyn_input::MacroFrame {
        action: match f.action {
            MacroAction::KeyDown(c) => rsyn_input::MacroAction::KeyDown(c),
            MacroAction::KeyUp(c) => rsyn_input::MacroAction::KeyUp(c),
            MacroAction::MouseDown(b) => rsyn_input::MacroAction::MouseDown(b),
            MacroAction::MouseUp(b) => rsyn_input::MacroAction::MouseUp(b),
        },
        delay_ms: f.delay_ms,
    }
}

fn frame_to_mirror(f: rsyn_input::MacroFrame) -> MacroFrame {
    MacroFrame {
        action: match f.action {
            rsyn_input::MacroAction::KeyDown(c) => MacroAction::KeyDown(c),
            rsyn_input::MacroAction::KeyUp(c) => MacroAction::KeyUp(c),
            rsyn_input::MacroAction::MouseDown(b) => MacroAction::MouseDown(b),
            rsyn_input::MacroAction::MouseUp(b) => MacroAction::MouseUp(b),
        },
        delay_ms: f.delay_ms,
    }
}

fn ev_to_mirror(ev: rsyn_input::EngineEvent) -> EngineEvent {
    match ev {
        rsyn_input::EngineEvent::DeviceSeen { device, name, kind } => {
            EngineEvent::DeviceSeen { device, name, kind }
        }
        rsyn_input::EngineEvent::DeviceChange { added, device } => {
            EngineEvent::DeviceChange { added, device }
        }
        rsyn_input::EngineEvent::InputObserved { device, trigger } => {
            EngineEvent::InputObserved { device, trigger }
        }
        rsyn_input::EngineEvent::MacroRecorded { device, frames } => {
            EngineEvent::MacroRecorded {
                device,
                frames: frames.into_iter().map(frame_to_mirror).collect(),
            }
        }
        rsyn_input::EngineEvent::HookProblem { detail } => {
            EngineEvent::HookProblem { detail }
        }
        rsyn_input::EngineEvent::Fatal(msg) => EngineEvent::Fatal(msg),
    }
}

impl EngineBridge for RealEngine {
    fn label(&self) -> String {
        "rsyn-input (live hooks)".into()
    }

    fn send_control(&mut self, ctrl: Control) {
        let _ = self.ctrl_tx.send(ctrl_to_real(ctrl));
    }

    fn poll_events(&mut self, out: &mut Vec<EngineEvent>) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            if let rsyn_input::EngineEvent::Fatal(ref m) = ev {
                self.fatal = Some(m.clone());
            }
            out.push(ev_to_mirror(ev));
        }
        // Heartbeat sampling: advances ~1×/s while the hook pump is alive.
        if let Some(eng) = &self.engine {
            let hb = eng.debug_last_heartbeat_us();
            if hb != self.last_hb {
                self.last_hb = hb;
                self.hb_changed_at = Some(Instant::now());
            }
        }
    }

    fn hook_health(&self) -> HookHealth {
        if let Some(f) = &self.fatal {
            return HookHealth::Down(f.clone());
        }
        if self.engine.is_none() {
            return HookHealth::Down("engine stopped".into());
        }
        match self.hb_changed_at {
            Some(at) if at.elapsed() < Duration::from_secs(3) => HookHealth::Healthy,
            Some(at) => HookHealth::Degraded(format!(
                "heartbeat stale for {}s",
                at.elapsed().as_secs()
            )),
            None => HookHealth::Degraded("heartbeat not seen yet".into()),
        }
    }

    fn shutdown(&mut self) {
        let _ = self.ctrl_tx.send(rsyn_input::Control::Shutdown);
        self.engine = None; // Drop joins the engine threads.
    }

    fn register_macro(&mut self, id: &str, frames: Vec<MacroFrame>) {
        if let Some(eng) = &self.engine {
            let _ = eng.register_macro(id, frames.into_iter().map(frame_to_real).collect());
        }
    }
}
