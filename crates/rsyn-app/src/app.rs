//! App state + per-frame orchestration (threading model per
//! `docs/ARCHITECTURE.md`: the app owns enumeration calls, ConfigStore,
//! protocol handles, channel wiring and the engine lifetime; the UI thread
//! only drains channels and spawns fire-and-forget workers).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rsyn_core::{Action, ConfigStore, Device, DeviceId, MappingRule, Trigger};

use crate::assets::AssetCache;
use crate::bg_worker::{self, BgMsg, ProbeData, ProbeKind};
use crate::engine_bridge::{Control, EngineBridge, EngineEvent};
use crate::macros_store::{self, MacroDef};
use crate::mappings;
use crate::mock_engine::MockEngine;
use crate::ondevice::OnDeviceUi;
use crate::real_engine::RealEngine;
use crate::ui::assign_dialog::AssignDialog;
use crate::ui::macros_page::MacrosUi;
use crate::ui::profiles_page::ProfilesUi;
use crate::updater::{
    self, DiscoveryOutcome, ReleaseCandidate, SemVer, UpdateBgMsg, UpdateChannel, UpdateStatus,
    UpdaterUiState,
};

pub const FLASH_DURATION: Duration = Duration::from_millis(1200);
const PROFILE_POLL_INTERVAL: Duration = Duration::from_millis(750);
const PROFILE_TOAST_DURATION: Duration = Duration::from_secs(4);

#[derive(Clone, Debug)]
pub struct ProfileSwitchToast {
    pub device_name: String,
    pub slot_id: u8,
    pub profile_name: String,
    pub at: Instant,
}

#[derive(Clone, Debug)]
pub struct HeadsetUi {
    pub haptics_on: bool,
    pub haptics_intensity: f32,
    pub color: [u8; 3],
}

impl Default for HeadsetUi {
    fn default() -> Self {
        Self { haptics_on: true, haptics_intensity: 50.0, color: [0x44, 0xD6, 0x2C] }
    }
}

#[derive(Clone, Debug)]
pub struct LightingUi {
    pub color: [u8; 3],
    pub effect: rsyn_core::LightingEffect,
    pub brightness: f32,
    pub applying: bool,
    pub last_result: Option<(bool, String)>,
}

