//! Razer vendor protocol trait + capability gate.
//!
//! Concrete implementations live in [`crate::razer`] and follow
//! `docs/RAZER_PROTOCOL.md` (Huntsman V2: §7; Naga Trinity: §7.6; Nari
//! Ultimate: §8). The on-device extension surface (button remap, profiles,
//! macros, per-region lighting) is Synapse-canonical: its byte tables were
//! extracted from the original Synapse 4 device library and live in
//! `docs/SYNAPSE_REA_FINDINGS.md` §2/§6.

use crate::config::LightingEffect;
use crate::device::Device;
use crate::keys::{self, KeyCode};
use serde::{Deserialize, Serialize};

/// What a given device supports over the vendor protocol.
#[derive(Clone, Copy, Debug)]
pub struct ProtocolCaps {
    pub dpi: bool,
    pub polling: bool,
    pub basic_led: bool,
    pub matrix: bool,
    pub battery: bool,
    /// On-device button/key remapping (Synapse class 0x02 family, REA
    /// findings §2.1) — `true` only where the byte tables were verified for
    /// the model (Naga Trinity).
    pub remap_on_device: bool,
    /// On-device macro engine (Synapse class 0x06 family, REA findings
    /// §2.3) — storage, allocation and 72-byte data writes on device.
    pub macro_on_device: bool,
}

impl ProtocolCaps {
    /// All capabilities off (generic/unreachable device).
    pub const NONE: Self = Self {
        dpi: false,
        polling: false,
        basic_led: false,
        matrix: false,
        battery: false,
        remap_on_device: false,
        macro_on_device: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedZone {
    Logo,
    Scroll,
    Left,
    Right,
    All,
}

// ---------------------------------------------------------------------------
// On-device button remap types (REA findings §9 — corrected §2.1 layouts)
// ---------------------------------------------------------------------------

/// Mapping layer of a button binding (`args[2]` buttonMode in the
/// `0x02/0x0C` command). Synapse's `zN` enum (module 35922): **wire
/// 0 = NormalMode, 1 = HypershiftMode** — corrected from the earlier 1/2
/// reading of REA §2.1 (§9.0: the device's own response parser decodes mode
/// with the same enum, and every `isHyperShift:true` mapping logs mode 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ButtonLayer {
    Normal,
    Hypershift,
}

impl ButtonLayer {
    /// Synapse wire code (REA §9.0): 0 = Normal, 1 = Hypershift.
    pub fn code(self) -> u8 {
        match self {
            ButtonLayer::Normal => 0x00,
            ButtonLayer::Hypershift => 0x01,
        }
    }
}

/// A physical button in the device's own button-id space (`args[1]` buttonId
/// of the corrected `0x02/0x0C` layout — Synapse's `Bx` enum, module 35922,
/// REA §9.2). Ids are shared across device families, not per-model.
///
/// Highlights of the `Bx` space: 1-8 mouse buttons (1 Left, 2 Right, 3
/// Scroll click, 4-8 = Button4..8), 9/10 ScrollUp/Down, 11/12 DPI up/down,
/// 13 UserSelect, 14 ProfileSwitch, 15 Sniper, 16-31 Macro1..16, 32-50
/// gamepad (A/B/X/Y, bumpers, triggers, sticks, start/back, d-pad, guide),
/// 52/53 tilts, 54-56 Clutch global/left/right, **57 HyperShift**, 58-63
/// misc (Home/Select/View/Share/Power/Sleep), **64-75 SPad_num1..12 — the
/// Trinity side buttons**, 76-95 reserved, **96/97 DPI_Cycle_Up/Down**,
/// 98-103 power/media keys, **104/105 ScrollLeft/Right**, 106-110
/// scroll-wheel free/haptic, 112+ misc (BleepButton, iOS controller L4/R4/
/// L5/R5, C/Z, PrintScreen=119, RapidFire=121).
///
/// Live-log proof of the Trinity side-button mapping: `inputID
/// "SPAD_NUM_8"` logs `buttonId: 71` (64 + 7 — REA §9.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceButton(pub u8);

impl DeviceButton {
    /// First Trinity side-button id (`SPad_num1`, REA §9.2).
    pub const TRINITY_SIDE_FIRST: u8 = 64;

    /// Trinity side button `1..=12` → wire id `64..=75` (`SPad_num1..12`,
    /// `Bx` 64-75). Log-verified: SPad_num8 → 71.
    pub fn trinity_side(index: u8) -> Option<Self> {
        (1..=12)
            .contains(&index)
            .then(|| DeviceButton(Self::TRINITY_SIDE_FIRST + index - 1))
    }

