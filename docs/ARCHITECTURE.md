# Rust Synapse — Architecture & Crate Contracts

This document is the **coordination contract** for parallel implementation.
Implementation agents own their crate's internals; these public types and
channel semantics are the interface the other crates build against. If you
must deviate, implement the contract as written AND flag the deviation in
your final report — never silently break it.

Version: **0.1.0** (bump on every user-visible fix; the GUI always shows
`env!("CARGO_PKG_VERSION")`).

## Workspace

```
crates/rsyn-core    device layer, Razer USB vendor protocol, config/profile store (no GUI, no hooks)
crates/rsyn-input   remap engine (hooks, raw-input attribution, macros, actions) — depends on rsyn-core
crates/rsyn-app     eframe/egui GUI, binary `rust-synapse` — owns all threads + channels
tools/              standalone probes, excluded from the workspace
```

## Data model — canonical types live in `rsyn-core`

```rust
pub const RAZER_VID: u16 = 0x1532;

/// Parent USB instance id, e.g. "USB\\VID_1532&PID_0067\\00000000001A".
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

pub struct HidInterface {
    pub path: String,          // Windows device interface path (raw input reports these)
    pub vid: u16, pub pid: u16, pub mi: u8,
    pub usage_page: u16, pub usage: u16,
    pub product: Option<String>,
    pub write_access: bool,    // GENERIC_WRITE granted (feature-report writes possible)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind { Mouse, Keyboard, Headset, Other }

pub struct Device {
    pub id: DeviceId,
    pub name: String,          // "Razer Naga Trinity"
    pub kind: DeviceKind,
    pub pid: u16,
    pub interfaces: Vec<HidInterface>,
}

pub fn enumerate_devices() -> Vec<Device>;   // HID scan; identify model via PID registry
```

### Keys, buttons, actions

```rust
/// Normalized key code. Registry (display names + OS scancode mapping)
/// lives in rsyn-core::keys so the GUI can render the same ids the engine sees.
///
/// Encoding: HID keyboard page (0x01) usages verbatim (0x00–0xFF);
/// consumer page (0x0C) usages as `0x1000 | usage`. See crates/rsyn-core/src/keys.rs.
pub type KeyCode = u16;

pub enum MouseButton { Left, Right, Middle, X1, X2, WheelUp, WheelDown, TiltLeft, TiltRight }

pub enum MediaKey { PlayPause, Stop, Next, Prev, VolUp, VolDown, Mute }

pub struct MappingRule { pub trigger: Trigger, pub action: Action }

pub enum Trigger  { Key { code: KeyCode }, Mouse { button: MouseButton } }

pub enum Action {
    Disabled,
    Key { code: KeyCode },
    Mouse { button: MouseButton },
    Media { key: MediaKey },
    Macro { id: String },
    Launch { program: String, args: Option<String> },
    DpiStage { index: u8 },
}
```

### Profiles & config store

```rust
pub struct Profile {
    pub name: String,
    pub mappings: Vec<MappingRule>,
    pub dpi_stages: Vec<u16>,        // e.g. [800, 1600, 3200, 6400, 16000]
    pub active_dpi_stage: u8,        // 1-based
    pub lighting: Option<LightingCfg>,
}

/// %APPDATA%\RustSynapse\profiles\<model-pid>\<name>.toml
pub struct ConfigStore { /* path */ }
impl ConfigStore {
    pub fn load_default() -> Result<Self, ConfigError>;
    pub fn profiles(&self, pid: u16) -> Vec<Profile>;
    pub fn save_profile(&self, pid: u16, p: &Profile) -> Result<(), ConfigError>;
    pub fn active_profile(&self, pid: u16) -> Option<String>;
    pub fn set_active_profile(&self, pid: u16, name: &str) -> Result<(), ConfigError>;
}
```

### Vendor protocol (capability-gated; details from docs/RAZER_PROTOCOL.md)

```rust
pub struct ProtocolCaps {
    pub dpi: bool, pub polling: bool,
    pub basic_led: bool, pub matrix: bool,
    pub battery: bool,
    pub remap_on_device: bool, pub macro_on_device: bool,
}

pub struct Rgb { pub r: u8, pub g: u8, pub b: u8 }
pub enum LedZone { Logo, Scroll, All /* + matrix zones as discovered */ }

pub trait DeviceProtocol: Send {
    fn caps(&self) -> &ProtocolCaps;
    fn firmware(&mut self) -> Result<String, ProtocolError>;
    fn set_dpi_stage(&mut self, idx: u8, dpi: u16) -> Result<(), ProtocolError>;
    fn get_dpi_stage(&mut self, idx: u8) -> Result<u16, ProtocolError>;
    fn set_polling_hz(&mut self, hz: u16) -> Result<(), ProtocolError>;
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError>;
    fn battery_pct(&mut self) -> Result<u8, ProtocolError>;
    // matrix/custom-frame + effects added per docs/RAZER_PROTOCOL.md
}

pub fn open_protocol(dev: &Device) -> Option<Box<dyn DeviceProtocol>>;
// None when no writable control interface → UI shows "OS-level only" for that device.
```

## Engine — `rsyn-input`