impl Default for LightingUi {
    fn default() -> Self {
        Self {
            color: [0x44, 0xD6, 0x2C],
            effect: rsyn_core::LightingEffect::Static,
            brightness: 100.0,
            applying: false,
            last_result: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PerformanceUi {
    pub stages_enabled: bool,
    pub stages: [u16; 5],
    pub active_stage: usize,
    pub polling_hz: u16,
    pub initialized_from_probe: bool,
    pub applying: bool,
    pub last_result: Option<(bool, String)>,
}

impl Default for PerformanceUi {
    fn default() -> Self {
        Self {
            stages_enabled: true,
            stages: [800, 1600, 3200, 6400, 12000],
            active_stage: 1,
            polling_hz: 1000,
            initialized_from_probe: false,
            applying: false,
            last_result: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Dashboard,
    Device(DeviceId),
    Macros,
    Profiles,
    About,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub stamp: String,
    pub message: String,
    pub count: usize,
}

impl LogEntry {
    pub fn format_line(&self) -> String {
        if self.count > 1 {
            format!("[{}] {} (×{})", self.stamp, self.message, self.count)
        } else {
            format!("[{}] {}", self.stamp, self.message)
        }
    }
}

pub struct RustSynapseApp {
    bg_tx: Sender<BgMsg>,
    bg_rx: Receiver<BgMsg>,

    pub engine: Box<dyn EngineBridge>,
    pub engine_unavailable_reason: Option<String>,

    pub devices_snapshot: std::sync::Arc<std::sync::Mutex<Vec<Device>>>,
    pub dpi_stages: std::sync::Arc<std::sync::Mutex<HashMap<DeviceId, Vec<u16>>>>,

    pub devices: Vec<Device>,
    pub probes: HashMap<DeviceId, ProbeData>,
    pub enumerating: bool,
    pub probing: HashSet<DeviceId>,

    pub mappings: HashMap<DeviceId, Vec<MappingRule>>,
    pub suspended: bool,

    pub page: Page,
    pub last_active_device: Option<DeviceId>,
    pub nav_back: Vec<Page>,
    pub nav_forward: Vec<Page>,

    pub identify_device: Option<DeviceId>,
    pub flash: Option<(DeviceId, Trigger, Instant)>,

    pub assign: Option<AssignDialog>,

    pub profiles_ui: ProfilesUi,
    pub macros_ui: MacrosUi,
    pub headset_ui: HashMap<DeviceId, HeadsetUi>,
    pub lighting_ui: HashMap<DeviceId, LightingUi>,
    pub perf_ui: HashMap<DeviceId, PerformanceUi>,
    pub ondevice_ui: HashMap<DeviceId, OnDeviceUi>,

    pub assets: AssetCache,

    pub macros: Vec<MacroDef>,
    pub recording: Option<(DeviceId, Instant)>,

    pub store: Option<ConfigStore>,
    pub config_error: Option<String>,

    pub hook_problems: Vec<String>,
    pub fatal: Option<String>,

    pub applied_startup: bool,
    pub initial_page_arg: Option<String>,
    pub profile_toast: Option<ProfileSwitchToast>,
    pub updater: UpdaterUiState,
    pub pending_restart_for_update: bool,

    pub log_entries: VecDeque<LogEntry>,
    pub log: VecDeque<String>,
}

impl RustSynapseApp {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        crate::theme::apply(&cc.egui_ctx);

        let (bg_tx, bg_rx) = std::sync::mpsc::channel::<BgMsg>();
        bg_worker::spawn_enumerate(bg_tx.clone());

        let devices_snapshot: std::sync::Arc<std::sync::Mutex<Vec<Device>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let dpi_stages: std::sync::Arc<std::sync::Mutex<HashMap<DeviceId, Vec<u16>>>> =
            std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
        let (engine, engine_start_error) = {
            let snap = devices_snapshot.clone();
            let stages_map = dpi_stages.clone();
            let bg_for_dpi = bg_tx.clone();
            let dpi_cb: std::sync::Arc<dyn Fn(&DeviceId, u8) + Send + Sync> =
                std::sync::Arc::new(move |dev_id, stage| {
                    let dev = snap.lock().unwrap().iter().find(|d| &d.id == dev_id).cloned();
                    let dpi = stages_map
                        .lock()
                        .unwrap()
                        .get(dev_id)
                        .and_then(|v| v.get(stage.saturating_sub(1) as usize).copied());
                    let bg = bg_for_dpi.clone();
                    std::thread::spawn(move || {
                        let (Some(dev), Some(dpi)) = (dev, dpi) else {
                            let _ = bg.send(BgMsg::Log(format!(
                                "DPI stage {stage}: device unknown or no DPI stages configured for it"
                            )));
                            return;
                        };
                        match rsyn_core::open_protocol(&dev) {
                            Some(mut proto) => match proto.set_dpi_stage(stage, dpi) {
                                Ok(()) => {
                                    let _ = bg.send(BgMsg::Log(format!(
                                        "DPI stage {stage} ({dpi}) applied on {}",
                                        dev.name
                                    )));
                                }
                                Err(e) => {
                                    let _ = bg.send(BgMsg::Log(format!(
                                        "DPI stage apply failed on {}: {e}",
                                        dev.name
                                    )));
                                }
                            },
                            None => {
                                let _ = bg.send(BgMsg::Log(format!(
                                    "{}: no vendor protocol channel — DPI stage not applied",
                                    dev.name
                                )));
                            }
                        }
                    });
                });
            match RealEngine::start(dpi_cb) {
                Ok(re) => (Box::new(re) as Box<dyn EngineBridge>, None),
                Err(err) => (
                    Box::new(MockEngine::start()) as Box<dyn EngineBridge>,
                    Some(err.to_string()),
                ),
            }
        };
        let macros = macros_store::load_stored();

        let (store, config_error) = match ConfigStore::load_default() {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e.to_string())),
        };

        let engine_unavailable_reason = engine_start_error.as_ref().map(|e| {
            if e.to_lowercase().contains("already") {
                "Another Rust Synapse instance is already running".to_string()
            } else {
                e.clone()
            }
        });

        let mut app = Self {
            bg_tx,
            bg_rx,
            engine,
            engine_unavailable_reason,
            devices_snapshot,
            dpi_stages,
            devices: Vec::new(),
            probes: HashMap::new(),
            enumerating: true,
            probing: HashSet::new(),
            mappings: HashMap::new(),
            suspended: false,
            page: Page::Dashboard,
            last_active_device: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            identify_device: None,
            flash: None,
            assign: None,
            profiles_ui: ProfilesUi::default(),
            macros_ui: MacrosUi::default(),
            headset_ui: HashMap::new(),
            lighting_ui: HashMap::new(),
            perf_ui: HashMap::new(),
            ondevice_ui: HashMap::new(),
            assets: AssetCache::default(),
            macros,
            recording: None,
            store,
            config_error,
            hook_problems: Vec::new(),
            fatal: None,
            applied_startup: false,
            initial_page_arg: std::env::args()
                .find_map(|a| a.strip_prefix("--page=").map(str::to_string)),
            profile_toast: None,
            updater: UpdaterUiState::default(),
            pending_restart_for_update: false,
            log_entries: VecDeque::new(),
            log: VecDeque::new(),
        };
        app.log_line(format!(
            "Rust Synapse v{} started — {}",
            env!("CARGO_PKG_VERSION"),
            app.engine.label()
        ));
        if let Some(e) = &app.config_error {
            app.log_line(format!("config store unavailable: {e}"));
        }
        if let Some(reason) = &app.engine_unavailable_reason {
            app.log_line(format!(
                "Engine unavailable: {reason} — remapping off"
            ));
        }
        if !app.macros.is_empty() {
            app.log_line(format!("loaded {} persisted macro(s)", app.macros.len()));
            app.register_all_macros();
        }
        if let Some(ready_path) = std::env::args().find_map(|a| a.strip_prefix("--update-ready-file=").map(str::to_string)) {
            if let Some(parent) = std::path::Path::new(&ready_path).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&ready_path, b"ok");
        }
        let now = updater::now_epoch_secs();
        if app.updater.prefs.launch_check_due(now) {
            app.check_for_updates();
        }
        app
    }

    // -- navigation ---------------------------------------------------------

    pub fn navigate_to(&mut self, next: Page) {
        if let Page::Device(id) = &next {
            self.last_active_device = Some(id.clone());
        }
        if self.page != next {
            self.nav_back.push(self.page.clone());
            if self.nav_back.len() > 32 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
            self.page = next;
        }
    }

    #[allow(dead_code)]
    pub fn navigate_back(&mut self) {
        if let Some(prev) = self.nav_back.pop() {
            self.nav_forward.push(self.page.clone());
            self.page = prev;
        }
    }

    #[allow(dead_code)]
    pub fn navigate_forward(&mut self) {
        if let Some(next) = self.nav_forward.pop() {
            self.nav_back.push(self.page.clone());
            self.page = next;
        }
    }

    // -- helpers ------------------------------------------------------------

    pub fn razer_devices(&self) -> Vec<&Device> {
        self.devices.iter().filter(|d| is_razer_device(d)).collect()
    }

    pub fn device_by_id(&self, id: &DeviceId) -> Option<&Device> {
        self.devices.iter().find(|d| &d.id == id)
    }

    pub fn devices_for_pid(&self, pid: u16) -> Vec<&Device> {
        self.devices.iter().filter(|d| d.pid == pid).collect()
    }

    pub fn device_name(&self, id: &DeviceId) -> String {
        self.device_by_id(id)
            .map(|d| sanitize_ascii(&d.name))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.0.clone())
    }