    /// Wire id (`args[1]`).
    pub fn id(self) -> u8 {
        self.0
    }
}

/// The action bound to a button — Synapse's complete on-device fnId catalog
/// (`rA` enum, REA §9.1: fnId goes in `args[3]`, fnData in `args[5..9]` of
/// the corrected `0x02/0x0C` layout, ≤ 5 bytes, zero-padded).
///
/// Every typed variant encodes exactly the fnData layout Synapse's own
/// converters emit (§9.1, cross-checked against live logs where marked);
/// [`DeviceAction::decode`] is the mirror image for `0x02/0x8C` read-backs.
/// [`DeviceAction::Raw`] stays as the escape hatch for the unresolved
/// catalog entry (fnId 8 `Lighting` — no Trinity converter, layout unknown)
/// and for anything not yet modeled. The actuation-threshold area of the
/// earlier §2.1 reading does **not** exist in the corrected wire layout
/// (§9.0); `Raw`'s `thresholds` field is retained for API compatibility but
/// is not transmitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceAction {
    /// fnId 0 `Off` — button disabled (Synapse's default binding; 4463 live
    /// log hits).
    Off,
    /// fnId 1 `ButtonCode` — emulate another mouse button; fnData
    /// `[Bx code]` (§9.2). Log-verified: `[1]`/`[2]`/`[3]` = Left/Right/
    /// Scroll click.
    ButtonCode {
        button: DeviceButton,
    },
    /// fnId 2 `KeyCode` — keyboard key; fnData `[modifierMask, HID usage]`:
    /// the standard HID modifier byte (LCtrl=1 … RGUI=128 — build it from
    /// [`crate::keys`] modifier codes with [`DeviceAction::modifier_mask`])
    /// plus the USB HID Keyboard/Keypad usage id (page 0x07), which a
    /// [`crate::keys::KeyCode`] already is verbatim (A=4, F5=0x3E, …); 0 =
    /// modifier-only chord. Log-verified: `[0,21]`=R, `[0,45]`=-, `[0,56]`='.
    KeyCode {
        modifiers: u8,
        key: KeyCode,
    },
    /// fnId 3 `MacroTypeI` — play once / N times; fnData
    /// `[macroId BE16, repeatCount]` (1 = once). Log-verified:
    /// `[12,17,1]` = macro 0x1211 once.
    MacroPlay {
        macro_id: u16,
        repeats: u8,
    },
    /// fnId 4 `MacroTypeII` — play while held; fnData `[macroId BE16]`.
    MacroHold {
        macro_id: u16,
    },
    /// fnId 5 `MacroTypeIII` — toggle playback; fnData `[macroId BE16]`.
    MacroToggle {
        macro_id: u16,
    },
    /// fnId 15 `MacroTypeIV` — sequence mode; fnData `[macroId BE16]`.
    MacroSequence {
        macro_id: u16,
    },
    /// fnId 6 `DPI` — sensitivity actions (log-verified family: profile
    /// defaults carry DPI_Up = `[1]`).
    Dpi(DpiAction),
    /// fnId 7 `Profile` — profile switching (`Specific` = `[3, profileId]`).
    Profile(ProfileAction),
    /// fnId 9 `PowerKeys` — HID Generic Desktop system controls
    /// (SystemPower=129, SystemSleep=130, SystemWake=131).
    Power(PowerAction),
    /// fnId 10 `MediaKeys` — consumer-page usage as BE16 fnData. `key` is a
    /// [`crate::keys`] consumer code (`0x1000 | usage` — e.g.
    /// `keys::CONSUMER_NEXT`), which maps cleanly onto the wire layout.
    /// Log-verified: `[0,181]`/`[0,182]` = Next/Prev track.
    Media {
        key: KeyCode,
    },
    /// fnId 11 `DoubleClick` — double click (fnData `[1]`).
    DoubleClick,
    /// fnId 12 `ModeButtonkey` — **Hypershift layer toggle** (fnData `[1]`).
    HypershiftToggle,
    /// fnId 13 `TurboModeKey` — keyboard key with auto-repeat; fnData
    /// `[modifierMask, HID usage, interval BE16]`; interval ms =
    /// 1000 / keys-per-second ([`DeviceAction::turbo_interval_ms`],
    /// Synapse default 7 keys/s).
    TurboKey {
        modifiers: u8,
        key: KeyCode,
        interval_ms: u16,
    },
    /// fnId 14 `TurboModeButton` — mouse button with auto-repeat; fnData
    /// `[Bx button, interval BE16]`. Log-verified: `[10, 0, 20]` =
    /// repeat ScrollDown at 20 ms (50 Hz).
    TurboButton {
        button: DeviceButton,
        interval_ms: u16,
    },
    /// fnId 16 `Controller` — gamepad button emulation; fnData
    /// `[controller fwId]` (Xbox/PlayStation tables — irrelevant for mice).
    Controller {
        fw_id: u8,
    },
    /// fnId 17 `RazerKey` — Razer special key; fnData `[ZI code]`. Selected
    /// codes (§9.1): FnKey=1, RazerKey=2, GameModeKey=3, MacroRecordKey=4,
    /// MouseDPIUpButton=32, MouseDPIDownButton=33, MouseSniperButton=81,
    /// MouseDPICycleUpButton=82, MouseDPICycleDownButton=83,
    /// MouseScrollWheelFreeNotchSwitch=84, **HyperShiftButton=89**,
    /// ProfileSwitchButton=80, MicMute=216, PrintScreen=70.
    RazerKey {
        code: u8,
    },
    /// fnId 18 `ScrollWheelMode` — scroll-wheel emulation (§9.1 codes:
    /// Up=2, Down=3, CycleUp=4, CycleDown=5).
    ScrollWheel(ScrollWheelAction),
    /// fnId 21 `Win8ShortcutsKey` — Windows shortcuts (§9.1 codes:
    /// Screenshot=99, XboxGameBar=100, CycleApps=101).
    Win8Shortcut(Win8Shortcut),
    /// fnId 22 `Perfect180` — 180° turn helper; fnData
    /// `[direction, reportCount BE16, enabled]` (direction 0 = right,
    /// 1 = left).
    Perfect180 {
        left: bool,
        report_count: u16,
        enabled: bool,
    },
    /// Raw function binding — the escape hatch. fnId 8 `Lighting` is
    /// UNRESOLVED (§9.1: enum exists, no Trinity converter — keep it here),
    /// as is any catalog entry without a captured layout. `thresholds` is
    /// kept for API compatibility but is **not** part of the corrected
    /// `0x02/0x0C` wire layout (§9.0) and is not transmitted.
    Raw {
        fn_id: u8,
        data: Vec<u8>,
        thresholds: [u8; 2],
    },
}

/// DPI/sensitivity action (fnId 6 fnData, REA §9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DpiAction {
    /// One DPI stage up (fnData `[1]`).
    Up,
    /// One DPI stage down (fnData `[2]`).
    Down,
    /// Clutch/"sniper": hold at a fixed DPI while pressed
    /// (fnData `[5, x_hi, x_lo, y_hi, y_lo]`).
    Clutch {
        x: u16,
        y: u16,
    },
    /// Cycle through stages upward (fnData `[6]`).
    CycleUp,
    /// Cycle through stages downward (fnData `[7]`).
    CycleDown,
}

/// Profile-switch action (fnId 7 fnData, REA §9.1 — note the codes differ
/// from [`DpiAction`]'s family).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileAction {
    /// Next profile (fnData `[1]`).
    Up,
    /// Previous profile (fnData `[2]`).
    Down,
    /// Switch to a specific profile (fnData `[3, profileId]`).
    Specific {
        profile_id: u8,
    },
    /// Cycle forward through profiles (fnData `[4]`).
    CycleUp,
    /// Cycle backward through profiles (fnData `[5]`).
    CycleDown,
}

