//! In-tree stand-in for `rsyn-input` (not imported until the integration
//! wave). Behaves like the real engine at the [`EngineBridge`] seam:
//!
//! - accepts [`Control`] messages on an mpsc pump thread (no-op handling,
//!   `SyncDevices` is remembered for attribution),
//! - emits `DeviceSeen` for every synced device,
//! - simulates a device input every `SIM_PERIOD`: a rotating `InputObserved`
//!   stream that drives "press to identify" demos,
//! - answers `StartMacroRecord` with a demo `MacroRecorded` after
//!   `MACRO_RECORD_SIM_MS`,
//! - hook health is a placeholder `Healthy`.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use rsyn_core::{Device, DeviceKind, MouseButton, Trigger};

use crate::engine_bridge::{
    Control, EngineBridge, EngineEvent, HookHealth, MacroAction, MacroFrame,
};
use crate::mappings;

pub const SIM_PERIOD: Duration = Duration::from_millis(3500);
#[allow(dead_code)]
pub const MACRO_RECORD_SIM_MS: u64 = 1500;

pub struct MockEngine {
    ctrl_tx: Sender<Control>,
    ev_rx: Receiver<EngineEvent>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockEngine {
    pub fn start() -> Self {
        let (ctrl_tx, ctrl_rx) = channel::<Control>();
        let (ev_tx, ev_rx) = channel::<EngineEvent>();
        let handle = std::thread::Builder::new()
            .name("mock-engine".into())
            .spawn(move || pump(ctrl_rx, ev_tx))
            .expect("spawn mock engine thread");
        Self { ctrl_tx, ev_rx, handle: Some(handle) }
    }
}

fn pump(ctrl_rx: Receiver<Control>, ev_tx: Sender<EngineEvent>) {
    let mut devices: Vec<Device> = Vec::new();
    let mut last_sim = Instant::now();
    let mut sim_idx: usize = 0;
    let mut macro_deadline: Option<(Instant, rsyn_core::DeviceId)> = None;

    loop {
        // Deadline-aware control pump; also drives the periodic simulation.
        let timeout = match (&macro_deadline, last_sim.elapsed() >= SIM_PERIOD) {
            (Some((dl, _)), false) => dl.saturating_duration_since(Instant::now()),
            _ => Duration::from_millis(200),
        };
        match ctrl_rx.recv_timeout(timeout) {
            Ok(Control::SyncDevices(devs)) => {
                devices = devs;
                for d in &devices {
                    let _ = ev_tx.send(EngineEvent::DeviceSeen {
                        device: d.id.clone(),
                        name: d.name.clone(),
                        kind: d.kind,
                    });
                }
            }
            Ok(Control::StartMacroRecord { device }) => {
                macro_deadline = Some((Instant::now(), device));
            }
            Ok(Control::CancelMacroRecord) => {
                macro_deadline = None;
            }
            Ok(Control::Shutdown) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }

        if let Some((dl, device)) = &macro_deadline {
            if Instant::now() >= *dl {
                let _ = ev_tx.send(EngineEvent::MacroRecorded {
                    device: device.clone(),
                    frames: demo_macro_frames(),
                });
                macro_deadline = None;
            }
        }

        if !devices.is_empty() && last_sim.elapsed() >= SIM_PERIOD {
            last_sim = Instant::now();
            if let Some((device, trigger)) = simulate_input(&devices, sim_idx) {
                let _ = ev_tx.send(EngineEvent::InputObserved {
                    device: Some(device),
                    trigger,
                });
            }
            sim_idx = sim_idx.wrapping_add(1);
        }
    }
}

/// Rotating simulated input across the connected devices:
/// mouse buttons first (if a mouse is present), then a couple of keys.
fn simulate_input(devices: &[Device], idx: usize) -> Option<(rsyn_core::DeviceId, Trigger)> {
    let mouse = devices.iter().find(|d| d.kind == DeviceKind::Mouse);
    let keyboard = devices.iter().find(|d| d.kind == DeviceKind::Keyboard);

    let mut script: Vec<(rsyn_core::DeviceId, Trigger)> = Vec::new();
    if let Some(m) = mouse {
        for b in [MouseButton::X1, MouseButton::Left, MouseButton::WheelUp, MouseButton::X2] {
            script.push((m.id.clone(), Trigger::Mouse { button: b }));
        }
    }
    if let Some(k) = keyboard {
        for code in [mappings::SIM_KEY_A, mappings::SIM_KEY_B] {
            script.push((k.id.clone(), Trigger::Key { code }));
        }
    }
    script.get(idx % script.len().max(1)).cloned()
}

/// Deterministic demo macro (what the mock "recorder" produces):
/// press and release Q, then press and release W.
pub fn demo_macro_frames() -> Vec<MacroFrame> {
    use mappings::{SIM_KEY_A, SIM_KEY_B};
    vec![
        MacroFrame { action: MacroAction::KeyDown(SIM_KEY_A), delay_ms: 0 },
        MacroFrame { action: MacroAction::KeyUp(SIM_KEY_A), delay_ms: 45 },
        MacroFrame { action: MacroAction::KeyDown(SIM_KEY_B), delay_ms: 120 },
        MacroFrame { action: MacroAction::KeyUp(SIM_KEY_B), delay_ms: 60 },
    ]
}

impl EngineBridge for MockEngine {
    fn label(&self) -> String {
        "Mock engine (rsyn-input pending integration)".into()
    }

    fn send_control(&mut self, ctrl: Control) {
        let _ = self.ctrl_tx.send(ctrl);
    }

    fn poll_events(&mut self, out: &mut Vec<EngineEvent>) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            out.push(ev);
        }
    }

    fn hook_health(&self) -> HookHealth {
        HookHealth::Healthy
    }

    fn shutdown(&mut self) {
        let _ = self.ctrl_tx.send(Control::Shutdown);
        // Drop the sender so the pump exits even without the Shutdown control.
        let (dead_tx, _) = channel();
        self.ctrl_tx = dead_tx;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