    pub fn probe_of(&self, id: &DeviceId) -> Option<&ProbeData> {
        self.probes.get(id)
    }

    #[allow(dead_code)]
    pub fn macro_name(&self, id: &str) -> Option<String> {
        self.macros.iter().find(|m| m.id == id).map(|m| m.name.clone())
    }

    pub fn action_text(&self, action: &Action) -> String {
        let macros = &self.macros;
        mappings::action_label(action, &|id: &str| {
            macros.iter().find(|m| m.id == id).map(|m| m.name.clone())
        })
    }

    pub fn active_profile_is_ondevice(&self, d: &Device) -> bool {
        if let Some(st) = self.ondevice_ui.get(&d.id) {
            match &st.active_source {
                Some(crate::ondevice::ActiveProfileSource::OnDevice(_)) => return true,
                Some(crate::ondevice::ActiveProfileSource::Pc(_)) => return false,
                None => {}
            }
        }
        if let Some(store) = &self.store {
            if let Some(name) = store.active_profile(d.pid) {
                let clean = sanitize_ascii(&name);
                if !clean.is_empty() && store.profiles(d.pid).iter().any(|p| p.name == name) {
                    return false;
                }
            }
        }
        self.ondevice_ui
            .get(&d.id)
            .and_then(|st| st.profiles.as_ref())
            .and_then(|s| s.active)
            .is_some()
    }

    pub fn active_profile_label(&self, d: &Device) -> String {
        if let Some(st) = self.ondevice_ui.get(&d.id) {
            match &st.active_source {
                Some(crate::ondevice::ActiveProfileSource::OnDevice(slot_id)) => {
                    let raw = st
                        .profiles
                        .as_ref()
                        .and_then(|s| s.names.get(slot_id).map(|n| n.as_str()));
                    return display_profile_name(*slot_id, raw);
                }
                Some(crate::ondevice::ActiveProfileSource::Pc(name)) => {
                    let clean = sanitize_profile_name(name);
                    if !clean.is_empty() {
                        return clean;
                    }
                }
                None => {}
            }
        }
        if let Some(store) = &self.store {
            if let Some(name) = store.active_profile(d.pid) {
                let clean = sanitize_profile_name(&name);
                if !clean.is_empty() && store.profiles(d.pid).iter().any(|p| p.name == name) {
                    return clean;
                }
            }
        }
        if let Some(st) = self.ondevice_ui.get(&d.id) {
            if let Some(snap) = &st.profiles {
                if let Some(active_id) = snap.active {
                    let raw = snap.names.get(&active_id).map(|s| s.as_str());
                    return display_profile_name(active_id, raw);
                }
            }
        }
        "Default".to_string()
    }

    pub fn bg_tx(&self) -> Sender<BgMsg> {
        self.bg_tx.clone()
    }