/// Power action (fnId 9 fnData — HID Generic Desktop system-control usage,
/// REA §9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerAction {
    /// System power down (usage 129 = 0x81).
    SystemPower,
    /// System sleep (usage 130 = 0x82).
    SystemSleep,
    /// System wake (usage 131 = 0x83).
    SystemWake,
}

impl PowerAction {
    fn code(self) -> u8 {
        match self {
            PowerAction::SystemPower => 129,
            PowerAction::SystemSleep => 130,
            PowerAction::SystemWake => 131,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            129 => Some(PowerAction::SystemPower),
            130 => Some(PowerAction::SystemSleep),
            131 => Some(PowerAction::SystemWake),
            _ => None,
        }
    }
}

/// Scroll-wheel emulation mode (fnId 18 fnData, REA §9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScrollWheelAction {
    /// Emulate scroll up (fnData `[2]`).
    Up,
    /// Emulate scroll down (fnData `[3]`).
    Down,
    /// Cycle scroll modes upward (fnData `[4]`).
    CycleUp,
    /// Cycle scroll modes downward (fnData `[5]`).
    CycleDown,
}

impl ScrollWheelAction {
    fn code(self) -> u8 {
        match self {
            ScrollWheelAction::Up => 2,
            ScrollWheelAction::Down => 3,
            ScrollWheelAction::CycleUp => 4,
            ScrollWheelAction::CycleDown => 5,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            2 => Some(ScrollWheelAction::Up),
            3 => Some(ScrollWheelAction::Down),
            4 => Some(ScrollWheelAction::CycleUp),
            5 => Some(ScrollWheelAction::CycleDown),
            _ => None,
        }
    }
}

/// Windows shortcut action (fnId 21 fnData, REA §9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Win8Shortcut {
    /// Screenshot (code 99).
    Screenshot,
    /// Xbox Game Bar (code 100).
    XboxGameBar,
    /// Cycle open apps (code 101).
    CycleApps,
}

impl Win8Shortcut {
    fn code(self) -> u8 {
        match self {
            Win8Shortcut::Screenshot => 99,
            Win8Shortcut::XboxGameBar => 100,
            Win8Shortcut::CycleApps => 101,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            99 => Some(Win8Shortcut::Screenshot),
            100 => Some(Win8Shortcut::XboxGameBar),
            101 => Some(Win8Shortcut::CycleApps),
            _ => None,
        }
    }
}

impl DeviceAction {
    /// HID modifier byte for the fnId 2/13 fnData[0] slot (REA §9.1):
    /// LCtrl=1, LShift=2, LAlt=4, LGUI=8, RCtrl=16, RShift=32, RAlt=64,
    /// RGUI=128. Non-modifier [`KeyCode`]s are ignored.
    pub fn modifier_mask(mods: &[KeyCode]) -> u8 {
        let mut mask = 0u8;
        for code in mods {
            mask |= match *code {
                keys::KEY_LCTRL => 0x01,
                keys::KEY_LSHIFT => 0x02,
                keys::KEY_LALT => 0x04,
                keys::KEY_LGUI => 0x08,
                keys::KEY_RCTRL => 0x10,
                keys::KEY_RSHIFT => 0x20,
                keys::KEY_RALT => 0x40,
                keys::KEY_RGUI => 0x80,
                _ => 0,
            };
        }
        mask
    }

    /// Turbo auto-repeat interval (fnId 13/14): `1000 / keys_per_second`
    /// milliseconds (Synapse's default is 7 keys/s → 142 ms, REA §9.1).
    pub fn turbo_interval_ms(keys_per_second: u16) -> u16 {
        (1000 / u32::from(keys_per_second.max(1))) as u16
    }

    /// Encode to the wire pair (fnId, fnData) of the corrected
    /// `0x02/0x0C` layout (fnData ≤ 5 bytes by construction; [`Raw`]
    /// payloads are clamped to 5 by the builder).
    pub fn encode(&self) -> (u8, Vec<u8>) {
        match self {
            DeviceAction::Off => (0, Vec::new()),
            DeviceAction::ButtonCode { button } => (1, vec![button.id()]),
            DeviceAction::KeyCode { modifiers, key } => (2, vec![*modifiers, *key as u8]),
            DeviceAction::MacroPlay { macro_id, repeats } => {
                (3, vec![macro_id.to_be_bytes()[0], macro_id.to_be_bytes()[1], *repeats])
            }
            DeviceAction::MacroHold { macro_id } => (4, macro_id.to_be_bytes().to_vec()),
            DeviceAction::MacroToggle { macro_id } => (5, macro_id.to_be_bytes().to_vec()),
            DeviceAction::MacroSequence { macro_id } => (15, macro_id.to_be_bytes().to_vec()),
            DeviceAction::Dpi(action) => (
                6,
                match *action {
                    DpiAction::Up => vec![1],
                    DpiAction::Down => vec![2],
                    DpiAction::Clutch { x, y } => vec![
                        5,
                        (x >> 8) as u8,
                        x as u8,
                        (y >> 8) as u8,
                        y as u8,
                    ],
                    DpiAction::CycleUp => vec![6],
                    DpiAction::CycleDown => vec![7],
                },
            ),
            DeviceAction::Profile(action) => (
                7,
                match *action {
                    ProfileAction::Up => vec![1],
                    ProfileAction::Down => vec![2],
                    ProfileAction::Specific { profile_id } => vec![3, profile_id],
                    ProfileAction::CycleUp => vec![4],
                    ProfileAction::CycleDown => vec![5],
                },
            ),
            DeviceAction::Power(action) => (9, vec![action.code()]),
            DeviceAction::Media { key } => (10, keys::consumer_usage(*key).to_be_bytes().to_vec()),
            DeviceAction::DoubleClick => (11, vec![1]),
            DeviceAction::HypershiftToggle => (12, vec![1]),
            DeviceAction::TurboKey { modifiers, key, interval_ms } => (
                13,
                vec![*modifiers, *key as u8, (interval_ms >> 8) as u8, *interval_ms as u8],
            ),
            DeviceAction::TurboButton { button, interval_ms } => (
                14,
                vec![button.id(), (interval_ms >> 8) as u8, *interval_ms as u8],
            ),
            DeviceAction::Controller { fw_id } => (16, vec![*fw_id]),
            DeviceAction::RazerKey { code } => (17, vec![*code]),
            DeviceAction::ScrollWheel(action) => (18, vec![action.code()]),
            DeviceAction::Win8Shortcut(action) => (21, vec![action.code()]),
            DeviceAction::Perfect180 { left, report_count, enabled } => (
                22,
                vec![
                    u8::from(*left),
                    (report_count >> 8) as u8,
                    *report_count as u8,
                    u8::from(*enabled),
                ],
            ),
            DeviceAction::Raw { fn_id, data, .. } => (*fn_id, data.clone()),
        }
    }