```rust
pub enum Control {
    SyncDevices(Vec<Device>),                    // app re-syncs after hotplug/scan
    SetMappings { device: DeviceId, rules: Vec<MappingRule> },
    ClearMappings { device: DeviceId },
    Suspend(bool),                               // remap pause-switch (e.g. while gaming UI)
    StartMacroRecord { device: DeviceId },
    CancelMacroRecord,
    Shutdown,
}

pub enum EngineEvent {
    DeviceSeen { device: DeviceId, name: String, kind: DeviceKind },
    DeviceChange { added: bool, device: DeviceId },
    InputObserved { device: Option<DeviceId>, trigger: Trigger },  // None = unattributed
    MacroRecorded { device: DeviceId, frames: Vec<MacroFrame> },
    HookProblem { detail: String },
    Fatal(String),
}

pub struct MacroFrame { pub action: MacroAction, pub delay_ms: u32 }
pub enum MacroAction { KeyDown(KeyCode), KeyUp(KeyCode), MouseDown(MouseButton), MouseUp(MouseButton) }

pub struct InputEngine { /* handle */ }
impl InputEngine {
    /// Spawns the engine threads; consumes `ctrl_rx`, emits `ev_tx`.
    /// `dpi_stage_cb` is invoked for DpiStage actions (app wires it to the
    /// device protocol; engine stays protocol-agnostic).
    pub fn start(
        ctrl_rx: std::sync::mpsc::Receiver<Control>,
        ev_tx: std::sync::mpsc::Sender<EngineEvent>,
        dpi_stage_cb: std::sync::Arc<dyn Fn(&DeviceId, u8) + Send + Sync>,
    ) -> Result<Self, EngineError>;
}
```

Engine implementation decisions (hook crate choice, thread topology,
attribution strategy, injection reentry guard) come from
`docs/REMAP_ENGINE_DESIGN.md`.

## GUI — `rsyn-app`

- Dark Synapse-style theme; sidebar: Dashboard / per-device pages / Macros / Profiles.
- Title bar + status line show `env!("CARGO_PKG_VERSION")` (bump per fix).
- "Press to identify" mode uses `InputObserved` to flash the pressed control —
  also our live proof of per-device attribution.
- App owns: device enumeration calls, ConfigStore, protocol handles,
  channel wiring, engine lifetime.

## Ownership rules (parallel wave)

- core agent owns `crates/rsyn-core/**` and `docs/RAZER_PROTOCOL.md` follow-ups
- input agent owns `crates/rsyn-input/**`
- gui agent owns `crates/rsyn-app/**`
- `docs/ARCHITECTURE.md` is lead-only; report needed changes instead of editing
- no agent edits another crate's sources; no git commits (lead handles repo ops)

## Honest limitations (document in UI where relevant)

- Windows denies user-mode writes to keyboard/mouse top-level collections →
  on-device remap only where a vendor interface grants access; OS-level remap
  (hooks) is the always-works base layer.
- LL hooks don't fire on the secure desktop (UAC prompts) and can't remap for
  elevated processes when we run unelevated (and vice versa).
- Games reading raw input directly may bypass LL-hook suppression.

## Contract amendments (v0.1.0 integration sync)

Materialized reality, all additive — supersedes the sketches above where they differ:

**rsyn-core**
- `pub use keys::KeyCode` re-exported at the crate root.
- `ConfigStore::active_profile` returns `Option<String>` (not `Result`).
- `Device` carries VID per interface only (no top-level `vid`).
- `ProtocolError` gained `NotSupported`/`Timeout`/`BadResponse`; `DeviceProtocol`
  gained additive default methods (serial, brightness 0–100 %, `set_effect`,
  matrix row, `get_polling_hz`); `open_protocol` picks the control channel
  dynamically (write_access + feature report size), no hard-coded MI numbers.
- Profile delete/rename are implemented in rsyn-app against the documented
  on-disk layout — a ConfigStore extension is flagged future cleanup.

**rsyn-input**
- `InputEngine::register_macro(id, frames)` — `Action::Macro` rules need their
  frames registered before `SetMappings`, else the trigger fires `HookProblem`.
- Global (device-agnostic) rules live under `DeviceId("")` or `DeviceId("*")`.
- Mouse injection markers are 32-bit (`dwExtraInfo` truncates on mouse LL
  hooks — verified live; keyboard preserves 64-bit).
- `EngineError::AlreadyRunning` — one engine per process; the GUI falls back
  to MockEngine when start fails (e.g. second instance).
- `RegisterRawInputDevices` is last-registration-wins per device class per
  process: the engine's sink owns raw input in the host process.
- Hook health: heartbeat QPC µs stamp sampled by the app
  (`debug_last_heartbeat_us`); stale > 3 s ⇒ degraded.

**rsyn-app**
- eframe/egui 0.37 API shape (`App::ui`, `Panel::*`, `viewport_rect`).
- The GUI holds `Box<dyn EngineBridge>`; `RealEngine` wraps rsyn-input with
  per-variant conversions in `real_engine.rs` (the single seam as designed).
- Macros persist to `%APPDATA%\RustSynapse\macros.toml` (recorded / edited /
  deleted → saved; loaded + registered with the engine at startup).
- DpiStage action: the app callback resolves stage → DPI value from the
  active profile's stages, applies via device protocol on a worker thread;
  devices without a protocol channel log "OS-level only".