    pub fn clear_active_pc_profile(&self, pid: u16) {
        if let Some(base) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
            let _ = std::fs::remove_file(
                base.join("RustSynapse")
                    .join("profiles")
                    .join(format!("{pid:04X}.active")),
            );
        }
    }

    /// Switch the device to a saved PC profile (software remaps active in engine).
    pub fn select_pc_profile(&mut self, pid: u16, name: &str) {
        let Ok(store) = ConfigStore::load_default() else { return };
        if store.set_active_profile(pid, name).is_err() {
            return;
        }
        if let Some(p) = store.profiles(pid).into_iter().find(|x| x.name == name) {
            self.push_profile_to_engine(pid, p.mappings, p.dpi_stages);
            let dev_ids: Vec<DeviceId> = self.devices_for_pid(pid).iter().map(|d| d.id.clone()).collect();
            for id in dev_ids {
                self.ondevice_ui_mut(&id).active_source =
                    Some(crate::ondevice::ActiveProfileSource::Pc(name.to_string()));
            }
            self.log_line(format!("PID {pid:04X}: switched active profile to PC '{name}'"));
        }
    }

    /// Switch the device to an on-device profile slot, clearing any PC override and
    /// triggering one safe read-back of that slot's active bindings.
    pub fn select_ondevice_profile(&mut self, dev: &Device, slot_id: u8) {
        self.clear_active_pc_profile(dev.pid);
        self.push_profile_to_engine(dev.pid, Vec::new(), Vec::new());

        let (already_hw_active, layer_code) = {
            let st = self.ondevice_ui_mut(&dev.id);
            st.active_source = Some(crate::ondevice::ActiveProfileSource::OnDevice(slot_id));
            st.buttons_loaded_for = None;
            st.keys_loaded_for = None;
            st.written.clear();
            st.keys_written.clear();
            let hw = st.profiles.as_ref().and_then(|s| s.active);
            (hw == Some(slot_id), st.layer.code())
        };

        if !already_hw_active {
            let st = self.ondevice_ui_mut(&dev.id);
            st.profile_op_running = true;
            st.profile_poll_epoch = st.profile_poll_epoch.wrapping_add(1);
            bg_worker::spawn_ondevice_profile_op(
                self.bg_tx(),
                dev.clone(),
                bg_worker::DeviceProfileOp::Activate(slot_id),
            );
        } else {
            self.trigger_layer_readback(dev, slot_id, layer_code);
        }
    }

    /// Trigger one read-back of the given slot + layer if not already loaded.
    pub fn trigger_layer_readback(&mut self, dev: &Device, slot_id: u8, layer_code: u8) {
        let caps = self.probe_of(&dev.id).and_then(|p| p.caps);
        if dev.kind == rsyn_core::DeviceKind::Keyboard {
            let st = self.ondevice_ui_mut(&dev.id);
            if st.keys_loaded_for != Some((slot_id, layer_code)) && !st.keys_reading {
                st.keys_reading = true;
                st.keys_read_error = None;
                bg_worker::spawn_ondevice_read_keys(self.bg_tx(), dev.clone(), slot_id, layer_code);
            }
        } else if dev.kind == rsyn_core::DeviceKind::Mouse
            && caps.map(|c| c.remap_on_device).unwrap_or(false)
        {
            let st = self.ondevice_ui_mut(&dev.id);
            if st.buttons_loaded_for != Some((slot_id, layer_code)) && !st.buttons_reading {
                st.buttons_reading = true;
                st.read_error = None;
                let mut ids: Vec<u8> = crate::ondevice::trinity_side_buttons()
                    .iter()
                    .map(|(_, id)| *id)
                    .collect();
                ids.extend(crate::ondevice::standard_buttons().iter().map(|(_, id)| *id));
                bg_worker::spawn_ondevice_read_buttons(
                    self.bg_tx(),
                    dev.clone(),
                    Some(slot_id),
                    layer_code,
                    ids,
                );
            }
        }
    }

    /// Append a log line, aggregating consecutive or recent identical errors
    /// into a single `(×N)` line so background failures never flood the log.
    pub fn log_line(&mut self, line: impl Into<String>) {
        let msg = sanitize_ascii(&line.into());
        let stamp = now_hms();
        let is_err_like = msg.contains("FAILED") || msg.contains("FATAL") || msg.contains("PROBLEM") || msg.contains("unavailable");
        if let Some(front) = self.log_entries.front_mut() {
            if front.message == msg {
                front.count += 1;
                front.stamp = stamp;
                if let Some(first_str) = self.log.front_mut() {
                    *first_str = front.format_line();
                }
                return;
            }
        }
        if is_err_like {
            if let Some(pos) = self.log_entries.iter().position(|e| e.message == msg) {
                if pos < 12 {
                    let mut entry = self.log_entries.remove(pos).unwrap();
                    self.log.remove(pos);
                    entry.count += 1;
                    entry.stamp = stamp;
                    let formatted = entry.format_line();
                    self.log_entries.push_front(entry);
                    self.log.push_front(formatted);
                    return;
                }
            }
        }
        let entry = LogEntry { stamp, message: msg, count: 1 };
        let formatted = entry.format_line();
        self.log_entries.push_front(entry);
        self.log.push_front(formatted);
        while self.log_entries.len() > 250 {
            self.log_entries.pop_back();
            self.log.pop_back();
        }
    }

    pub fn refresh_devices(&mut self) {
        if self.enumerating {
            return;
        }
        self.enumerating = true;
        bg_worker::spawn_enumerate(self.bg_tx.clone());
        self.log_line("re-scanning HID devices...");
    }

    pub fn request_probe(&mut self, dev: &Device, kind: ProbeKind) {
        if self.probing.contains(&dev.id) {
            return;
        }
        self.probing.insert(dev.id.clone());
        bg_worker::spawn_probe(self.bg_tx.clone(), dev.clone(), kind);
    }

    pub fn headset_ui(&mut self, id: &DeviceId) -> HeadsetUi {
        self.headset_ui.entry(id.clone()).or_default().clone()
    }

    pub fn set_headset_ui(&mut self, id: DeviceId, ui: HeadsetUi) {
        self.headset_ui.insert(id, ui);
    }

    pub fn lighting_ui(&mut self, id: &DeviceId) -> LightingUi {
        self.lighting_ui.entry(id.clone()).or_default().clone()
    }

    pub fn set_lighting_ui(&mut self, id: DeviceId, ui: LightingUi) {
        self.lighting_ui.insert(id, ui);
    }

    pub fn perf_ui(&mut self, id: &DeviceId) -> PerformanceUi {
        self.perf_ui.entry(id.clone()).or_default().clone()
    }

    pub fn set_perf_ui(&mut self, id: DeviceId, ui: PerformanceUi) {
        self.perf_ui.insert(id, ui);
    }

    pub fn ondevice_ui(&mut self, id: &DeviceId) -> OnDeviceUi {
        self.ondevice_ui.entry(id.clone()).or_default().clone()
    }

    pub fn set_ondevice_ui(&mut self, id: &DeviceId, st: OnDeviceUi) {
        self.ondevice_ui.insert(id.clone(), st);
    }

    pub fn ondevice_ui_mut(&mut self, id: &DeviceId) -> &mut OnDeviceUi {
        self.ondevice_ui.entry(id.clone()).or_default()
    }

    pub fn commit_assignment(&mut self, device: &DeviceId, trigger: Trigger, action: Action) {
        if let Action::Macro { id } = &action {
            self.sync_macro_to_engine(id);
        }
        let rules = self.mappings.entry(device.clone()).or_default();
        mappings::upsert_rule(rules, trigger.clone(), action.clone());
        self.engine.send_control(Control::SetMappings {
            device: device.clone(),
            rules: rules.clone(),
        });
        self.log_line(format!(
            "assign on {}: {} -> {} (engine notified)",
            self.device_name(device),
            mappings::trigger_long_label(&trigger),
            self.action_text(&action)
        ));
    }

    pub fn send_engine_control(&mut self, ctrl: Control, note: &str) {
        self.engine.send_control(ctrl);
        self.log_line(format!("engine control: {note}"));
    }

    pub fn register_all_macros(&mut self) {
        let ids: Vec<String> = self.macros.iter().map(|m| m.id.clone()).collect();
        for id in &ids {
            self.sync_macro_to_engine(id);
        }
    }

    pub fn sync_macro_to_engine(&mut self, id: &str) {
        let Some(m) = self.macros.iter().find(|m| m.id == id) else { return };
        self.engine.register_macro(&m.id, m.frames.clone());
    }

    pub fn persist_macros(&mut self) {
        if let Err(e) = macros_store::persist(&self.macros) {
            self.log_line(format!("macro save failed: {e}"));
        }
    }

    pub fn push_profile_to_engine(
        &mut self,
        pid: u16,
        mappings: Vec<MappingRule>,
        dpi_stages: Vec<u16>,
    ) {
        self.register_all_macros();
        let devices: Vec<Device> = self.devices_for_pid(pid).into_iter().cloned().collect();
        for d in devices {
            self.mappings.insert(d.id.clone(), mappings.clone());
            self.dpi_stages
                .lock()
                .unwrap()
                .insert(d.id.clone(), dpi_stages.clone());
            self.engine.send_control(Control::SetMappings {
                device: d.id.clone(),
                rules: mappings.clone(),
            });
        }
    }

    // -- per-frame drains ----------------------------------------------------

    fn drain_background(&mut self) {
        let mut msgs = Vec::new();
        while let Ok(msg) = self.bg_rx.try_recv() {
            msgs.push(msg);
        }
        for msg in msgs {
            match msg {
                BgMsg::Enumerated(devs) => {
                    self.enumerating = false;
                    self.probes.clear();
                    self.probing.clear();
                    let count = devs.len();
                    self.devices = devs;
                    *self.devices_snapshot.lock().unwrap() = self.devices.clone();
                    let to_probe = self.devices.clone();
                    for d in &to_probe {
                        self.request_probe(d, ProbeKind::Full);
                    }
                    self.engine.send_control(Control::SyncDevices(self.devices.clone()));
                    self.log_line(format!("found {count} HID device(s)"));

                    if !self.applied_startup {
                        self.applied_startup = true;
                        let active: Vec<(u16, String, Vec<MappingRule>, Vec<u16>)> =
                            if let Some(store) = &self.store {
                                let pids: std::collections::BTreeSet<u16> =
                                    self.devices.iter().map(|d| d.pid).collect();
                                let mut v = Vec::new();
                                for pid in pids {
                                    if let Some(name) = store.active_profile(pid) {
                                        if let Some(p) = store
                                            .profiles(pid)
                                            .into_iter()
                                            .find(|p| p.name == name)
                                        {
                                            v.push((pid, p.name, p.mappings, p.dpi_stages));
                                        }
                                    }
                                }
                                v
                            } else {
                                Vec::new()
                            };
                        for (pid, name, mappings, dpi) in active {
                            self.push_profile_to_engine(pid, mappings, dpi);
                            self.log_line(format!(
                                "active profile '{name}' applied (PID {pid:04X})"
                            ));
                        }
                    }

                    if self.last_active_device.is_none() {
                        if let Some(first) = self.razer_devices().first() {
                            self.last_active_device = Some(first.id.clone());
                        }
                    }
                    if self.profiles_ui.selected_pid.is_none() {
                        if let Some(first) = self.razer_devices().first() {
                            self.profiles_ui.selected_pid = Some(first.pid);
                        }
                    }
                    if let Some(arg) = self.initial_page_arg.take() {
                        self.apply_initial_page_arg(&arg);
                    }
                    let pid = self.profiles_ui.selected_pid;
                    if let (Some(store), Some(pid)) = (&self.store, pid) {
                        self.profiles_ui.reload(store, pid);
                    }
                }
                BgMsg::Probed { device, data } => {
                    self.probing.remove(&device);
                    if let Some(fw) = &data.firmware {
                        self.log_line(format!("{}: firmware {fw}", self.device_name(&device)));
                    }
                    if !data.opened {
                        self.log_line(format!(
                            "{}: no vendor protocol channel — host remapping active",
                            self.device_name(&device)
                        ));
                    }
                    // Seed PerformanceUi once from live probe values.
                    if data.opened {
                        let mut p = self.perf_ui(&device);
                        if !p.initialized_from_probe {
                            if let Some(dpi) = data.dpi {
                                p.stages[p.active_stage] = dpi;
                            }
                            if let Some(hz) = data.polling_hz {
                                p.polling_hz = hz;
                            }
                            p.initialized_from_probe = true;
                            self.set_perf_ui(device.clone(), p);
                        }
                        if let Some(pct) = data.brightness_pct {
                            let mut l = self.lighting_ui(&device);
                            l.brightness = f32::from(pct);
                            self.set_lighting_ui(device.clone(), l);
                        }
                        if let Some(gm) = data.game_mode {
                            self.ondevice_ui_mut(&device).game_mode = Some(gm);
                        }
                        // If device supports on-device profiles, safely fetch its profile list once
                        // so Dashboard, header dropdown & Profiles show real device profiles immediately.
                        if data.caps.map(|c| c.remap_on_device).unwrap_or(false) {
                            let st = self.ondevice_ui(&device);
                            if !st.profiles_queried && !st.profiles_loading {
                                if let Some(dev) = self.device_by_id(&device).cloned() {
                                    self.ondevice_ui_mut(&device).profiles_loading = true;
                                    bg_worker::spawn_ondevice_profiles(self.bg_tx.clone(), dev);
                                }
                            }
                        }
                    }
                    self.probes.insert(device, data);
                }
                BgMsg::Applied { device, ok, detail } => {
                    if let Some(l) = self.lighting_ui.get_mut(&device) {
                        l.applying = false;
                        l.last_result = Some((ok, detail.clone()));
                    }
                    self.log_line(format!(
                        "{}: lighting apply {} ({detail})",
                        self.device_name(&device),
                        if ok { "ok" } else { "FAILED" }
                    ));
                }
                BgMsg::PerformanceApplied { device, ok, dpi, polling_hz, detail } => {
                    if let Some(p) = self.perf_ui.get_mut(&device) {
                        p.applying = false;
                        if let Some(d) = dpi {
                            p.stages[p.active_stage] = d;
                        }
                        if let Some(hz) = polling_hz {
                            p.polling_hz = hz;
                        }
                        p.last_result = Some((ok, detail.clone()));
                    }
                    self.log_line(format!(
                        "{}: performance apply {} ({detail})",
                        self.device_name(&device),
                        if ok { "ok" } else { "FAILED" }
                    ));
                }
                BgMsg::OnDevice { device, data } => {
                    crate::ondevice::handle_result(self, &device, data);
                }
                BgMsg::Update(upd) => self.handle_update_msg(upd),
                BgMsg::Log(s) => self.log_line(s),
            }
        }
    }

    fn drain_engine(&mut self) {
        let mut events = Vec::new();
        self.engine.poll_events(&mut events);
        for ev in events {
            match ev {
                EngineEvent::DeviceSeen { device, name, .. } => {
                    self.log_line(format!("engine: device seen — {name} ({})", device.0));
                }
                EngineEvent::DeviceChange { added, device } => {
                    self.log_line(format!(
                        "engine: device {} — {}",
                        if added { "added" } else { "removed" },
                        device.0
                    ));
                    self.refresh_devices();
                }
                EngineEvent::InputObserved { device, trigger } => {
                    let armed = self.identify_device.clone();
                    match (&device, armed) {
                        (Some(d), Some(target)) if *d == target => {
                            self.flash = Some((d.clone(), trigger.clone(), Instant::now()));
                            self.log_line(format!(
                                "identify: {} on {}",
                                mappings::trigger_long_label(&trigger),
                                self.device_name(d)
                            ));
                        }
                        _ => {
                            let where_ = device
                                .as_ref()
                                .map(|d| self.device_name(d))
                                .unwrap_or_else(|| "unattributed".into());
                            self.log_line(format!(
                                "input observed on {where_}: {}",
                                mappings::trigger_long_label(&trigger)
                            ));
                        }
                    }
                }
                EngineEvent::MacroRecorded { device: _, frames } => {
                    let id = macros_store::next_macro_id(&self.macros);
                    let name = format!("Recorded #{}", self.macros.len() + 1);
                    self.macros.push(MacroDef { id: id.clone(), name, frames: frames.clone() });
                    self.macros_ui.selected = Some(self.macros.len() - 1);
                    self.recording = None;
                    self.log_line(format!("macro recorded ({n} frames)", n = frames.len()));
                    self.persist_macros();
                    self.sync_macro_to_engine(&id);
                }
                EngineEvent::HookProblem { detail } => {
                    self.log_line(format!("HOOK PROBLEM: {detail}"));
                    self.hook_problems.push(detail);
                }
                EngineEvent::Fatal(msg) => {
                    self.log_line(format!("ENGINE FATAL: {msg}"));
                    self.fatal = Some(msg);
                }
            }
        }
    }

    /// Reason an in-app update install must wait before replacing binaries, if any.
    pub fn critical_activity_reason(&self) -> Option<&'static str> {
        critical_activity_from_flags(
            self.recording.is_some(),
            self.lighting_ui.values().any(|l| l.applying),
            self.perf_ui.values().any(|p| p.applying),
            self.ondevice_ui.values().any(|s| {
                s.profile_op_running || s.remap_running || s.region_running || s.game_mode_busy
            }),
        )
    }

    pub fn switch_update_channel(&mut self, channel: UpdateChannel) {
        self.updater.switch_channel(channel);
    }

    pub fn check_for_updates(&mut self) {
        if self.updater.in_flight {
            return;
        }
        let Some(installed) = SemVer::parse(env!("CARGO_PKG_VERSION")) else {
            self.updater.status = UpdateStatus::Failed(format!(
                "installed version '{}' is not valid SemVer",
                env!("CARGO_PKG_VERSION")
            ));
            return;
        };
        self.updater.in_flight = true;
        self.updater.status = UpdateStatus::Checking;
        bg_worker::spawn_check_updates(
            self.bg_tx.clone(),
            installed,
            self.updater.prefs.channel,
            self.updater.config.clone(),
            self.updater.channel_epoch,
        );
    }

    pub fn start_update_install(&mut self, candidate: ReleaseCandidate) {
        if self.updater.in_flight {
            return;
        }
        if let Some(why) = self.critical_activity_reason() {
            self.updater.status =
                UpdateStatus::InstallBlocked(candidate, format!("Cannot update while {why}."));
            return;
        }
        let Ok(cur_exe) = std::env::current_exe() else {
            self.updater.status =
                UpdateStatus::Failed("cannot locate current executable path".into());
            return;
        };
        let Some(install_dir) = cur_exe.parent() else {
            self.updater.status =
                UpdateStatus::Failed("cannot determine install directory".into());
            return;
        };
        if !updater::is_dir_writable(install_dir) {
            self.updater.status = UpdateStatus::InstallBlocked(
                candidate,
                format!(
                    "Install folder '{}' is read-only — download the ZIP manually from Releases or move the app to a writable folder.",
                    install_dir.display()
                ),
            );
            return;
        }
        let staging_dir = updater::staging_dir_for_install(install_dir, &candidate.version);
        self.updater.in_flight = true;
        self.updater.status = UpdateStatus::Downloading {
            candidate: candidate.clone(),
            downloaded: 0,
            total: Some(candidate.asset_size),
        };
        bg_worker::spawn_prepare_update(
            self.bg_tx.clone(),
            candidate,
            self.updater.config.clone(),
            staging_dir,
            self.updater.channel_epoch,
        );
    }

    fn handle_update_msg(&mut self, msg: UpdateBgMsg) {
        match msg {
            UpdateBgMsg::Checked { epoch, result } => {
                let is_avail = matches!(result, Ok(DiscoveryOutcome::UpdateAvailable(_)));
                let summary = match &result {
                    Ok(DiscoveryOutcome::UpdateAvailable(c)) => {
                        Some(format!("update available: v{} ({})", c.version, self.updater.prefs.channel.label()))
                    }
                    Err(e) => Some(format!("update check failed: {e}")),
                    _ => None,
                };
                self.updater.apply_check_result(epoch, result, updater::now_epoch_secs());
                if epoch == self.updater.channel_epoch {
                    if let Some(line) = summary {
                        if is_avail {
                            self.log_line(line);
                        } else if !self.updater.prefs.check_on_launch || matches!(self.page, Page::About) {
                            self.log_line(line);
                        }
                    }
                }
            }
            UpdateBgMsg::DownloadProgress { epoch, downloaded, total } => {
                if epoch != self.updater.channel_epoch {
                    return;
                }
                if let UpdateStatus::Downloading { candidate, .. } = &self.updater.status {
                    self.updater.status = UpdateStatus::Downloading {
                        candidate: candidate.clone(),
                        downloaded,
                        total,
                    };
                }
            }
            UpdateBgMsg::Prepared { epoch, candidate, result } => {
                if epoch != self.updater.channel_epoch {
                    if let Ok(payload) = result {
                        let _ = std::fs::remove_dir_all(&payload.staging_dir);
                    }
                    return;
                }
                self.updater.in_flight = false;
                match result {
                    Ok(payload) => {
                        if let Some(why) = self.critical_activity_reason() {
                            let _ = std::fs::remove_dir_all(&payload.staging_dir);
                            self.updater.status = UpdateStatus::InstallBlocked(
                                candidate,
                                format!("Update deferred before restart because {why}."),
                            );
                            return;
                        }
                        let install_dir = std::env::current_exe()
                            .ok()
                            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
                        let Some(install_dir) = install_dir else {
                            let _ = std::fs::remove_dir_all(&payload.staging_dir);
                            self.updater.status =
                                UpdateStatus::Failed("cannot resolve install folder".into());
                            return;
                        };
                        match updater::spawn_windows_swap_helper(
                            &install_dir,
                            &payload,
                            true,
                            std::process::id(),
                        ) {
                            Ok(_child) => {
                                self.log_line(format!(
                                    "staged v{} — restarting to apply update",
                                    candidate.version
                                ));
                                self.updater.status = UpdateStatus::ReadyToRestart(candidate);
                                self.pending_restart_for_update = true;
                            }
                            Err(e) => {
                                let _ = std::fs::remove_dir_all(&payload.staging_dir);
                                self.updater.status = UpdateStatus::Failed(e);
                            }
                        }
                    }
                    Err(e) => {
                        self.log_line(format!("update download/verify failed: {e}"));
                        self.updater.status = UpdateStatus::Failed(e);
                    }
                }
            }
        }
    }

    pub fn set_profile_toast(&mut self, device_name: String, slot_id: u8, profile_name: String) {
        self.profile_toast = Some(ProfileSwitchToast {
            device_name,
            slot_id,
            profile_name,
            at: Instant::now(),
        });
    }

    fn expire_flash(&mut self) {
        if let Some((_, _, at)) = self.flash.as_ref() {
            if at.elapsed() > FLASH_DURATION {
                self.flash = None;
            }
        }
        if let Some(toast) = self.profile_toast.as_ref() {
            if toast.at.elapsed() > PROFILE_TOAST_DURATION {
                self.profile_toast = None;
            }
        }
    }

    fn poll_active_hardware_profiles(&mut self) {
        if self.enumerating {
            return;
        }
        let eligible: Vec<(Device, u64)> = self
            .devices
            .iter()
            .filter_map(|d| {
                if !is_razer_device(d) || self.probing.contains(&d.id) {
                    return None;
                }
                let probe = self.probes.get(&d.id)?;
                if !probe.opened || !probe.caps.map(|c| c.remap_on_device).unwrap_or(false) {
                    return None;
                }
                if self.lighting_ui.get(&d.id).map(|l| l.applying).unwrap_or(false)
                    || self.perf_ui.get(&d.id).map(|p| p.applying).unwrap_or(false)
                {
                    return None;
                }
                let st = self.ondevice_ui.get(&d.id)?;
                if !st.profiles_queried || st.profiles.as_ref().and_then(|s| s.active).is_none() {
                    return None;
                }
                if st.active_poll_in_flight
                    || st.profiles_loading
                    || st.profile_op_running
                    || st.buttons_reading
                    || st.keys_reading
                    || st.remap_running
                    || st.region_running
                    || st.macros_loading
                    || st.game_mode_busy
                {
                    return None;
                }
                let due = st
                    .last_active_poll
                    .map(|t| t.elapsed() >= PROFILE_POLL_INTERVAL)
                    .unwrap_or(true);
                due.then(|| (d.clone(), st.profile_poll_epoch))
            })
            .collect();

        for (dev, epoch) in eligible {
            self.ondevice_ui_mut(&dev.id).active_poll_in_flight = true;
            bg_worker::spawn_poll_active_profile(self.bg_tx.clone(), dev, epoch);
        }
    }

    fn apply_initial_page_arg(&mut self, arg: &str) {
        use rsyn_core::registry::{PID_HUNTSMAN_V2, PID_NAGA_TRINITY, PID_NARI_ULTIMATE, PID_VIPER_MINI};
        match arg {
            "profiles" => {
                if let Some(d) = self.devices_for_pid(PID_NAGA_TRINITY).first() {
                    self.profiles_ui.selected_pid = Some(d.pid);
                }
                self.page = Page::Profiles;
            }
            "macros" => self.page = Page::Macros,
            "about" => self.page = Page::About,
            "naga" | "perf" | "lighting" | "ondevice" => {
                if let Some(id) = self.devices_for_pid(PID_NAGA_TRINITY).first().map(|d| d.id.clone()) {
                    let mut st = self.ondevice_ui(&id);
                    st.device_tab = match arg {
                        "perf" => crate::ondevice::DeviceTab::Performance,
                        "lighting" => crate::ondevice::DeviceTab::Lighting,
                        "ondevice" => {
                            st.obm_drawer_open = true;
                            crate::ondevice::DeviceTab::Customize
                        }
                        _ => crate::ondevice::DeviceTab::Customize,
                    };
                    self.set_ondevice_ui(&id, st);
                    self.last_active_device = Some(id.clone());
                    self.page = Page::Device(id);
                }
            }
            "huntsman" => {
                if let Some(id) = self.devices_for_pid(PID_HUNTSMAN_V2).first().map(|d| d.id.clone()) {
                    self.last_active_device = Some(id.clone());
                    self.page = Page::Device(id);
                }
            }
            "viper" => {
                if let Some(id) = self.devices_for_pid(PID_VIPER_MINI).first().map(|d| d.id.clone()) {
                    self.last_active_device = Some(id.clone());
                    self.page = Page::Device(id);
                }
            }
            "nari" => {
                if let Some(id) = self.devices_for_pid(PID_NARI_ULTIMATE).first().map(|d| d.id.clone()) {
                    self.last_active_device = Some(id.clone());
                    self.page = Page::Device(id);
                }
            }
            _ => {}
        }
    }
}