    /// Decode a `0x02/0x8C` read-back (`Pn` layout: fnId + fnData) into a
    /// typed action. Known fnIds with truncated payloads and the unresolved
    /// catalog entries (fnId 8 `Lighting`) fall back to [`Raw`], preserving
    /// the bytes.
    pub fn decode(fn_id: u8, data: &[u8]) -> DeviceAction {
        let raw = || DeviceAction::Raw {
            fn_id,
            data: data.to_vec(),
            thresholds: [0, 0],
        };
        let byte = |i: usize| data.get(i).copied();
        let be16 = |i: usize| -> Option<u16> {
            match (byte(i), byte(i + 1)) {
                (Some(h), Some(l)) => Some((u16::from(h) << 8) | u16::from(l)),
                _ => None,
            }
        };
        match fn_id {
            0 => DeviceAction::Off,
            1 => byte(0)
                .map(|b| DeviceAction::ButtonCode { button: DeviceButton(b) })
                .unwrap_or_else(raw),
            2 => match (byte(0), byte(1)) {
                (Some(m), Some(k)) => DeviceAction::KeyCode { modifiers: m, key: KeyCode::from(k) },
                _ => raw(),
            },
            3 => match (be16(0), byte(2)) {
                (Some(id), Some(n)) => DeviceAction::MacroPlay { macro_id: id, repeats: n },
                _ => raw(),
            },
            4 => be16(0).map(|id| DeviceAction::MacroHold { macro_id: id }).unwrap_or_else(raw),
            5 => be16(0).map(|id| DeviceAction::MacroToggle { macro_id: id }).unwrap_or_else(raw),
            15 => be16(0).map(|id| DeviceAction::MacroSequence { macro_id: id }).unwrap_or_else(raw),
            6 => match byte(0) {
                Some(1) => DeviceAction::Dpi(DpiAction::Up),
                Some(2) => DeviceAction::Dpi(DpiAction::Down),
                Some(5) if data.len() >= 5 => DeviceAction::Dpi(DpiAction::Clutch {
                    x: be16(1).unwrap_or(0),
                    y: be16(3).unwrap_or(0),
                }),
                Some(6) => DeviceAction::Dpi(DpiAction::CycleUp),
                Some(7) => DeviceAction::Dpi(DpiAction::CycleDown),
                _ => raw(),
            },
            7 => match (byte(0), byte(1)) {
                (Some(1), _) => DeviceAction::Profile(ProfileAction::Up),
                (Some(2), _) => DeviceAction::Profile(ProfileAction::Down),
                (Some(3), Some(id)) => DeviceAction::Profile(ProfileAction::Specific { profile_id: id }),
                (Some(4), _) => DeviceAction::Profile(ProfileAction::CycleUp),
                (Some(5), _) => DeviceAction::Profile(ProfileAction::CycleDown),
                _ => raw(),
            },
            9 => byte(0)
                .and_then(PowerAction::from_code)
                .map(DeviceAction::Power)
                .unwrap_or_else(raw),
            10 => be16(0)
                .map(|usage| DeviceAction::Media { key: keys::consumer(usage) })
                .unwrap_or_else(raw),
            11 => DeviceAction::DoubleClick,
            12 => DeviceAction::HypershiftToggle,
            13 => match (byte(0), byte(1), be16(2)) {
                (Some(m), Some(k), Some(ms)) => DeviceAction::TurboKey {
                    modifiers: m,
                    key: KeyCode::from(k),
                    interval_ms: ms,
                },
                _ => raw(),
            },
            14 => match (byte(0), be16(1)) {
                (Some(b), Some(ms)) => DeviceAction::TurboButton {
                    button: DeviceButton(b),
                    interval_ms: ms,
                },
                _ => raw(),
            },
            16 => byte(0).map(|fw_id| DeviceAction::Controller { fw_id }).unwrap_or_else(raw),
            17 => byte(0).map(|code| DeviceAction::RazerKey { code }).unwrap_or_else(raw),
            18 => byte(0)
                .and_then(ScrollWheelAction::from_code)
                .map(DeviceAction::ScrollWheel)
                .unwrap_or_else(raw),
            21 => byte(0)
                .and_then(Win8Shortcut::from_code)
                .map(DeviceAction::Win8Shortcut)
                .unwrap_or_else(raw),
            22 => match (be16(1), byte(3)) {
                (Some(count), Some(enabled)) if data.len() >= 4 => DeviceAction::Perfect180 {
                    left: byte(0) == Some(1),
                    report_count: count,
                    enabled: enabled != 0,
                },
                _ => raw(),
            },
            // fnId 8 (Lighting) and any unmapped fnId keep their bytes.
            _ => raw(),
        }
    }
}

// ---------------------------------------------------------------------------
// On-device macro types (REA findings §2.3)
// ---------------------------------------------------------------------------

/// Macro storage info (`0x06/0x8E` response): max macro id and the three
/// memory counters, each BE32 assembled from two BE16 halves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroStorageInfo {
    pub max_id: u16,
    pub max_memory: u32,
    pub available_memory: u32,
    pub recyclable_memory: u32,
}