impl eframe::App for RustSynapseApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_background();
        self.drain_engine();
        self.expire_flash();
        self.poll_active_hardware_profiles();

        crate::ui::title_bar::show(self, ui);
        crate::ui::sidebar::show(self, ui);
        crate::ui::central::show(self, ui);
        let ctx = ui.ctx().clone();
        crate::ui::assign_dialog::show_modal(self, &ctx);

        if self.pending_restart_for_update {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if self.flash.is_some() || self.recording.is_some() || self.updater.in_flight {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else if self.profile_toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn on_exit(&mut self) {
        self.engine.send_control(Control::Shutdown);
        self.engine.shutdown();
    }
}

/// Pure critical-activity guard for update installation.
pub fn critical_activity_from_flags(
    recording: bool,
    lighting_applying: bool,
    perf_applying: bool,
    ondevice_busy: bool,
) -> Option<&'static str> {
    if recording {
        Some("macro recording is in progress")
    } else if lighting_applying {
        Some("a lighting write is in progress")
    } else if perf_applying {
        Some("DPI / polling configuration is being written")
    } else if ondevice_busy {
        Some("an on-board device write is in progress")
    } else {
        None
    }
}

/// Strip NUL bytes and non-printable / non-ASCII mojibake from device strings.
pub fn sanitize_ascii(s: &str) -> String {
    let before_nul = s.split('\0').next().unwrap_or("");
    before_nul
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect::<String>()
        .trim()
        .to_string()
}