/// One chunk of stored macro data (`0x06/0x04` response `[macroId, offset,
/// size, bytes…]`; widths inferred as BE16 each — live-verify). Multi-chunk
/// reads walk `offset` forward.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroDataChunk {
    pub macro_id: u16,
    pub offset: u16,
    pub size: u16,
    pub data: Vec<u8>,
}

/// Action code for the macro memory-management command (`0x06/0x0A`, args
/// `[macroId BE16, 0, action]`). The semantic catalog (defrag / commit /
/// free…) has not been captured — kept as a raw code pending RE.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroMgmtAction(pub u8);

// ---------------------------------------------------------------------------
// Per-profile/region lighting types (REA findings §6.4)
// ---------------------------------------------------------------------------

/// Effect for the generic per-profile/region Chroma model (`0x0F/0x02`,
/// args `[profileId, regionId, effectId, param1, param2, numOfColor, rgb…]`).
/// Arg positions mirror the extended-matrix layout with profileId/regionId
/// in place of varstore/led; the Trinity answers on region 0 (Synapse's own
/// startup frame applies `[1, 0, spectrum]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegionEffect {
    None,
    Static { r: u8, g: u8, b: u8 },
    BreathRandom,
    BreathSingle { r: u8, g: u8, b: u8 },
    BreathDual { r1: u8, g1: u8, b1: u8, r2: u8, g2: u8, b2: u8 },
    Spectrum,
    /// dir 0x01/0x02, speed constant 0x28 (lower = faster).
    Wave { dir: u8 },
    /// speed 1..=4.
    Reactive { speed: u8, r: u8, g: u8, b: u8 },
}

impl RegionEffect {
    /// (effect_id, data_size) — same table as the extended-matrix effects
    /// (docs §7.4 / REA §6.4).
    pub(crate) fn header(self) -> (u8, u8) {
        match self {
            RegionEffect::None => (0x00, 0x06),
            RegionEffect::Static { .. } => (0x01, 0x09),
            RegionEffect::BreathRandom => (0x02, 0x06),
            RegionEffect::BreathSingle { .. } => (0x02, 0x09),
            RegionEffect::BreathDual { .. } => (0x02, 0x0C),
            RegionEffect::Spectrum => (0x03, 0x06),
            RegionEffect::Wave { .. } => (0x04, 0x06),
            RegionEffect::Reactive { .. } => (0x05, 0x09),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("no writable control interface")]
    NoChannel,
    #[error("device reports error status")]
    DeviceStatus,
    #[error("device response failed validation")]
    BadResponse,
    #[error("device did not respond")]
    Timeout,
    #[error("operation not supported by this device")]
    NotSupported,
    #[error("usb/hid io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

/// Vendor control surface of one opened device.
///
/// The seven contract methods come from `docs/ARCHITECTURE.md`; the remaining
/// methods are core-wave additions per `docs/RAZER_PROTOCOL.md` and the
/// Synapse RE tables (`docs/SYNAPSE_REA_FINDINGS.md`), and default to
/// [`ProtocolError::NotSupported`], so consumers can downcast-free call what
/// the device's caps advertise (`remap_on_device`, `macro_on_device`, …).
///
/// Brightness is expressed as a percentage 0-100 at this boundary; protocol
/// implementations scale to the device's raw range (0-255 for the Razer
/// 90-byte family and the Nari).
///
/// The on-device extension groups (each documented with its Synapse command
/// family):
/// - button remap — [`DeviceProtocol::set_button_action`] et al. (class
///   0x02, REA §2.1)
/// - device profiles — `create_profile` / `activate_profile` /
///   `profile_ids` … (class 0x05, REA §2.2)
/// - device macros — `macro_storage` / `write_macro_chunk` … (class 0x06,
///   REA §2.3)
/// - per-region lighting — `set_region_effect` / `set_region_frame`
///   (class 0x0F, REA §6.4)
pub trait DeviceProtocol: Send {
    fn caps(&self) -> &ProtocolCaps;
    fn firmware(&mut self) -> Result<String, ProtocolError>;
    fn set_dpi_stage(&mut self, idx: u8, dpi: u16) -> Result<(), ProtocolError>;
    fn get_dpi_stage(&mut self, idx: u8) -> Result<u16, ProtocolError>;
    fn set_polling_hz(&mut self, hz: u16) -> Result<(), ProtocolError>;
    /// Current polling rate in Hz, where the protocol can query it.
    fn get_polling_hz(&mut self) -> Result<u16, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    fn set_static_color(&mut self, zone: LedZone, c: Rgb) -> Result<(), ProtocolError>;
    fn battery_pct(&mut self) -> Result<u8, ProtocolError>;

    /// Device serial string where the vendor protocol exposes one (§7.1/§8.3).
    fn serial(&mut self) -> Result<String, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Backlight brightness, 0-100 %.
    fn get_brightness(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    fn set_brightness(&mut self, pct: u8) -> Result<(), ProtocolError> {
        let _ = pct;
        Err(ProtocolError::NotSupported)
    }

    /// Effect engine. `LightingEffect::Static` uses `c`; `Breath` uses a
    /// random envelope with the device's default behavior for `c`.
    fn set_effect(&mut self, effect: LightingEffect, c: Rgb) -> Result<(), ProtocolError> {
        let _ = (effect, c);
        Err(ProtocolError::NotSupported)
    }

    /// Custom-frame mode + per-row push for matrix devices (Huntsman V2:
    /// 6x22, docs §7.4). `cols` holds row `row`'s columns left to right.
    fn set_custom_frame_mode(&mut self, on: bool) -> Result<(), ProtocolError> {
        let _ = on;
        Err(ProtocolError::NotSupported)
    }
    fn set_matrix_row(&mut self, row: u8, cols: &[Rgb]) -> Result<(), ProtocolError> {
        let _ = (row, cols);
        Err(ProtocolError::NotSupported)
    }

    // ---- On-device button remap (class 0x02, REA findings §2.1) ----------
    // Byte layouts live in `commands::obm`; only devices whose command
    // tables were verified against Synapse implement these (Naga Trinity).

    /// Bind a physical button to an action in the device's on-board memory
    /// (`0x02/0x0C`, corrected wire layout REA §9.0: args
    /// `[profileId, buttonId, buttonMode, fnId, fnDataSize, fnData[5]]`,
    /// data_size 0x0A, buttonMode 0 = Normal / 1 = Hypershift). `layer`
    /// picks the Normal or Hypershift mapping; both layers are separate
    /// bindings. The binding is written into the device's **active profile**
    /// (Synapse targets the then-active profile; rsyn-core reads it live via
    /// [`DeviceProtocol::active_profile`], a safe GET, before each SET).
    fn set_button_action(
        &mut self,
        _button: DeviceButton,
        _layer: ButtonLayer,
        _action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Read back one button's binding (`0x02/0x8C`, corrected request args
    /// `[profileId, buttonId, buttonMode]` — REA §9.0; response
    /// `[classId, buttonId, mode, fnId, dataSize, fnData[5]]`).
    ///
    /// The active profile is read first (safe GET) and used as the request's
    /// profileId, mirroring Synapse's own call pattern. **VERIFIED SAFE
    /// (2026-11-22, one authorized live attempt):** the corrected args
    /// answered `status=02` with a sensible binding (side button 7 →
    /// KeyCode "7", Synapse's default) — the earlier firmware crash happened
    /// only with the WRONG pre-correction args (no profileId, mode 1/2); see
    /// docs RAZER_PROTOCOL.md §12.11 for the full byte log. The hazard
    /// stands for **bad args** — a buttonId outside the device's `Bx` space
    /// or a garbage profileId may still fault the firmware: always pass real
    /// [`DeviceButton`] ids and the layer you intend, and keep this out of
    /// periodic/background polling.
    fn button_action(
        &mut self,
        _button: DeviceButton,
        _layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Profile-scoped button write (`0x02/0x0C`) without re-querying active_profile.
    fn set_button_action_for_profile(
        &mut self,
        _profile_id: u8,
        _button: DeviceButton,
        _layer: ButtonLayer,
        _action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Profile-scoped button read (`0x02/0x8C`).
    fn button_action_for_profile(
        &mut self,
        _profile_id: u8,
        _button: DeviceButton,
        _layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Paginated keyboard key assignments (`0x02/0x8F`) for `(profile_id, layer)`.
    /// Returns `(razer_fw_id, DeviceAction)` pairs.
    fn key_assignments(
        &mut self,
        _profile_id: u8,
        _layer: ButtonLayer,
    ) -> Result<Vec<(u8, DeviceAction)>, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Write a single keyboard key assignment (`0x02/0x0D`) for `(profile_id, fw_id, layer)`.
    fn set_key_action(
        &mut self,
        _profile_id: u8,
        _fw_id: u8,
        _layer: ButtonLayer,
        _action: &DeviceAction,
    ) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Read a single keyboard key assignment (`0x02/0x8D`).
    fn key_action(
        &mut self,
        _profile_id: u8,
        _fw_id: u8,
        _layer: ButtonLayer,
    ) -> Result<DeviceAction, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Gaming mode state on keyboards (`0x03/0x80` / `0x03/0x00`, GAME_LED).
    fn game_mode(&mut self) -> Result<bool, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    fn set_game_mode(&mut self, _on: bool) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// Button ids the device exposes (`0x02/0x8F` response: count + ids).
    fn button_assignment_list(&mut self) -> Result<Vec<DeviceButton>, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    /// On-board-memory vs host-controlled mapping mode toggle
    /// (`0x02/0x25`, get `0x02/0xA5`).
    fn set_button_mapping_mode(&mut self, _on_device: bool) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    fn button_mapping_mode(&mut self) -> Result<bool, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    // ---- On-device profiles (class 0x05, REA findings §2.2) --------------

    /// Stored profile ids (`0x05/0x81`: count + ids).
    fn profile_ids(&mut self) -> Result<Vec<u8>, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Create a profile slot (`0x05/0x02`, `args[0]` = profileId).
    fn create_profile(&mut self, _id: u8) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Delete a profile slot (`0x05/0x03`).
    fn delete_profile(&mut self, _id: u8) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Make a profile active (`0x05/0x04`).
    fn activate_profile(&mut self, _id: u8) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Currently active profile id (`0x05/0x84` → `args[0]`).
    fn active_profile(&mut self) -> Result<u8, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Profile name, single-chunk write from offset 0 (`0x05/0x08`, args
    /// `[profileId, keymapId, offset BE16, size BE16, bytes…]`). Synapse
    /// chunks long names (64/76-byte chunks per family) — the Trinity's
    /// chunk size is not captured yet, so keep names ≤ 64 bytes.
    fn set_profile_name(&mut self, _id: u8, _name: &str) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// First chunk of a profile name (`0x05/0x88`).
    fn profile_name(&mut self, _id: u8) -> Result<String, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Profile color (`0x05/0x0C`, args `[profileId, r, g, b]`).
    fn set_profile_color(&mut self, _id: u8, _c: Rgb) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Profile color read-back (`0x05/0x8C`).
    fn profile_color(&mut self, _id: u8) -> Result<Rgb, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Reset a profile to defaults (`0x05/0x0B`).
    fn reset_profile(&mut self, _id: u8) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    // ---- On-device macros (class 0x06, REA findings §2.3) ----------------

    /// Storage info (`0x06/0x8E`): max macro id + memory counters.
    fn macro_storage(&mut self) -> Result<MacroStorageInfo, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Create a macro slot (`0x06/0x02`, macroId BE16).
    fn create_macro(&mut self, _id: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Delete a macro (`0x06/0x03`).
    fn delete_macro(&mut self, _id: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// First chunk of stored macro data (`0x06/0x04` — note the plain id:
    /// the GET-direction bit is not universal, REA §2.3).
    fn macro_data(&mut self, _id: u16) -> Result<MacroDataChunk, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Reserve storage (`0x06/0x07`: macroId BE16, sizeA BE16, sizeB BE16).
    fn allocate_macro(&mut self, _id: u16, _size_a: u16, _size_b: u16) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Write one macro data packet (`0x06/0x09`): max 72 bytes of payload
    /// per frame; Synapse's write flow is allocate → write chunks with
    /// shortened inter-frame sleeps.
    fn write_macro_chunk(&mut self, _id: u16, _offset: u32, _data: &[u8]) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Macro memory-management action (`0x06/0x0A`, args
    /// `[macroId BE16, 0, action]` — action codes pending capture).
    fn macro_mgmt(&mut self, _id: u16, _action: MacroMgmtAction) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }

    // ---- Per-profile/region lighting (class 0x0F, REA findings §6.4) -----

    /// Lighting region ids the device exposes (`0x0F/0x80`). The Trinity
    /// answers on region 0 (Synapse's startup effect targets `[1, 0, …]`).
    fn region_ids(&mut self) -> Result<Vec<u8>, ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Generalized Chroma effect (`0x0F/0x02`, args `[profileId, regionId,
    /// effectId, …]`) — the native model behind the OpenRazer forms.
    fn set_region_effect(
        &mut self,
        _profile_id: u8,
        _region_id: u8,
        _effect: RegionEffect,
    ) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
    /// Custom frame row (`0x0F/0x03`, args `[profileId, regionId, row,
    /// startCol, endCol, rgb…]`, columns inclusive). The Trinity's 3-zone
    /// static packet is this command with profile 0 / region 0.
    fn set_region_frame(
        &mut self,
        _profile_id: u8,
        _region_id: u8,
        _row: u8,
        _start_col: u8,
        _end_col: u8,
        _rgb: &[u8],
    ) -> Result<(), ProtocolError> {
        Err(ProtocolError::NotSupported)
    }
}

/// Open the vendor protocol channel for a device.
///
/// Delegates to [`crate::razer::open_protocol`], which matches the PID via the
/// registry and picks the device's own verified control interface — never a
/// hard-coded MI number: candidates must grant write access (read-write or,
/// on mouse/keyboard collections, the GENERIC_WRITE-only fallback of
/// docs §10.2) and expose the feature-report size the protocol family
/// expects (91-byte classic channel, 64-byte Nari vendor channel).
///
/// Returns `None` when no channel is reachable from user mode — the UI then
/// shows "OS-level only" for that device (e.g. every writable collection
/// lacks the family's feature report, or another process holds the control
/// interface exclusively).
pub fn open_protocol(dev: &Device) -> Option<Box<dyn DeviceProtocol>> {
    crate::razer::open_protocol(dev)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wire layer codes are 0/1 (Synapse `zN` enum, REA §9.0 — corrected
    /// from the 1/2 reading of §2.1).
    #[test]
    fn button_layer_wire_codes() {
        assert_eq!(ButtonLayer::Normal.code(), 0x00);
        assert_eq!(ButtonLayer::Hypershift.code(), 0x01);
    }

    /// Trinity side buttons sit at `Bx` 64..=75 (log proof: SPAD_NUM_8 = 71,
    /// REA §9.2) — corrected from the earlier 65..=76 guess.
    #[test]
    fn trinity_side_button_ids() {
        assert_eq!(DeviceButton::TRINITY_SIDE_FIRST, 64);
        assert_eq!(DeviceButton::trinity_side(1).unwrap().id(), 64);
        assert_eq!(DeviceButton::trinity_side(8).unwrap().id(), 71, "SPAD_NUM_8");
        assert_eq!(DeviceButton::trinity_side(12).unwrap().id(), 75);
        assert_eq!(DeviceButton::trinity_side(0), None);
        assert_eq!(DeviceButton::trinity_side(13), None);
    }

    /// Typed actions encode exactly Synapse's fnData layouts (REA §9.1),
    /// including the log-verified payloads.
    #[test]
    fn device_action_encode_golden() {
        use crate::keys;

        // fnId 1: mouse button emulation.
        assert_eq!(
            DeviceAction::ButtonCode { button: DeviceButton(1) }.encode(),
            (1, vec![1])
        );
        // fnId 2: keycode `[0,21]` = R (live log).
        assert_eq!(
            DeviceAction::KeyCode {
                modifiers: 0,
                key: keys::KEY_R
            }
            .encode(),
            (2, vec![0, 0x15])
        );
        // fnId 2: modifier chord — mask from keys constants.
        let mask = DeviceAction::modifier_mask(&[keys::KEY_LCTRL, keys::KEY_LSHIFT, keys::KEY_RGUI]);
        assert_eq!(mask, 0x01 | 0x02 | 0x80);
        assert_eq!(
            DeviceAction::KeyCode { modifiers: mask, key: keys::KEY_C }.encode(),
            (2, vec![0x83, 0x06])
        );
        // fnId 3: macro once `[12,17,1]` (live log, macro 0x0C11 once).
        assert_eq!(
            DeviceAction::MacroPlay { macro_id: 0x0C11, repeats: 1 }.encode(),
            (3, vec![0x0C, 0x11, 1])
        );
        // fnIds 4/5/15: BE16 macro id.
        assert_eq!(DeviceAction::MacroHold { macro_id: 7 }.encode(), (4, vec![0, 7]));
        assert_eq!(DeviceAction::MacroToggle { macro_id: 7 }.encode(), (5, vec![0, 7]));
        assert_eq!(DeviceAction::MacroSequence { macro_id: 7 }.encode(), (15, vec![0, 7]));
        // fnId 6: DPI up/down/clutch/cycle.
        assert_eq!(DeviceAction::Dpi(DpiAction::Up).encode(), (6, vec![1]));
        assert_eq!(DeviceAction::Dpi(DpiAction::Down).encode(), (6, vec![2]));
        assert_eq!(
            DeviceAction::Dpi(DpiAction::Clutch { x: 3000, y: 3000 }).encode(),
            (6, vec![5, 0x0B, 0xB8, 0x0B, 0xB8])
        );
        assert_eq!(DeviceAction::Dpi(DpiAction::CycleUp).encode(), (6, vec![6]));
        assert_eq!(DeviceAction::Dpi(DpiAction::CycleDown).encode(), (6, vec![7]));
        // fnId 7: profile switch.
        assert_eq!(DeviceAction::Profile(ProfileAction::Up).encode(), (7, vec![1]));
        assert_eq!(
            DeviceAction::Profile(ProfileAction::Specific { profile_id: 4 }).encode(),
            (7, vec![3, 4])
        );
        assert_eq!(DeviceAction::Profile(ProfileAction::CycleDown).encode(), (7, vec![5]));
        // fnId 9: power usages.
        assert_eq!(DeviceAction::Power(PowerAction::SystemSleep).encode(), (9, vec![130]));
        // fnId 10: media BE16 — `[0,181]` = Next Track (live log).
        assert_eq!(
            DeviceAction::Media { key: keys::CONSUMER_NEXT }.encode(),
            (10, vec![0, 181])
        );
        // fnIds 11/12: single-flag payloads.
        assert_eq!(DeviceAction::DoubleClick.encode(), (11, vec![1]));
        assert_eq!(DeviceAction::HypershiftToggle.encode(), (12, vec![1]));
        // fnId 13: turbo key `[mask, usage, BE16 interval]`.
        assert_eq!(
            DeviceAction::TurboKey {
                modifiers: 0,
                key: keys::KEY_W,
                interval_ms: DeviceAction::turbo_interval_ms(7)
            }
            .encode(),
            (13, vec![0, 0x1A, 0, 142])
        );
        assert_eq!(DeviceAction::turbo_interval_ms(0), 1000, "kps clamped");
        // fnId 14: turbo button `[10, 0, 20]` (live log, ScrollDown @ 50 Hz).
        assert_eq!(
            DeviceAction::TurboButton { button: DeviceButton(10), interval_ms: 20 }.encode(),
            (14, vec![10, 0, 20])
        );
        // fnIds 16/17/18/21: single-byte codes.
        assert_eq!(DeviceAction::Controller { fw_id: 9 }.encode(), (16, vec![9]));
        assert_eq!(DeviceAction::RazerKey { code: 89 }.encode(), (17, vec![89]));
        assert_eq!(
            DeviceAction::ScrollWheel(ScrollWheelAction::Down).encode(),
            (18, vec![3])
        );
        assert_eq!(
            DeviceAction::Win8Shortcut(Win8Shortcut::Screenshot).encode(),
            (21, vec![99])
        );
        // fnId 22: perfect 180.
        assert_eq!(
            DeviceAction::Perfect180 { left: true, report_count: 500, enabled: true }.encode(),
            (22, vec![1, 0x01, 0xF4, 1])
        );
        // Raw passes through (thresholds are not transmitted — §9.0).
        assert_eq!(
            DeviceAction::Raw { fn_id: 8, data: vec![1, 2], thresholds: [9, 9] }.encode(),
            (8, vec![1, 2])
        );
    }

    /// `decode` mirrors `encode` for every typed variant and falls back to
    /// `Raw` for the unresolved fnId 8 (Lighting) and truncated payloads.
    #[test]
    fn device_action_decode_roundtrip() {
        use crate::keys;

        let cases: Vec<DeviceAction> = vec![
            DeviceAction::Off,
            DeviceAction::ButtonCode { button: DeviceButton(3) },
            DeviceAction::KeyCode { modifiers: 0x02, key: keys::KEY_A },
            DeviceAction::MacroPlay { macro_id: 0x1211, repeats: 3 },
            DeviceAction::MacroHold { macro_id: 300 },
            DeviceAction::MacroToggle { macro_id: 300 },
            DeviceAction::MacroSequence { macro_id: 300 },
            DeviceAction::Dpi(DpiAction::Up),
            DeviceAction::Dpi(DpiAction::Down),
            DeviceAction::Dpi(DpiAction::Clutch { x: 12345, y: 678 }),
            DeviceAction::Dpi(DpiAction::CycleUp),
            DeviceAction::Dpi(DpiAction::CycleDown),
            DeviceAction::Profile(ProfileAction::Up),
            DeviceAction::Profile(ProfileAction::Specific { profile_id: 2 }),
            DeviceAction::Power(PowerAction::SystemWake),
            DeviceAction::Media { key: keys::CONSUMER_PLAY_PAUSE },
            DeviceAction::DoubleClick,
            DeviceAction::HypershiftToggle,
            DeviceAction::TurboKey { modifiers: 0x40, key: keys::KEY_S, interval_ms: 100 },
            DeviceAction::TurboButton { button: DeviceButton(10), interval_ms: 20 },
            DeviceAction::Controller { fw_id: 2 },
            DeviceAction::RazerKey { code: 89 },
            DeviceAction::ScrollWheel(ScrollWheelAction::CycleUp),
            DeviceAction::Win8Shortcut(Win8Shortcut::XboxGameBar),
            DeviceAction::Perfect180 { left: false, report_count: 42, enabled: true },
        ];
        for action in cases {
            let (fn_id, data) = action.encode();
            assert!(data.len() <= 5, "fnData overflow for {action:?}");
            assert_eq!(DeviceAction::decode(fn_id, &data), action, "roundtrip {fn_id}");
        }

        // Unresolved fnId 8 (Lighting) and unknown fnIds stay Raw, bytes kept.
        assert_eq!(
            DeviceAction::decode(8, &[1, 2, 3]),
            DeviceAction::Raw { fn_id: 8, data: vec![1, 2, 3], thresholds: [0, 0] }
        );
        assert_eq!(
            DeviceAction::decode(99, &[7]),
            DeviceAction::Raw { fn_id: 99, data: vec![7], thresholds: [0, 0] }
        );
        // Truncated known payload → Raw with the observed bytes.
        assert_eq!(
            DeviceAction::decode(6, &[5, 1, 2]),
            DeviceAction::Raw { fn_id: 6, data: vec![5, 1, 2], thresholds: [0, 0] }
        );
        // Empty payload of a known fnId also degrades to Raw (except Off).
        assert_eq!(DeviceAction::decode(0, &[]), DeviceAction::Off);
        assert!(matches!(DeviceAction::decode(2, &[1]), DeviceAction::Raw { .. }));
    }
}