/// Sanitize a UTF-8 profile name from hardware or local storage: strip before
/// the first NUL and drop control characters while keeping Unicode letters/digits.
pub fn sanitize_profile_name(s: &str) -> String {
    let before_nul = s.split('\0').next().unwrap_or("");
    before_nul
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// Display name for an on-device profile slot: real name when present, `"Default"`
/// for slot 1 (factory read-only slot), or `"Slot N"` otherwise.
pub fn display_profile_name(id: u8, raw: Option<&str>) -> String {
    let clean = raw.map(sanitize_profile_name).unwrap_or_default();
    if !clean.is_empty() {
        clean
    } else if id == 1 {
        "Default".to_string()
    } else {
        format!("Slot {id}")
    }
}

/// True for Razer devices: any HID interface reports VID 0x1532.
pub fn is_razer_device(d: &Device) -> bool {
    d.interfaces.iter().any(|i| i.vid == rsyn_core::RAZER_VID)
}

#[cfg(test)]
mod razer_filter_tests {
    use super::{display_profile_name, is_razer_device, sanitize_ascii};
    use rsyn_core::{Device, DeviceId, DeviceKind, HidInterface};

    fn dev(name: &str, vids: &[u16]) -> Device {
        Device {
            id: DeviceId(name.into()),
            name: name.into(),
            kind: DeviceKind::Keyboard,
            pid: 0x1234,
            interfaces: vids
                .iter()
                .map(|&vid| HidInterface {
                    path: String::new(),
                    vid,
                    pid: 0x1234,
                    mi: 0,
                    usage_page: 1,
                    usage: 6,
                    product: None,
                    write_access: false,
                })
                .collect(),
        }
    }

    #[test]
    fn only_razer_vid_passes() {
        assert!(is_razer_device(&dev("Razer Huntsman V2", &[0x1532, 0x1532])));
        assert!(!is_razer_device(&dev("COLORFUL", &[0x258A])));
        assert!(!is_razer_device(&dev("UGREEN 25854", &[0x2109, 0x0BDA])));
        assert!(!is_razer_device(&dev("no interfaces", &[])));
    }

    #[test]
    fn sanitizes_mojibake_and_defaults_empty_profile() {
        assert_eq!(sanitize_ascii("Fortnite\0垃圾"), "Fortnite");
        assert_eq!(sanitize_ascii("你好世界"), "");
        assert_eq!(display_profile_name(1, Some("")), "Default");
        assert_eq!(display_profile_name(4, Some("")), "Slot 4");
        assert_eq!(display_profile_name(2, Some("mc\0junk")), "mc");
        assert_eq!(display_profile_name(2, Some("DA_COMPUTER-Default")), "DA_COMPUTER-Default");
    }

    #[test]
    fn critical_activity_blocks_when_busy() {
        use super::critical_activity_from_flags;
        assert!(critical_activity_from_flags(false, false, false, false).is_none());
        assert!(critical_activity_from_flags(true, false, false, false).is_some());
        assert!(critical_activity_from_flags(false, true, false, false).is_some());
        assert!(critical_activity_from_flags(false, false, true, false).is_some());
        assert!(critical_activity_from_flags(false, false, false, true).is_some());
    }
}

pub fn now_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}
