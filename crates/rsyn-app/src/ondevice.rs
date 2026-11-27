//! On-device ("OBM") section state + pure helpers — device profiles,
//! button remap, region lighting, macro storage (REA findings §9).
//!
//! All device I/O lives in [`crate::bg_worker`]; this module holds the
//! per-device UI state, the draft→wire conversions and the background
//! result handler. Device-mutating calls are spawned ONLY from explicit
//! user clicks in `ui/ondevice_page.rs`.
//!
//! HAZARD RULES (docs/RAZER_PROTOCOL.md §12.11 — resolved v1.2, REA §9.0):
//! - `0x02/0x8C` read-back is safe again with the corrected
//!   `[profileId, buttonId, buttonMode]` args (verified live, one
//!   authorized attempt) — but the standing rule keeps it out of
//!   periodic/background polling: assignments are read ONLY on the
//!   explicit "Read from device" click.
//! - `button_assignment_list` / `button_mapping_mode` GETs answer
//!   benign-but-FAILURE in the power-on state — not called anywhere.
//! - The safe GETs (class 0x05 profiles, 0x0F regions, 0x06 macro storage)
//!   are queried once on section open + on Refresh buttons.

use std::collections::{BTreeMap, BTreeSet};

use rsyn_core::{
    ButtonLayer, DeviceAction, DeviceButton, DpiAction, MacroStorageInfo, PowerAction,
    ProfileAction, RegionEffect, ScrollWheelAction, Win8Shortcut, keys,
};

use crate::app::RustSynapseApp;
use crate::bg_worker::OnDeviceData;

/// Largest fnData payload: the corrected `0x02/0x0C` layout carries fnData
/// in `args[5..9]` — 5 bytes, zero-padded (REA §9.0; the earlier §2.1
/// 76-byte reading is superseded).
pub const MAX_FN_DATA: usize = 5;

/// Trinity side-button grid: `(1-based index, wire id)`. Ids 64..=75
/// (`SPad_num1..12`, `Bx` 64-75, log-verified — `DeviceButton::trinity_side`,
/// REA §9.1) are the only button ids documented for this model —
/// standard-button ids (LMB/RMB/MMB/wheel) are NOT cataloged yet; the UI
/// lets the user track a raw id instead (flagged to the lead).
pub fn trinity_side_buttons() -> [(u8, u8); 12] {
    let mut out = [(0u8, 0u8); 12];
    for (i, slot) in out.iter_mut().enumerate() {
        let idx = i as u8 + 1;
        // trinity_side covers 1..=12 — the loop is exactly that range.
        *slot = (idx, DeviceButton::trinity_side(idx).map(|b| b.id()).unwrap_or(0));
    }
    out
}

/// Standard mouse buttons in the shared `Bx` button-id space (REA §9.2 —
/// ids are documented per family, not per model): 1 Left, 2 Right,
/// 3 Scroll click, 4/5 Button4/5 (= X1/X2), 9/10 ScrollUp/Down.
pub fn standard_buttons() -> [(&'static str, u8); 7] {
    [
        ("Left", 1),
        ("Right", 2),
        ("Middle", 3),
        ("X1", 4),
        ("X2", 5),
        ("Wheel Up", 9),
        ("Wheel Down", 10),
    ]
}

/// Human name for a wire fnId (REA §9.1 catalog) — display only.
pub fn fn_id_name(fn_id: u8) -> &'static str {
    match fn_id {
        0 => "Off",
        1 => "button",
        2 => "key",
        3 | 4 | 5 | 15 => "macro",
        6 => "DPI",
        7 => "profile",
        8 => "lighting",
        9 => "power",
        10 => "media",
        11 => "double click",
        12 => "hypershift",
        13 | 14 => "turbo",
        16 => "controller",
        17 => "razer key",
        18 => "scroll wheel",
        21 => "win shortcut",
        22 => "perfect 180",
        _ => "fn",
    }
}

/// Display name for a lighting region id. Trinity live answer (docs
/// §12.11 / `commands::region::parse_region_ids`): ids 1 / 4 / 17 = scroll
/// wheel / logo / side panel; 0 is the aggregate region Synapse's startup
/// effect targets.
pub fn region_name(id: u8) -> &'static str {
    match id {
        0 => "All (aggregate)",
        1 => "Scroll wheel",
        4 => "Logo",
        17 => "Side panel",
        _ => "Region",
    }
}

/// Byte counter → display string (device memory sizes come back in bytes).
pub fn mem_label(bytes: u32) -> String {
    if bytes >= 1024 {
        format!("{} KiB ({} B)", bytes / 1024, bytes)
    } else {
        format!("{bytes} B")
    }
}

/// Wire layer code → display name (REA §9.0: 0 = Normal, 1 = Hypershift).
pub fn layer_name(code: u8) -> &'static str {
    match code {
        0x00 => "Normal",
        0x01 => "Hypershift",
        _ => "?",
    }
}

/// Wire layer code → [`ButtonLayer`].
pub fn layer_from_code(code: u8) -> ButtonLayer {
    match code {
        0x01 => ButtonLayer::Hypershift,
        _ => ButtonLayer::Normal,
    }
}

/// Short display name of a region effect (for logs + chips).
pub fn region_effect_name(e: &RegionEffect) -> String {
    match e {
        RegionEffect::None => "none".into(),
        RegionEffect::Static { r, g, b } => format!("static #{r:02X}{g:02X}{b:02X}"),
        RegionEffect::BreathRandom => "breathing (random)".into(),
        RegionEffect::BreathSingle { .. } => "breathing (single)".into(),
        RegionEffect::BreathDual { .. } => "breathing (dual)".into(),
        RegionEffect::Spectrum => "spectrum".into(),
        RegionEffect::Wave { dir } => format!("wave dir {dir}"),
        RegionEffect::Reactive { speed, .. } => format!("reactive speed {speed}"),
    }
}

// ---------------------------------------------------------------------------
// fnId / hex parsing (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Parse a fnId from user text: `0x1F`, `1F` (hex when any a-f digit is
/// present) or `31` (decimal).
pub fn parse_fn_id(text: &str) -> Result<u8, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("fnId is empty".into());
    }
    let (radix, digits) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, h)
    } else if t.chars().any(|c| c.is_ascii_alphabetic()) {
        // a-f present → the user typed hex without a prefix
        (16, t)
    } else {
        (10, t)
    };
    u8::from_str_radix(digits, radix).map_err(|_| format!("fnId '{t}' is not a number 0..=255"))
}

fn parse_hex_byte(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("'{s}' is not a hex byte"))
}

/// Parse a fnData byte list from user text: `AA BB`, `AABB`, `0x0A 0x0B`,
/// comma/semicolon separated, mixed. Empty → empty payload.
pub fn parse_hex_bytes(text: &str) -> Result<Vec<u8>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    let tokens: Vec<&str> = t
        .split([',', ';', ' ', '\t', '\n', '\r'])
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    if tokens.len() == 1 {
        let tok = tokens[0];
        let tok = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")).unwrap_or(tok);
        if tok.is_empty() {
            return Err("no hex digits".into());
        }
        if tok.len() % 2 != 0 {
            return Err(format!("'{tok}' has an odd digit count — use AA BB or AABB"));
        }
        for i in (0..tok.len()).step_by(2) {
            out.push(parse_hex_byte(&tok[i..i + 2])?);
        }
    } else {
        for tok in tokens {
            let tok = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")).unwrap_or(tok);
            out.push(parse_hex_byte(tok)?);
        }
    }
    if out.len() > MAX_FN_DATA {
        return Err(format!(
            "{} bytes exceed the {}-byte fnData capacity",
            out.len(),
            MAX_FN_DATA
        ));
    }
    Ok(out)
}

/// Parse a macro id from user text: `0x1211`, `1211` (hex when any a-f
/// digit is present) or decimal — same convention as [`parse_fn_id`] but
/// 16-bit (macro ids are BE16 on the wire, REA §9.1 fnIds 3/4/5/15).
pub fn parse_macro_id(text: &str) -> Result<u16, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("macro id is empty".into());
    }
    let (radix, digits) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, h)
    } else if t.chars().any(|c| c.is_ascii_alphabetic()) {
        // a-f present → the user typed hex without a prefix
        (16, t)
    } else {
        (10, t)
    };
    u16::from_str_radix(digits, radix).map_err(|_| format!("macro id '{t}' is not a number 0..=65535"))
}

// ---------------------------------------------------------------------------
// Typed action picker (draft → DeviceAction; wire bytes only via encode)
// ---------------------------------------------------------------------------

/// The 8 HID modifier keys in [`DeviceAction::modifier_mask`] bit order
/// (LCtrl = 0x01 … RGUI = 0x80) — indexes into modifier checkbox arrays.
pub const MODIFIER_KEYS: [keys::KeyCode; 8] = [
    keys::KEY_LCTRL,
    keys::KEY_LSHIFT,
    keys::KEY_LALT,
    keys::KEY_LGUI,
    keys::KEY_RCTRL,
    keys::KEY_RSHIFT,
    keys::KEY_RALT,
    keys::KEY_RGUI,
];

/// Short checkbox labels for [`MODIFIER_KEYS`].
pub const MODIFIER_LABELS: [&str; 8] =
    ["LCtrl", "LShift", "LAlt", "LWin", "RCtrl", "RShift", "RAlt", "RWin"];

/// Modifier-mask bit of one of [`MODIFIER_KEYS`] (invariant: bit = 1 << i,
/// identical to `DeviceAction::modifier_mask(&[code])`).
fn modifier_bit(code: keys::KeyCode) -> u8 {
    MODIFIER_KEYS
        .iter()
        .position(|k| *k == code)
        .map(|i| 1u8 << i)
        .unwrap_or(0)
}

/// Modifier checkboxes → HID mask, built by the core helper
/// ([`DeviceAction::modifier_mask`]).
pub fn modifier_mask_checked(checked: &[bool; 8]) -> u8 {
    let codes: Vec<keys::KeyCode> = MODIFIER_KEYS
        .iter()
        .zip(checked)
        .filter(|(_, on)| **on)
        .map(|(k, _)| *k)
        .collect();
    DeviceAction::modifier_mask(&codes)
}

/// HID modifier mask → checkbox array (prefill from read-backs).
pub fn mask_to_checked(mask: u8) -> [bool; 8] {
    let mut out = [false; 8];
    for (i, code) in MODIFIER_KEYS.iter().enumerate() {
        out[i] = mask & modifier_bit(*code) != 0;
    }
    out
}

/// Mouse buttons offered for fnId 1 `ButtonCode` emulation (`Bx` ids, REA §9.2).
pub const EMULATE_BUTTONS: [(&str, u8); 5] =
    [("Left", 1), ("Right", 2), ("Middle", 3), ("X1", 4), ("X2", 5)];

pub fn emulate_button_name(id: u8) -> Option<&'static str> {
    EMULATE_BUTTONS.iter().find(|(_, b)| *b == id).map(|(n, _)| *n)
}

fn button_label(id: u8) -> String {
    match emulate_button_name(id) {
        Some(n) => format!("Mouse: {n}"),
        None => format!("button {id}"),
    }
}

/// Consumer-page media keys for fnId 10 (keys-registry constants).
pub const MEDIA_KEYS: [keys::KeyCode; 7] = [
    keys::CONSUMER_PLAY_PAUSE,
    keys::CONSUMER_STOP,
    keys::CONSUMER_NEXT,
    keys::CONSUMER_PREV,
    keys::CONSUMER_VOL_UP,
    keys::CONSUMER_VOL_DOWN,
    keys::CONSUMER_MUTE,
];

/// Documented Razer special-key codes (fnId 17 `ZI` table, REA §9.1).
pub const RAZER_KEY_CODES: [(&str, u8); 14] = [
    ("Fn Key", 1),
    ("Razer Key", 2),
    ("Game Mode Key", 3),
    ("Macro Record Key", 4),
    ("Mouse DPI Up", 32),
    ("Mouse DPI Down", 33),
    ("Print Screen", 70),
    ("Profile Switch", 80),
    ("Mouse Sniper", 81),
    ("Mouse DPI Cycle Up", 82),
    ("Mouse DPI Cycle Down", 83),
    ("Wheel Free/Notch Switch", 84),
    ("HyperShift Button", 89),
    ("Mic Mute", 216),
];

pub fn razer_key_name(code: u8) -> Option<&'static str> {
    RAZER_KEY_CODES.iter().find(|(_, c)| *c == code).map(|(n, _)| *n)
}

/// On-device macro playback variant (fnIds 3/4/5/15). `Play` repeats the
/// macro `repeats` times (wire repeatCount, 1 = once) — the count lives on
/// the draft so the combo stays data-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroVariant {
    Play,
    Hold,
    Toggle,
    Sequence,
}

impl MacroVariant {
    pub const ALL: [MacroVariant; 4] = [
        MacroVariant::Play,
        MacroVariant::Hold,
        MacroVariant::Toggle,
        MacroVariant::Sequence,
    ];

    pub fn name(self) -> &'static str {
        match self {
            MacroVariant::Play => "Play (n times)",
            MacroVariant::Hold => "Hold (while pressed)",
            MacroVariant::Toggle => "Toggle",
            MacroVariant::Sequence => "Sequence",
        }
    }
}

/// Which fnId group the cell editor's picker targets (REA §9.1 catalog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Off,
    Key,
    Media,
    Button,
    Macro,
    Dpi,
    Profile,
    HypershiftToggle,
    Turbo,
    ScrollWheel,
    Win8Shortcut,
    Power,
    DoubleClick,
    RazerKey,
    Controller,
    Raw,
}

impl ActionKind {
    /// Picker order — Raw is the escape hatch at the bottom.
    pub const ALL: [ActionKind; 16] = [
        ActionKind::Off,
        ActionKind::Key,
        ActionKind::Media,
        ActionKind::Button,
        ActionKind::Macro,
        ActionKind::Dpi,
        ActionKind::Profile,
        ActionKind::HypershiftToggle,
        ActionKind::Turbo,
        ActionKind::ScrollWheel,
        ActionKind::Win8Shortcut,
        ActionKind::Power,
        ActionKind::DoubleClick,
        ActionKind::RazerKey,
        ActionKind::Controller,
        ActionKind::Raw,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ActionKind::Off => "Disable (Off)",
            ActionKind::Key => "Key",
            ActionKind::Media => "Media",
            ActionKind::Button => "Mouse button",
            ActionKind::Macro => "Macro",
            ActionKind::Dpi => "DPI",
            ActionKind::Profile => "Profile",
            ActionKind::HypershiftToggle => "Hypershift",
            ActionKind::Turbo => "Turbo",
            ActionKind::ScrollWheel => "Scroll wheel",
            ActionKind::Win8Shortcut => "Win8 shortcut",
            ActionKind::Power => "Power",
            ActionKind::DoubleClick => "Double click",
            ActionKind::RazerKey => "Razer special",
            ActionKind::Controller => "Controller",
            ActionKind::Raw => "Advanced: raw fnId + hex",
        }
    }
}

/// Turbo repeat target (fnId 13 key / fnId 14 button).
#[derive(Clone, Debug, PartialEq)]
pub enum TurboTarget {
    Key { modifiers: [bool; 8], key: keys::KeyCode },
    Button { button_id: u8 },
}

/// fnIds 13/14 — auto-repeat at `keys_per_second` keys/s (wire interval =
/// 1000/kps via [`DeviceAction::turbo_interval_ms`]; Synapse default 7).
#[derive(Clone, Debug, PartialEq)]
pub struct TurboDraft {
    pub target: TurboTarget,
    pub keys_per_second: u16,
}

/// A button action being edited in the on-device grid — one variant per
/// picker group, mirroring the typed [`DeviceAction`] catalog (REA §9.1).
/// Conversions never hand-build wire bytes: [`ActionDraft::to_device_action`]
/// constructs the variant and the fnId/fnData pair comes only from
/// `DeviceAction::encode` at the write site; prefill mirrors
/// `DeviceAction::decode` of the wire bytes.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionDraft {
    /// fnId 0 — button disabled.
    Off,
    /// fnId 2 — key + modifier checkboxes (mask via `modifier_mask`).
    Key { modifiers: [bool; 8], key: keys::KeyCode },
    /// fnId 10 — consumer-page media key.
    Media { key: keys::KeyCode },
    /// fnId 1 — emulate another mouse button (`Bx` id).
    Button { button_id: u8 },
    /// fnIds 3/4/5/15 — on-device macro playback. The id accepts `0x1211` /
    /// `C11` (hex when 0x-prefixed or any a-f digit) or decimal; 0 is not a
    /// valid slot.
    Macro { macro_id_text: String, variant: MacroVariant, repeats: u8 },
    /// fnId 6 — DPI / sensitivity.
    Dpi(DpiAction),
    /// fnId 7 — profile switching.
    Profile(ProfileAction),
    /// fnId 12 — Hypershift layer toggle.
    HypershiftToggle,
    /// fnIds 13/14 — auto-repeat (key or button).
    Turbo(TurboDraft),
    /// fnId 18 — scroll-wheel emulation.
    ScrollWheel(ScrollWheelAction),
    /// fnId 21 — Windows shortcut.
    Win8Shortcut(Win8Shortcut),
    /// fnId 9 — system power controls.
    Power(PowerAction),
    /// fnId 11 — double click.
    DoubleClick,
    /// fnId 17 — Razer special key (code-based catalog).
    RazerKey { code: u8 },
    /// fnId 16 — gamepad button emulation (controller fwId).
    Controller { fw_id: u8 },
    /// Escape hatch — raw fnId + hex fnData. fnId 8 (Lighting) is unresolved
    /// in the catalog and fnId 22 (Perfect180) has no picker group, so both
    /// surface here.
    Raw { fn_id_text: String, data_text: String },
}

impl ActionDraft {
    /// Picker group of the current draft.
    pub fn kind(&self) -> ActionKind {
        match self {
            ActionDraft::Off => ActionKind::Off,
            ActionDraft::Key { .. } => ActionKind::Key,
            ActionDraft::Media { .. } => ActionKind::Media,
            ActionDraft::Button { .. } => ActionKind::Button,
            ActionDraft::Macro { .. } => ActionKind::Macro,
            ActionDraft::Dpi(_) => ActionKind::Dpi,
            ActionDraft::Profile(_) => ActionKind::Profile,
            ActionDraft::HypershiftToggle => ActionKind::HypershiftToggle,
            ActionDraft::Turbo(_) => ActionKind::Turbo,
            ActionDraft::ScrollWheel(_) => ActionKind::ScrollWheel,
            ActionDraft::Win8Shortcut(_) => ActionKind::Win8Shortcut,
            ActionDraft::Power(_) => ActionKind::Power,
            ActionDraft::DoubleClick => ActionKind::DoubleClick,
            ActionDraft::RazerKey { .. } => ActionKind::RazerKey,
            ActionDraft::Controller { .. } => ActionKind::Controller,
            ActionDraft::Raw { .. } => ActionKind::Raw,
        }
    }

    /// A fresh draft of `kind` (picker default values).
    pub fn default_for(kind: ActionKind) -> Self {
        match kind {
            ActionKind::Off => ActionDraft::Off,
            ActionKind::Key => ActionDraft::Key { modifiers: [false; 8], key: keys::KEY_A },
            ActionKind::Media => ActionDraft::Media { key: keys::CONSUMER_PLAY_PAUSE },
            ActionKind::Button => ActionDraft::Button { button_id: 4 },
            ActionKind::Macro => ActionDraft::Macro {
                macro_id_text: String::new(),
                variant: MacroVariant::Play,
                repeats: 1,
            },
            ActionKind::Dpi => ActionDraft::Dpi(DpiAction::Up),
            ActionKind::Profile => ActionDraft::Profile(ProfileAction::Up),
            ActionKind::HypershiftToggle => ActionDraft::HypershiftToggle,
            ActionKind::Turbo => ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Key { modifiers: [false; 8], key: keys::KEY_W },
                keys_per_second: 7, // Synapse default (REA §9.1)
            }),
            ActionKind::ScrollWheel => ActionDraft::ScrollWheel(ScrollWheelAction::Down),
            ActionKind::Win8Shortcut => ActionDraft::Win8Shortcut(Win8Shortcut::Screenshot),
            ActionKind::Power => ActionDraft::Power(PowerAction::SystemSleep),
            ActionKind::DoubleClick => ActionDraft::DoubleClick,
            ActionKind::RazerKey => ActionDraft::RazerKey { code: 89 }, // HyperShiftButton
            ActionKind::Controller => ActionDraft::Controller { fw_id: 0 },
            ActionKind::Raw => ActionDraft::Raw { fn_id_text: "0x01".into(), data_text: String::new() },
        }
    }

    /// Wire action; validation errors surface inline in the editor and block
    /// Apply. The wire bytes themselves are produced only by
    /// `DeviceAction::encode` (zero-variant-matching encode pattern).
    pub fn to_device_action(&self) -> Result<DeviceAction, String> {
        match self {
            ActionDraft::Off => Ok(DeviceAction::Off),
            ActionDraft::Key { modifiers, key } => Ok(DeviceAction::KeyCode {
                modifiers: modifier_mask_checked(modifiers),
                key: *key,
            }),
            ActionDraft::Media { key } => {
                if !keys::is_consumer(*key) {
                    return Err("media keys must be consumer-page codes".into());
                }
                Ok(DeviceAction::Media { key: *key })
            }
            ActionDraft::Button { button_id } => {
                if *button_id == 0 {
                    return Err("button id 0 does not exist (Bx ids start at 1)".into());
                }
                Ok(DeviceAction::ButtonCode { button: DeviceButton(*button_id) })
            }
            ActionDraft::Macro { macro_id_text, variant, repeats } => {
                let macro_id = parse_macro_id(macro_id_text)?;
                if macro_id == 0 {
                    return Err("macro id 0 is not a valid on-device macro slot".into());
                }
                match variant {
                    MacroVariant::Play => {
                        if *repeats == 0 {
                            return Err("macro repeat count must be at least 1".into());
                        }
                        Ok(DeviceAction::MacroPlay { macro_id, repeats: *repeats })
                    }
                    MacroVariant::Hold => Ok(DeviceAction::MacroHold { macro_id }),
                    MacroVariant::Toggle => Ok(DeviceAction::MacroToggle { macro_id }),
                    MacroVariant::Sequence => Ok(DeviceAction::MacroSequence { macro_id }),
                }
            }
            ActionDraft::Dpi(action) => Ok(DeviceAction::Dpi(*action)),
            ActionDraft::Profile(action) => Ok(DeviceAction::Profile(*action)),
            ActionDraft::HypershiftToggle => Ok(DeviceAction::HypershiftToggle),
            ActionDraft::Turbo(t) => {
                if !(1..=1000).contains(&t.keys_per_second) {
                    return Err(format!(
                        "turbo keys/sec must be 1..=1000 (got {})",
                        t.keys_per_second
                    ));
                }
                let interval_ms = DeviceAction::turbo_interval_ms(t.keys_per_second);
                match &t.target {
                    TurboTarget::Key { modifiers, key } => Ok(DeviceAction::TurboKey {
                        modifiers: modifier_mask_checked(modifiers),
                        key: *key,
                        interval_ms,
                    }),
                    TurboTarget::Button { button_id } => {
                        if *button_id == 0 {
                            return Err("button id 0 does not exist (Bx ids start at 1)".into());
                        }
                        Ok(DeviceAction::TurboButton {
                            button: DeviceButton(*button_id),
                            interval_ms,
                        })
                    }
                }
            }
            ActionDraft::ScrollWheel(action) => Ok(DeviceAction::ScrollWheel(*action)),
            ActionDraft::Win8Shortcut(action) => Ok(DeviceAction::Win8Shortcut(*action)),
            ActionDraft::Power(action) => Ok(DeviceAction::Power(*action)),
            ActionDraft::DoubleClick => Ok(DeviceAction::DoubleClick),
            ActionDraft::RazerKey { code } => Ok(DeviceAction::RazerKey { code: *code }),
            ActionDraft::Controller { fw_id } => Ok(DeviceAction::Controller { fw_id: *fw_id }),
            ActionDraft::Raw { fn_id_text, data_text } => {
                let fn_id = parse_fn_id(fn_id_text)?;
                if fn_id == 0 {
                    return Err("fnId 0 means Off — choose Disable instead".into());
                }
                let data = parse_hex_bytes(data_text)?;
                Ok(DeviceAction::Raw { fn_id, data, thresholds: [0, 0] })
            }
        }
    }

    /// Display label (never fails — shows "(invalid)" markers until fixed).
    pub fn label(&self) -> String {
        match self {
            ActionDraft::Off => "Off".into(),
            ActionDraft::Key { modifiers, key } => {
                chord_label(modifier_mask_checked(modifiers), *key)
            }
            ActionDraft::Media { key } if keys::is_consumer(*key) => keys::key_display_name(*key),
            ActionDraft::Media { .. } => "media (invalid)".into(),
            ActionDraft::Button { button_id } => button_label(*button_id),
            ActionDraft::Macro { macro_id_text, variant, repeats } => {
                match parse_macro_id(macro_id_text) {
                    Ok(id) if id != 0 => macro_label(id, *variant, *repeats),
                    _ => "macro (invalid id)".into(),
                }
            }
            ActionDraft::Dpi(action) => dpi_label(*action),
            ActionDraft::Profile(action) => profile_label(*action),
            ActionDraft::HypershiftToggle => "Hypershift".into(),
            ActionDraft::Turbo(t) => turbo_label(t),
            ActionDraft::ScrollWheel(action) => format!("Scroll {}", scroll_name(*action)),
            ActionDraft::Win8Shortcut(action) => format!("Win: {}", win8_name(*action)),
            ActionDraft::Power(action) => format!("Power: {}", power_name(*action)),
            ActionDraft::DoubleClick => "Double click".into(),
            ActionDraft::RazerKey { code } => match razer_key_name(*code) {
                Some(n) => format!("Razer: {n}"),
                None => format!("Razer key 0x{code:02X}"),
            },
            ActionDraft::Controller { fw_id } => format!("Controller fw {fw_id}"),
            ActionDraft::Raw { fn_id_text, data_text } => {
                match (parse_fn_id(fn_id_text), parse_hex_bytes(data_text)) {
                    (Ok(f), Ok(d)) => wire_label(f, &d),
                    _ => "raw (invalid)".into(),
                }
            }
        }
    }

    /// Prefill from the last successful write (or Off when unset). The
    /// stored action is re-encoded to its wire pair and decoded back through
    /// the typed catalog — no matching on the stored variant itself, so even
    /// old Raw writes of typed fnIds prefill as their typed draft.
    pub fn from_written(action: Option<&DeviceAction>) -> Self {
        let Some(action) = action else { return ActionDraft::Off };
        let (fn_id, data) = action.encode();
        ActionDraft::from_wire(fn_id, &data)
    }

    /// Prefill from a wire (fnId, fnData) pair — [`DeviceAction::decode`]
    /// mirrors the catalog; fnIds without a picker group (8 Lighting,
    /// 22 Perfect180, unknown) and truncated payloads fall back to the Raw
    /// editor with the exact bytes preserved.
    pub fn from_wire(fn_id: u8, data: &[u8]) -> Self {
        match DeviceAction::decode(fn_id, data) {
            DeviceAction::Off => ActionDraft::Off,
            DeviceAction::KeyCode { modifiers, key } => {
                ActionDraft::Key { modifiers: mask_to_checked(modifiers), key }
            }
            DeviceAction::Media { key } => ActionDraft::Media { key },
            DeviceAction::ButtonCode { button } => ActionDraft::Button { button_id: button.id() },
            DeviceAction::MacroPlay { macro_id, repeats } => ActionDraft::Macro {
                macro_id_text: format!("0x{macro_id:04X}"),
                variant: MacroVariant::Play,
                repeats,
            },
            DeviceAction::MacroHold { macro_id } => ActionDraft::Macro {
                macro_id_text: format!("0x{macro_id:04X}"),
                variant: MacroVariant::Hold,
                repeats: 1,
            },
            DeviceAction::MacroToggle { macro_id } => ActionDraft::Macro {
                macro_id_text: format!("0x{macro_id:04X}"),
                variant: MacroVariant::Toggle,
                repeats: 1,
            },
            DeviceAction::MacroSequence { macro_id } => ActionDraft::Macro {
                macro_id_text: format!("0x{macro_id:04X}"),
                variant: MacroVariant::Sequence,
                repeats: 1,
            },
            DeviceAction::Dpi(action) => ActionDraft::Dpi(action),
            DeviceAction::Profile(action) => ActionDraft::Profile(action),
            DeviceAction::HypershiftToggle => ActionDraft::HypershiftToggle,
            DeviceAction::TurboKey { modifiers, key, interval_ms } => ActionDraft::Turbo(TurboDraft {
                // keys/sec is lossy on the wire (many kps map to one ms
                // interval) — recover the fastest rate that re-encodes to the
                // same interval.
                target: TurboTarget::Key { modifiers: mask_to_checked(modifiers), key },
                keys_per_second: recover_keys_per_second(interval_ms),
            }),
            DeviceAction::TurboButton { button, interval_ms } => ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Button { button_id: button.id() },
                keys_per_second: recover_keys_per_second(interval_ms),
            }),
            DeviceAction::ScrollWheel(action) => ActionDraft::ScrollWheel(action),
            DeviceAction::Win8Shortcut(action) => ActionDraft::Win8Shortcut(action),
            DeviceAction::Power(action) => ActionDraft::Power(action),
            DeviceAction::DoubleClick => ActionDraft::DoubleClick,
            DeviceAction::RazerKey { code } => ActionDraft::RazerKey { code },
            DeviceAction::Controller { fw_id } => ActionDraft::Controller { fw_id },
            _ => ActionDraft::Raw {
                fn_id_text: format!("0x{fn_id:02X}"),
                data_text: data.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
            },
        }
    }
}

/// Fastest keys/sec whose `1000/kps` interval equals `interval_ms` (the wire
/// only carries the ms interval — 1000/50 and 1000/49 are both 20 ms).
fn recover_keys_per_second(interval_ms: u16) -> u16 {
    (1..=1000u16)
        .rev()
        .find(|k| DeviceAction::turbo_interval_ms(*k) == interval_ms)
        .unwrap_or(1)
}

/// Switch the picker to `kind`: fresh defaults, except Raw which absorbs the
/// current draft's wire bytes (so a typed pick is never lost on the way to
/// the escape hatch) and re-picking the current group which keeps edits.
pub fn switch_kind(current: Option<&ActionDraft>, kind: ActionKind) -> ActionDraft {
    match (current, kind) {
        (Some(d), k) if d.kind() == k => d.clone(),
        (Some(d), ActionKind::Raw) => match d.to_device_action() {
            Ok(action) => {
                let (f, data) = action.encode();
                ActionDraft::Raw {
                    fn_id_text: format!("0x{f:02X}"),
                    data_text: data.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
                }
            }
            Err(_) => ActionDraft::default_for(ActionKind::Raw),
        },
        _ => ActionDraft::default_for(kind),
    }
}

// ---------------------------------------------------------------------------
// Display labels (shared by drafts and stored actions)
// ---------------------------------------------------------------------------

/// `mask+key` chord label, e.g. "LCtrl+C"; a mask-only payload (usage 0) is
/// the modifier chord itself.
fn chord_label(mask: u8, key: keys::KeyCode) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for (i, code) in MODIFIER_KEYS.iter().enumerate() {
        if mask & modifier_bit(*code) != 0 {
            parts.push(MODIFIER_LABELS[i]);
        }
    }
    let mut s = parts.join("+");
    if key != 0 {
        if !s.is_empty() {
            s.push('+');
        }
        s.push_str(&keys::key_display_name(key));
    }
    if s.is_empty() {
        s = format!("chord 0x{mask:02X}");
    }
    s
}

fn dpi_label(action: DpiAction) -> String {
    match action {
        DpiAction::Up => "DPI Up".into(),
        DpiAction::Down => "DPI Down".into(),
        DpiAction::Clutch { x, y } => format!("DPI Clutch {x}·{y}"),
        DpiAction::CycleUp => "DPI Cycle Up".into(),
        DpiAction::CycleDown => "DPI Cycle Down".into(),
    }
}

/// Combo-box label of a DPI action (public for the picker UI).
pub fn dpi_action_label(action: DpiAction) -> String {
    dpi_label(action)
}

fn profile_label(action: ProfileAction) -> String {
    match action {
        ProfileAction::Up => "Profile Up".into(),
        ProfileAction::Down => "Profile Down".into(),
        ProfileAction::Specific { profile_id } => format!("Profile → {profile_id}"),
        ProfileAction::CycleUp => "Profile Cycle Up".into(),
        ProfileAction::CycleDown => "Profile Cycle Down".into(),
    }
}

/// Combo-box label of a profile action (public for the picker UI).
pub fn profile_action_label(action: ProfileAction) -> String {
    profile_label(action)
}

/// Combo-box label of a scroll-wheel action.
pub fn scroll_name(action: ScrollWheelAction) -> &'static str {
    match action {
        ScrollWheelAction::Up => "Up",
        ScrollWheelAction::Down => "Down",
        ScrollWheelAction::CycleUp => "Cycle Up",
        ScrollWheelAction::CycleDown => "Cycle Down",
    }
}

fn win8_name(action: Win8Shortcut) -> &'static str {
    match action {
        Win8Shortcut::Screenshot => "Screenshot",
        Win8Shortcut::XboxGameBar => "Xbox Game Bar",
        Win8Shortcut::CycleApps => "Cycle Apps",
    }
}

/// Combo-box label of a Windows shortcut (public for the picker UI).
pub fn win8_action_label(action: Win8Shortcut) -> &'static str {
    win8_name(action)
}

fn power_name(action: PowerAction) -> &'static str {
    match action {
        PowerAction::SystemPower => "Power Down",
        PowerAction::SystemSleep => "Sleep",
        PowerAction::SystemWake => "Wake",
    }
}

/// Combo-box label of a system power control (public for the picker UI).
pub fn power_action_label(action: PowerAction) -> &'static str {
    power_name(action)
}

fn macro_label(macro_id: u16, variant: MacroVariant, repeats: u8) -> String {
    match variant {
        MacroVariant::Play => format!("macro 0x{macro_id:04X} ×{repeats}"),
        MacroVariant::Hold => format!("macro 0x{macro_id:04X} (hold)"),
        MacroVariant::Toggle => format!("macro 0x{macro_id:04X} (toggle)"),
        MacroVariant::Sequence => format!("macro 0x{macro_id:04X} (sequence)"),
    }
}

fn turbo_label(t: &TurboDraft) -> String {
    let interval = DeviceAction::turbo_interval_ms(t.keys_per_second);
    let target = match &t.target {
        TurboTarget::Key { modifiers, key } => chord_label(modifier_mask_checked(modifiers), *key),
        TurboTarget::Button { button_id } => button_label(*button_id),
    };
    format!("turbo {target} {interval} ms")
}

/// Label of a Razer special key (named when documented, hex otherwise).
pub fn razer_label(code: u8) -> String {
    match razer_key_name(code) {
        Some(n) => format!("Razer: {n}"),
        None => format!("Razer key 0x{code:02X}"),
    }
}

/// Compact display label of a wire (fnId, fnData) pair.
fn wire_label(fn_id: u8, data: &[u8]) -> String {
    if fn_id == 0 {
        return "Off".into();
    }
    let name = fn_id_name(fn_id);
    if data.is_empty() {
        format!("{name} · fn 0x{fn_id:02X}")
    } else {
        let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
        format!("{name} · {}", hex.join(" "))
    }
}

/// Display label of a stored (written) wire action — typed names via
/// `encode → decode`; unresolved catalog bytes (fnId 8 Lighting, Perfect180,
/// unknown fnIds, truncated payloads) keep the fnId hex form.
pub fn action_label(action: &DeviceAction) -> String {
    let (fn_id, data) = action.encode();
    match DeviceAction::decode(fn_id, &data) {
        DeviceAction::Off => "Off".into(),
        DeviceAction::KeyCode { modifiers, key } => chord_label(modifiers, key),
        DeviceAction::Media { key } => keys::key_display_name(key),
        DeviceAction::ButtonCode { button } => button_label(button.id()),
        DeviceAction::MacroPlay { macro_id, repeats } => macro_label(macro_id, MacroVariant::Play, repeats),
        DeviceAction::MacroHold { macro_id } => macro_label(macro_id, MacroVariant::Hold, 0),
        DeviceAction::MacroToggle { macro_id } => macro_label(macro_id, MacroVariant::Toggle, 0),
        DeviceAction::MacroSequence { macro_id } => macro_label(macro_id, MacroVariant::Sequence, 0),
        DeviceAction::Dpi(a) => dpi_label(a),
        DeviceAction::Profile(a) => profile_label(a),
        DeviceAction::HypershiftToggle => "Hypershift".into(),
        DeviceAction::TurboKey { modifiers, key, interval_ms } => {
            format!("turbo {} {interval_ms} ms", chord_label(modifiers, key))
        }
        DeviceAction::TurboButton { button, interval_ms } => {
            format!("turbo {} {interval_ms} ms", button_label(button.id()))
        }
        DeviceAction::ScrollWheel(a) => format!("Scroll {}", scroll_name(a)),
        DeviceAction::Win8Shortcut(a) => format!("Win: {}", win8_name(a)),
        DeviceAction::Power(a) => format!("Power: {}", power_name(a)),
        DeviceAction::DoubleClick => "Double click".into(),
        DeviceAction::RazerKey { code } => razer_label(code),
        DeviceAction::Controller { fw_id } => format!("Controller fw {fw_id}"),
        _ => wire_label(fn_id, &data),
    }
}

// ---------------------------------------------------------------------------
// Region lighting draft
// ---------------------------------------------------------------------------

/// Which `RegionEffect` shape the editor builds. `RegionEffect` carries the
/// colors inline, but the editor needs a kind selector + stable fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionKind {
    None,
    Static,
    BreathRandom,
    BreathSingle,
    BreathDual,
    Spectrum,
    Wave,
    Reactive,
}

impl RegionKind {
    pub const ALL: [RegionKind; 8] = [
        RegionKind::Spectrum,
        RegionKind::Static,
        RegionKind::BreathRandom,
        RegionKind::BreathSingle,
        RegionKind::BreathDual,
        RegionKind::Wave,
        RegionKind::Reactive,
        RegionKind::None,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RegionKind::None => "Off (none)",
            RegionKind::Static => "Static",
            RegionKind::BreathRandom => "Breathing (random)",
            RegionKind::BreathSingle => "Breathing (single)",
            RegionKind::BreathDual => "Breathing (dual)",
            RegionKind::Spectrum => "Spectrum",
            RegionKind::Wave => "Wave",
            RegionKind::Reactive => "Reactive",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegionDraft {
    pub profile_id: u8,
    pub region_id: u8,
    pub kind: RegionKind,
    pub color: [u8; 3],
    pub color2: [u8; 3],
    pub wave_dir: u8,
    pub reactive_speed: u8,
}

impl Default for RegionDraft {
    fn default() -> Self {
        // Synapse's own Trinity startup frame is `[profileId=1, regionId=0,
        // spectrum]` (REA §6.4) — a sane default shape for the editor.
        Self {
            profile_id: 1,
            region_id: 0,
            kind: RegionKind::Spectrum,
            color: [0x44, 0xFF, 0x44],
            color2: [0x00, 0x88, 0xFF],
            wave_dir: 1,
            reactive_speed: 2,
        }
    }
}

impl RegionDraft {
    /// Build the wire effect (clamps follow the core builders' semantics:
    /// wave dir 1..=2, reactive speed 1..=4).
    pub fn to_effect(&self) -> RegionEffect {
        let [r, g, b] = self.color;
        match self.kind {
            RegionKind::None => RegionEffect::None,
            RegionKind::Static => RegionEffect::Static { r, g, b },
            RegionKind::BreathRandom => RegionEffect::BreathRandom,
            RegionKind::BreathSingle => RegionEffect::BreathSingle { r, g, b },
            RegionKind::BreathDual => {
                let [r2, g2, b2] = self.color2;
                RegionEffect::BreathDual { r1: r, g1: g, b1: b, r2, g2, b2 }
            }
            RegionKind::Spectrum => RegionEffect::Spectrum,
            RegionKind::Wave => RegionEffect::Wave { dir: self.wave_dir.clamp(1, 2) },
            RegionKind::Reactive => RegionEffect::Reactive {
                speed: self.reactive_speed.clamp(1, 4),
                r,
                g,
                b,
            },
        }
    }

    /// True when the current draft differs from the last-applied state
    /// (a pure diff — unit-tested).
    pub fn differs_from(&self, applied: &(u8, u8, RegionEffect)) -> bool {
        let (p, r, e) = applied;
        *p != self.profile_id || *r != self.region_id || *e != self.to_effect()
    }
}

// ---------------------------------------------------------------------------
// Per-device UI state
// ---------------------------------------------------------------------------

/// Default factory action for a mouse button on the given layer.
pub fn default_mouse_action(button_id: u8, layer: ButtonLayer) -> DeviceAction {
    if layer == ButtonLayer::Hypershift {
        return DeviceAction::Off;
    }
    match button_id {
        1..=5 => DeviceAction::ButtonCode { button: DeviceButton(button_id) },
        9 => DeviceAction::ScrollWheel(ScrollWheelAction::Up),
        10 => DeviceAction::ScrollWheel(ScrollWheelAction::Down),
        b @ 64..=75 => {
            let idx = (b - 64) as usize;
            let key = crate::ui::mouse_page::TRINITY_12_KEYS.get(idx).copied().unwrap_or(0);
            if key != 0 {
                DeviceAction::KeyCode { modifiers: 0, key }
            } else {
                DeviceAction::Off
            }
        }
        _ => DeviceAction::Off,
    }
}

/// True when a keyboard's stored binding matches factory default on that layer.
pub fn is_default_keyboard_action(fw_id: u8, layer_code: u8, act: &DeviceAction) -> bool {
    if layer_code == ButtonLayer::Hypershift.code() {
        return matches!(act, DeviceAction::Off);
    }
    // Physical Fn key (next to RAlt on Huntsman V2 ANSI) & factory JP/Num= (0x85)
    if fw_id == 59 && matches!(act, DeviceAction::RazerKey { code: 1 }) {
        return true;
    }
    if fw_id == 107 && matches!(act, DeviceAction::KeyCode { modifiers: 0, key: 0x85 }) {
        return true;
    }
    keys::default_key_action(fw_id).as_ref() == Some(act)
}

/// Hardware slot LED color badge shown next to each on-board slot (Synapse 4 slot colors).
pub fn slot_indicator_color(id: u8) -> egui::Color32 {
    match id {
        1 => egui::Color32::from_rgb(0xE6, 0xE6, 0xE6),
        2 => egui::Color32::from_rgb(0xFF, 0x3B, 0x30),
        3 => egui::Color32::from_rgb(0x44, 0xD6, 0x2C),
        4 => egui::Color32::from_rgb(0x2E, 0x8B, 0xFF),
        5 => egui::Color32::from_rgb(0x00, 0xE5, 0xFF),
        _ => egui::Color32::from_rgb(0xB4, 0xB4, 0xB4),
    }
}

/// Active profile source selected in the unified header / Profiles page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveProfileSource {
    OnDevice(u8),
    Pc(String),
}

/// Which view a device page shows (Synapse top tabs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceTab {
    Customize,
    Performance,
    Lighting,
}

/// Naga Trinity magnetic side plate variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePlate {
    Two,
    Seven,
    Twelve,
}

impl SidePlate {
    #[allow(dead_code)]
    pub fn count(self) -> usize {
        match self {
            SidePlate::Two => 2,
            SidePlate::Seven => 7,
            SidePlate::Twelve => 12,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SidePlate::Two => "2-Button",
            SidePlate::Seven => "7-Button",
            SidePlate::Twelve => "12-Button",
        }
    }
}

/// Armed (first-click) confirmations for destructive SETs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arm {
    #[allow(dead_code)]
    ActivateProfile(u8),
    DeleteProfile(u8),
    ResetProfile(u8),
}

/// Per-device UI state of the unified On-device / Customize section.
#[derive(Clone, Debug)]
pub struct OnDeviceUi {
    pub device_tab: DeviceTab,
    pub side_plate: SidePlate,
    pub hypershift_view: bool,
    pub active_source: Option<ActiveProfileSource>,
    pub obm_drawer_open: bool,

    // -- device profiles ---------------------------------------------------
    pub profiles: Option<crate::bg_worker::ProfileSnapshot>,
    pub profiles_loading: bool,
    /// Auto-query-once guard for the safe class-0x05 GETs.
    pub profiles_queried: bool,
    pub profiles_error: Option<String>,
    pub profile_op_running: bool,
    pub profile_error: Option<String>,
    pub active_poll_in_flight: bool,
    pub last_active_poll: Option<std::time::Instant>,
    pub profile_poll_epoch: u64,
    pub create_id: u8,
    pub rename_drafts: BTreeMap<u8, String>,
    pub color_drafts: BTreeMap<u8, [u8; 3]>,
    pub armed: Option<Arm>,

    // -- on-device remap ---------------------------------------------------
    pub layer: ButtonLayer,
    /// Edited (pending) drafts keyed by (layer code, button id). A key here
    /// means "this button will be written on Apply".
    pub drafts: BTreeMap<(u8, u8), ActionDraft>,
    /// Stored mouse button assignments keyed by `(layer_code, button_id)`.
    pub written: BTreeMap<(u8, u8), DeviceAction>,
    /// Which `(profile_id, layer_code)` is currently loaded into `written`.
    pub buttons_loaded_for: Option<(u8, u8)>,
    /// Stored keyboard key assignments keyed by `(layer_code, fw_id)`.
    pub keys_written: BTreeMap<(u8, u8), DeviceAction>,
    /// Read-back of keyboard keys in flight (`0x02/0x8F`).
    pub keys_reading: bool,
    pub keys_read_error: Option<String>,
    /// Which `(profile_id, layer_code)` is currently loaded into `keys_written`.
    pub keys_loaded_for: Option<(u8, u8)>,
    /// Keyboard Gaming Mode (Win-key lock) state & toggle guard.
    pub game_mode: Option<bool>,
    pub game_mode_busy: bool,
    /// Extra cells tracked by raw button id (ids outside the documented
    /// side + standard lists).
    pub extra_buttons: BTreeSet<u8>,
    pub raw_button_id: u8,
    pub editing_cell: Option<u8>,
    pub editing_draft: Option<ActionDraft>,
    /// Search filter shared by the picker's key lists (Key group + turbo key).
    pub editing_key_filter: String,
    pub last_button_results: Vec<(u8, u8, bool, String)>,
    pub remap_running: bool,
    pub remap_error: Option<String>,
    /// Read-back of stored assignments in flight.
    pub buttons_reading: bool,
    /// Set when the last read-back failed wholesale (e.g. no channel).
    pub read_error: Option<String>,
    /// True once at least one successful read-back filled `written`.
    pub device_read_done: bool,

    // -- region lighting ---------------------------------------------------
    pub regions: Option<Vec<u8>>,
    pub regions_loading: bool,
    pub regions_queried: bool,
    pub regions_error: Option<String>,
    pub region: RegionDraft,
    pub region_applied: Option<(u8, u8, RegionEffect)>,
    pub region_running: bool,
    /// Scroll/logo/side colors for the verified 3-zone static frame
    /// (0x0F/0x03, profile 0 / region 0 — docs §12.4).
    pub zone_colors: [[u8; 3]; 3],

    // -- device macro storage ----------------------------------------------
    pub macro_storage: Option<MacroStorageInfo>,
    pub macro_error: Option<String>,
    pub macros_loading: bool,
    pub macros_queried: bool,
}

impl Default for OnDeviceUi {
    fn default() -> Self {
        Self {
            device_tab: DeviceTab::Customize,
            side_plate: SidePlate::Twelve,
            hypershift_view: false,
            active_source: None,
            obm_drawer_open: false,
            profiles: None,
            profiles_loading: false,
            profiles_queried: false,
            profiles_error: None,
            profile_op_running: false,
            profile_error: None,
            active_poll_in_flight: false,
            last_active_poll: None,
            profile_poll_epoch: 0,
            create_id: 0,
            rename_drafts: BTreeMap::new(),
            color_drafts: BTreeMap::new(),
            armed: None,
            layer: ButtonLayer::Normal,
            drafts: BTreeMap::new(),
            written: BTreeMap::new(),
            buttons_loaded_for: None,
            keys_written: BTreeMap::new(),
            keys_reading: false,
            keys_read_error: None,
            keys_loaded_for: None,
            game_mode: None,
            game_mode_busy: false,
            extra_buttons: BTreeSet::new(),
            raw_button_id: 0,
            editing_cell: None,
            editing_draft: None,
            editing_key_filter: String::new(),
            last_button_results: Vec::new(),
            remap_running: false,
            remap_error: None,
            buttons_reading: false,
            read_error: None,
            device_read_done: false,
            regions: None,
            regions_loading: false,
            regions_queried: false,
            regions_error: None,
            region: RegionDraft::default(),
            region_applied: None,
            region_running: false,
            zone_colors: [[0x44, 0xFF, 0x44]; 3],
            macro_storage: None,
            macro_error: None,
            macros_loading: false,
            macros_queried: false,
        }
    }
}

impl OnDeviceUi {
    /// Validated wire writes for the Apply click: every edited cell becomes
    /// `(buttonId, layerCode, action)`, in stable (layer, button) order.
    pub fn validate_edits(&self) -> Result<Vec<(u8, u8, DeviceAction)>, String> {
        let mut out = Vec::new();
        for (&(layer_code, button), draft) in &self.drafts {
            let action = draft
                .to_device_action()
                .map_err(|e| format!("button {button} ({} layer): {e}", layer_name(layer_code)))?;
            // The wire builder truncates fnData to 5 bytes — reject here
            // instead so nothing is silently cut off (REA §9.0). Typed
            // variants are ≤ 5 by construction; this guards the Raw hatch.
            let (_, data) = action.encode();
            if data.len() > MAX_FN_DATA {
                return Err(format!(
                    "button {button} ({} layer): encoded fnData is {} bytes — the device carries at most {MAX_FN_DATA}",
                    layer_name(layer_code),
                    data.len()
                ));
            }
            out.push((button, layer_code, action));
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Active hardware profile poll state transition (pure, unit-tested)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollOutcome {
    /// Stale epoch, busy, unchanged, or transient error — do nothing.
    Ignored,
    /// Hardware switched from `prev` to `new_id`.
    Switched {
        prev: Option<u8>,
        new_id: u8,
        slot_name: String,
        need_full_refresh: bool,
        layer_code: u8,
    },
}

/// Process a background `0x05/0x84` active-profile poll reply without touching HID or egui.
pub fn apply_active_profile_poll(
    st: &mut OnDeviceUi,
    epoch: u64,
    active: Result<u8, String>,
    now: std::time::Instant,
) -> PollOutcome {
    st.active_poll_in_flight = false;
    st.last_active_poll = Some(now);

    if epoch != st.profile_poll_epoch || st.profile_op_running || st.profiles_loading {
        return PollOutcome::Ignored;
    }
    let Ok(new_id) = active else {
        return PollOutcome::Ignored;
    };
    let Some(snap) = st.profiles.as_mut() else {
        return PollOutcome::Ignored;
    };

    let prev = snap.active;
    if prev == Some(new_id) {
        return PollOutcome::Ignored;
    }

    snap.active = Some(new_id);
    st.active_source = Some(ActiveProfileSource::OnDevice(new_id));
    st.buttons_loaded_for = None;
    st.keys_loaded_for = None;
    st.written.clear();
    st.keys_written.clear();

    let need_full_refresh = !snap.ids.contains(&new_id);
    let slot_name =
        crate::app::display_profile_name(new_id, snap.names.get(&new_id).map(|s| s.as_str()));

    PollOutcome::Switched {
        prev,
        new_id,
        slot_name,
        need_full_refresh,
        layer_code: st.layer.code(),
    }
}

// ---------------------------------------------------------------------------
// Background result handler (runs on the UI thread, drains BgMsg::OnDevice)
// ---------------------------------------------------------------------------

pub fn handle_result(app: &mut RustSynapseApp, device: &rsyn_core::DeviceId, data: OnDeviceData) {
    let name = app.device_name(device);
    match data {
        OnDeviceData::Profiles(res) => {
            let (ids_text, active_text, errors) = match &res {
                Ok(s) => (
                    s.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", "),
                    s.active.map(|a| a.to_string()).unwrap_or_else(|| "unknown".into()),
                    s.errors.clone(),
                ),
                Err(e) => (String::new(), String::new(), vec![e.clone()]),
            };
            let dev = app.device_by_id(device).cloned();
            let caps = app.probe_of(device).and_then(|p| p.caps);
            let pc_active = dev.as_ref().and_then(|d| {
                app.store.as_ref().and_then(|s| {
                    let chosen = s.active_profile(d.pid)?;
                    let exists = s.profiles(d.pid).iter().any(|p| p.name == chosen);
                    exists.then_some(chosen)
                })
            });
            let mut read_keys_target: Option<(u8, u8)> = None;
            let mut read_buttons_target: Option<(u8, u8)> = None;
            {
                let st = app.ondevice_ui_mut(device);
                st.profiles_loading = false;
                st.profiles_queried = true;
                st.last_active_poll = Some(std::time::Instant::now());
                st.profile_poll_epoch = st.profile_poll_epoch.wrapping_add(1);
                match res {
                    Ok(mut snap) => {
                        if st.create_id == 0 {
                            st.create_id = snap.ids.iter().max().map(|m| m.saturating_add(1)).unwrap_or(1);
                        }
                        for id in &snap.ids {
                            let clean = snap
                                .names
                                .get(id)
                                .map(|n| crate::app::sanitize_profile_name(n))
                                .unwrap_or_default();
                            snap.names.insert(*id, clean.clone());
                            st.rename_drafts.insert(*id, clean);
                        }
                        for (id, c) in &snap.colors {
                            st.color_drafts.entry(*id).or_insert([c.r, c.g, c.b]);
                        }
                        if st.active_source.is_none() {
                            if let Some(pc_name) = pc_active {
                                st.active_source = Some(ActiveProfileSource::Pc(pc_name));
                            } else if let Some(active_id) = snap.active {
                                st.active_source = Some(ActiveProfileSource::OnDevice(active_id));
                            }
                        } else if matches!(st.active_source, Some(ActiveProfileSource::OnDevice(_))) {
                            if let Some(active_id) = snap.active {
                                st.active_source = Some(ActiveProfileSource::OnDevice(active_id));
                            }
                        }
                        let active_slot = snap.active;
                        let layer_code = st.layer.code();
                        st.profiles = Some(snap);
                        st.profiles_error = None;

                        if let Some(active_id) = active_slot {
                            if let Some(d) = &dev {
                                if d.kind == rsyn_core::DeviceKind::Keyboard {
                                    if st.keys_loaded_for != Some((active_id, layer_code)) && !st.keys_reading {
                                        st.keys_reading = true;
                                        st.keys_read_error = None;
                                        read_keys_target = Some((active_id, layer_code));
                                    }
                                } else if d.kind == rsyn_core::DeviceKind::Mouse
                                    && caps.map(|c| c.remap_on_device).unwrap_or(false)
                                    && st.buttons_loaded_for != Some((active_id, layer_code))
                                    && !st.buttons_reading
                                {
                                    st.buttons_reading = true;
                                    st.read_error = None;
                                    read_buttons_target = Some((active_id, layer_code));
                                }
                            }
                        }
                    }
                    Err(e) => st.profiles_error = Some(e),
                }
            }
            if let Some(d) = dev {
                if let Some((pid_slot, layer_code)) = read_keys_target {
                    crate::bg_worker::spawn_ondevice_read_keys(app.bg_tx(), d.clone(), pid_slot, layer_code);
                }
                if let Some((pid_slot, layer_code)) = read_buttons_target {
                    let mut ids: Vec<u8> = trinity_side_buttons().iter().map(|(_, id)| *id).collect();
                    ids.extend(standard_buttons().iter().map(|(_, id)| *id));
                    crate::bg_worker::spawn_ondevice_read_buttons(app.bg_tx(), d, Some(pid_slot), layer_code, ids);
                }
            }
            if ids_text.is_empty() {
                app.log_line(format!("{name}: device profile list FAILED — {errors:?}"));
            } else {
                app.log_line(format!(
                    "{name}: device profiles [{}] — active {}{}",
                    ids_text,
                    active_text,
                    if errors.is_empty() {
                        String::new()
                    } else {
                        format!(" ({errors:?})")
                    }
                ));
            }
        }
        OnDeviceData::Regions(res) => {
            let ids = match &res {
                Ok(v) => v.clone(),
                Err(_) => Vec::new(),
            };
            {
                let st = app.ondevice_ui_mut(device);
                st.regions_loading = false;
                st.regions_queried = true;
                match res {
                    Ok(v) => {
                        st.regions = Some(v);
                        st.regions_error = None;
                    }
                    Err(e) => st.regions_error = Some(e),
                }
            }
            if ids.is_empty() {
                app.log_line(format!("{name}: region id list FAILED (the editor still allows manual ids)"));
            } else {
                let hex: Vec<String> = ids.iter().map(|i| format!("{i}")).collect();
                app.log_line(format!("{name}: lighting regions [{}]", hex.join(", ")));
            }
        }
        OnDeviceData::MacroStorage(res) => {
            let line = match &res {
                Ok(info) => format!(
                    "max id {}, max {}",
                    info.max_id,
                    mem_label(info.max_memory)
                ),
                Err(e) => format!("FAILED — {e}"),
            };
            {
                let st = app.ondevice_ui_mut(device);
                st.macros_loading = false;
                st.macros_queried = true;
                match res {
                    Ok(info) => {
                        st.macro_storage = Some(info);
                        st.macro_error = None;
                    }
                    Err(e) => st.macro_error = Some(e),
                }
            }
            app.log_line(format!("{name}: macro storage — {line}"));
        }
        OnDeviceData::ProfileOp { op, id, ok, detail } => {
            let dev = app.device_by_id(device).cloned();
            {
                let st = app.ondevice_ui_mut(device);
                st.profile_op_running = false;
                st.armed = None;
                st.last_active_poll = Some(std::time::Instant::now());
                st.profile_poll_epoch = st.profile_poll_epoch.wrapping_add(1);
                if ok {
                    st.profile_error = None;
                    if op == "activate" {
                        st.active_source = Some(ActiveProfileSource::OnDevice(id));
                    }
                    if op == "activate" || op == "reset" {
                        st.buttons_loaded_for = None;
                        st.keys_loaded_for = None;
                        st.written.clear();
                        st.keys_written.clear();
                    }
                    // Re-query (safe GETs) so the list reflects the device —
                    // only when the worker will actually run.
                    if dev.is_some() {
                        st.profiles_loading = true;
                    }
                } else {
                    st.profile_error = Some(format!("{op} slot {id}: {detail}"));
                }
            }
            app.log_line(format!(
                "{name}: device profile {op} {id} {} ({detail})",
                if ok { "ok" } else { "FAILED" }
            ));
            if ok {
                if let Some(dev) = dev {
                    crate::bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev);
                }
            }
        }
        OnDeviceData::ButtonsRead { layer_code, results } => {
            let read_count = results.iter().filter(|(_, r)| r.is_ok()).count();
            let failed = results.len() - read_count;
            {
                let st = app.ondevice_ui_mut(device);
                st.buttons_reading = false;
                if read_count > 0 {
                    st.device_read_done = true;
                    st.read_error = None;
                    if let Some(pid_slot) = match &st.active_source {
                        Some(ActiveProfileSource::OnDevice(id)) => Some(*id),
                        _ => st.profiles.as_ref().and_then(|s| s.active),
                    } {
                        st.buttons_loaded_for = Some((pid_slot, layer_code));
                    }
                }
                for (button, res) in &results {
                    match res {
                        Ok(action) => {
                            st.written.insert((layer_code, *button), action.clone());
                            st.last_button_results.retain(|(b, l, _, _)| !(b == button && l == &layer_code));
                        }
                        Err(e) => {
                            st.last_button_results
                                .push((*button, layer_code, false, format!("read failed: {e}")));
                        }
                    }
                }
                if failed == results.len() && !results.is_empty() {
                    st.read_error = results
                        .iter()
                        .find_map(|(_, r)| r.as_ref().err().cloned())
                        .or_else(|| Some("read failed".into()));
                }
            }
            app.log_line(format!(
                "{name}: read {read_count} stored assignment(s) ({} layer){}",
                crate::ondevice::layer_name(layer_code),
                if failed > 0 {
                    format!(" — {failed} read(s) failed")
                } else {
                    String::new()
                }
            ));
        }
        OnDeviceData::KeysRead { profile_id, layer_code, results } => {
            let summary = {
                let st = app.ondevice_ui_mut(device);
                st.keys_reading = false;
                match results {
                    Ok(entries) => {
                        st.keys_read_error = None;
                        st.keys_loaded_for = Some((profile_id, layer_code));
                        st.keys_written.retain(|(l, _), _| *l != layer_code);
                        let n = entries.len();
                        for (fw_id, action) in entries {
                            st.keys_written.insert((layer_code, fw_id), action);
                        }
                        format!(
                            "read {n} key assignment(s) (slot {profile_id}, {} layer)",
                            layer_name(layer_code)
                        )
                    }
                    Err(e) => {
                        st.keys_read_error = Some(e.clone());
                        format!("key read failed (slot {profile_id}): {e}")
                    }
                }
            };
            app.log_line(format!("{name}: {summary}"));
        }
        OnDeviceData::KeyApplied { profile_id, fw_id, layer_code, action, result } => {
            let detail = match &result {
                Ok(()) => format!(
                    "wrote key fw#{fw_id} -> {} (slot {profile_id}, {})",
                    action_label(&action),
                    layer_name(layer_code)
                ),
                Err(e) => format!("key fw#{fw_id} apply FAILED: {e}"),
            };
            {
                let st = app.ondevice_ui_mut(device);
                st.remap_running = false;
                match result {
                    Ok(()) => {
                        st.keys_written.insert((layer_code, fw_id), action);
                        st.remap_error = None;
                    }
                    Err(e) => {
                        st.remap_error = Some(e);
                    }
                }
            }
            app.log_line(format!("{name}: {detail}"));
        }
        OnDeviceData::GameModeApplied { ok, enabled, detail } => {
            {
                let st = app.ondevice_ui_mut(device);
                st.game_mode_busy = false;
                if ok {
                    if let Some(on) = enabled {
                        st.game_mode = Some(on);
                    }
                }
            }
            app.log_line(format!("{name}: {detail}"));
        }
        OnDeviceData::ButtonsApplied { ok, detail, per_button } => {
            {
                let st = app.ondevice_ui_mut(device);
                st.remap_running = false;
                st.last_button_results = per_button
                    .iter()
                    .map(|(b, l, _a, r)| {
                        (
                            *b,
                            *l,
                            r.is_ok(),
                            r.as_ref().err().cloned().unwrap_or_default(),
                        )
                    })
                    .collect();
                for (button, layer, action, res) in &per_button {
                    match res {
                        Ok(()) => {
                            st.written.insert((*layer, *button), action.clone());
                            st.drafts.remove(&(*layer, *button));
                        }
                        Err(_) => {} // draft stays pending so the user can retry
                    }
                }
            }
            let failed = per_button.iter().filter(|(_, _, _, r)| r.is_err()).count();
            app.log_line(format!(
                "{name}: on-device button apply {} — {detail}{}",
                if ok { "ok" } else { "FAILED" },
                if failed > 0 {
                    format!(" ({failed} button write(s) failed)")
                } else {
                    String::new()
                }
            ));
        }
        OnDeviceData::RegionApplied { profile_id, region_id, effect, ok, detail } => {
            {
                let st = app.ondevice_ui_mut(device);
                st.region_running = false;
                if ok {
                    st.region_applied = Some((profile_id, region_id, effect));
                }
            }
            app.log_line(format!(
                "{name}: region effect {} (profile {profile_id}, region {region_id}) {} ({detail})",
                region_effect_name(&effect),
                if ok { "ok" } else { "FAILED" }
            ));
        }
        OnDeviceData::ActiveProfilePolled { epoch, active } => {
            let outcome = apply_active_profile_poll(
                app.ondevice_ui_mut(device),
                epoch,
                active,
                std::time::Instant::now(),
            );
            if let PollOutcome::Switched {
                prev,
                new_id,
                slot_name,
                need_full_refresh,
                layer_code,
            } = outcome
            {
                if let Some(dev) = app.device_by_id(device).cloned() {
                    app.clear_active_pc_profile(dev.pid);
                    app.push_profile_to_engine(dev.pid, Vec::new(), Vec::new());

                    if app.profiles_ui.selected_pid == Some(dev.pid)
                        && matches!(
                            app.profiles_ui.selection,
                            Some(crate::ui::profiles_page::Selection::OnDevice(old)) if Some(old) == prev
                        )
                    {
                        app.profiles_ui.selection =
                            Some(crate::ui::profiles_page::Selection::OnDevice(new_id));
                    }

                    if need_full_refresh {
                        app.ondevice_ui_mut(&dev.id).profiles_loading = true;
                        crate::bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev);
                    } else {
                        app.trigger_layer_readback(&dev, new_id, layer_code);
                    }
                }
                if prev.is_some() {
                    app.set_profile_toast(name.clone(), new_id, slot_name.clone());
                    app.log_line(format!(
                        "{name}: hardware profile switched -> {slot_name} (Slot #{new_id})"
                    ));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests (pure logic only — no device I/O, no egui)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fn_id_parses_hex_decimal_and_rejects_junk() {
        assert_eq!(parse_fn_id("0x1F"), Ok(31));
        assert_eq!(parse_fn_id("0X1f"), Ok(31));
        assert_eq!(parse_fn_id("1F"), Ok(31));
        assert_eq!(parse_fn_id("ff"), Ok(255));
        assert_eq!(parse_fn_id("31"), Ok(31));
        assert_eq!(parse_fn_id(" 0x0A "), Ok(10));
        assert!(parse_fn_id("").is_err());
        assert!(parse_fn_id("0x1F0").is_err()); // over u8
        assert!(parse_fn_id("zz").is_err());
        assert!(parse_fn_id("-1").is_err());
    }

    #[test]
    fn hex_bytes_accept_all_layouts() {
        assert_eq!(parse_hex_bytes(""), Ok(vec![]));
        assert_eq!(parse_hex_bytes("AA BB"), Ok(vec![0xAA, 0xBB]));
        assert_eq!(parse_hex_bytes("AABB"), Ok(vec![0xAA, 0xBB]));
        assert_eq!(parse_hex_bytes("0x0A, 0x0B"), Ok(vec![10, 11]));
        assert_eq!(parse_hex_bytes("0a;bb cc"), Ok(vec![0x0A, 0xBB, 0xCC]));
        assert!(parse_hex_bytes("AAB").is_err()); // odd packed length
        assert!(parse_hex_bytes("GG").is_err());
        assert!(parse_hex_bytes("0x").is_err());
    }

    #[test]
    fn hex_bytes_enforces_fn_data_capacity() {
        // Corrected 0x02/0x0C layout: fnData ≤ 5 bytes (REA §9.0).
        let big = "AB ".repeat(6);
        assert!(parse_hex_bytes(&big).is_err());
        let ok = "AB ".repeat(5);
        assert_eq!(parse_hex_bytes(&ok).unwrap().len(), 5);
    }

    #[test]
    fn action_draft_conversions() {
        assert_eq!(ActionDraft::Off.to_device_action(), Ok(DeviceAction::Off));
        let d = ActionDraft::Raw { fn_id_text: "0x12".into(), data_text: "01 02".into() };
        assert_eq!(
            d.to_device_action(),
            Ok(DeviceAction::Raw { fn_id: 0x12, data: vec![1, 2], thresholds: [0, 0] })
        );
        // fnId 0 is Off — Raw with fnId 0 must be rejected.
        let zero = ActionDraft::Raw { fn_id_text: "0".into(), data_text: String::new() };
        assert!(zero.to_device_action().is_err());
        // Invalid payload rejected.
        let junk = ActionDraft::Raw { fn_id_text: "0x12".into(), data_text: "GG".into() };
        assert!(junk.to_device_action().is_err());
    }

    #[test]
    fn action_draft_roundtrips_through_written() {
        let original = DeviceAction::Raw { fn_id: 0x33, data: vec![0xDE, 0xAD], thresholds: [0, 0] };
        let draft = ActionDraft::from_written(Some(&original));
        assert_eq!(draft.to_device_action().unwrap(), DeviceAction::Raw { fn_id: 0x33, data: vec![0xDE, 0xAD], thresholds: [0, 0] });
        assert_eq!(ActionDraft::from_written(Some(&DeviceAction::Off)), ActionDraft::Off);
        assert_eq!(ActionDraft::from_written(None), ActionDraft::Off);
    }

    #[test]
    fn modifier_mask_helpers_roundtrip() {
        for (i, code) in MODIFIER_KEYS.iter().enumerate() {
            assert_eq!(modifier_bit(*code), 1u8 << i);
            assert_eq!(DeviceAction::modifier_mask(&[*code]), 1u8 << i);
        }
        let mut checked = [false; 8];
        checked[0] = true; // LCtrl
        checked[7] = true; // RGUI
        let mask = modifier_mask_checked(&checked);
        assert_eq!(mask, 0x81);
        assert_eq!(mask_to_checked(mask), checked);
        assert_eq!(mask_to_checked(0x00), [false; 8]);
        assert_eq!(mask_to_checked(0xFF), [true; 8]);
    }

    #[test]
    fn macro_id_parser_follows_fn_id_convention() {
        assert_eq!(parse_macro_id("0x1211"), Ok(0x1211));
        assert_eq!(parse_macro_id("0Xc11"), Ok(0x0C11));
        assert_eq!(parse_macro_id("C11"), Ok(0x0C11)); // hex via a-f digit
        assert_eq!(parse_macro_id("25"), Ok(25)); // plain digits are decimal
        assert_eq!(parse_macro_id(" 4625 "), Ok(4625));
        assert!(parse_macro_id("").is_err());
        assert!(parse_macro_id("zz").is_err());
        assert!(parse_macro_id("0x1FFFF").is_err()); // over u16
        assert!(parse_macro_id("-1").is_err());
    }

    /// Every picker draft type converts to its DeviceAction variant, encodes
    /// to ≤ 5 bytes, decodes back to the same variant and re-prefills a draft
    /// that re-encodes to identical wire bytes (REA §9.1 round-trip contract).
    #[test]
    fn every_picker_draft_type_roundtrips() {
        let mut lctrl_rgui = [false; 8];
        lctrl_rgui[0] = true;
        lctrl_rgui[7] = true;
        let drafts: Vec<ActionDraft> = vec![
            ActionDraft::Off,
            ActionDraft::Key { modifiers: lctrl_rgui, key: keys::KEY_C },
            ActionDraft::Media { key: keys::CONSUMER_NEXT },
            ActionDraft::Button { button_id: 5 },
            ActionDraft::Macro { macro_id_text: "0x1211".into(), variant: MacroVariant::Play, repeats: 3 },
            ActionDraft::Macro { macro_id_text: "0x1211".into(), variant: MacroVariant::Hold, repeats: 1 },
            ActionDraft::Macro { macro_id_text: "0x1211".into(), variant: MacroVariant::Toggle, repeats: 1 },
            ActionDraft::Macro { macro_id_text: "0x1211".into(), variant: MacroVariant::Sequence, repeats: 1 },
            ActionDraft::Dpi(DpiAction::Up),
            ActionDraft::Dpi(DpiAction::Down),
            ActionDraft::Dpi(DpiAction::CycleUp),
            ActionDraft::Dpi(DpiAction::CycleDown),
            ActionDraft::Dpi(DpiAction::Clutch { x: 3000, y: 640 }),
            ActionDraft::Profile(ProfileAction::Up),
            ActionDraft::Profile(ProfileAction::Down),
            ActionDraft::Profile(ProfileAction::Specific { profile_id: 4 }),
            ActionDraft::Profile(ProfileAction::CycleUp),
            ActionDraft::Profile(ProfileAction::CycleDown),
            ActionDraft::HypershiftToggle,
            ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Key { modifiers: lctrl_rgui, key: keys::KEY_W },
                keys_per_second: 7,
            }),
            ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Button { button_id: 10 },
                keys_per_second: 50,
            }),
            ActionDraft::ScrollWheel(ScrollWheelAction::Up),
            ActionDraft::ScrollWheel(ScrollWheelAction::Down),
            ActionDraft::ScrollWheel(ScrollWheelAction::CycleUp),
            ActionDraft::ScrollWheel(ScrollWheelAction::CycleDown),
            ActionDraft::Win8Shortcut(Win8Shortcut::Screenshot),
            ActionDraft::Win8Shortcut(Win8Shortcut::XboxGameBar),
            ActionDraft::Win8Shortcut(Win8Shortcut::CycleApps),
            ActionDraft::Power(PowerAction::SystemPower),
            ActionDraft::Power(PowerAction::SystemSleep),
            ActionDraft::Power(PowerAction::SystemWake),
            ActionDraft::DoubleClick,
            ActionDraft::RazerKey { code: 89 },
            ActionDraft::RazerKey { code: 216 },
            ActionDraft::Controller { fw_id: 9 },
        ];
        for d in &drafts {
            let action = d.to_device_action().unwrap();
            let (fn_id, data) = action.encode();
            assert!(data.len() <= MAX_FN_DATA, "fnData overflow for {d:?}");
            // decode mirrors encode (core contract)…
            assert_eq!(DeviceAction::decode(fn_id, &data), action, "decode {d:?}");
            // …and the wire pair prefills a draft that re-encodes to the
            // exact same bytes (picker contract; keys/sec is recovered from
            // the lossy ms interval, so drafts are compared via the wire).
            let prefilled = ActionDraft::from_wire(fn_id, &data);
            let (fn_id2, data2) = prefilled.to_device_action().unwrap().encode();
            assert_eq!((fn_id, data), (fn_id2, data2), "prefill {d:?}");
            assert_eq!(prefilled.kind(), d.kind(), "prefill kind {d:?}");
            // from_written (stored action) lands on the same draft.
            assert_eq!(ActionDraft::from_written(Some(&action)).kind(), d.kind(), "from_written {d:?}");
        }
    }

    #[test]
    fn validation_rejects_bad_drafts() {
        // bad macro ids
        for bad in ["", "zz", "0", "0x1FFFF"] {
            let d = ActionDraft::Macro {
                macro_id_text: bad.into(),
                variant: MacroVariant::Play,
                repeats: 1,
            };
            assert!(d.to_device_action().is_err(), "macro id '{bad}'");
        }
        // zero repeat count
        let zero_repeats = ActionDraft::Macro {
            macro_id_text: "5".into(),
            variant: MacroVariant::Play,
            repeats: 0,
        };
        assert!(zero_repeats.to_device_action().is_err());
        // turbo keys/sec range
        for kps in [0u16, 1001, 65535] {
            let t = ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Button { button_id: 4 },
                keys_per_second: kps,
            });
            assert!(t.to_device_action().is_err(), "kps {kps}");
        }
        // button id 0
        assert!(ActionDraft::Button { button_id: 0 }.to_device_action().is_err());
        // media must be consumer-page
        assert!(ActionDraft::Media { key: keys::KEY_A }.to_device_action().is_err());
        // fnData overflow stays rejected in the Raw escape hatch…
        let big = ActionDraft::Raw {
            fn_id_text: "0x08".into(),
            data_text: "AB AB AB AB AB AB".into(),
        };
        assert!(big.to_device_action().is_err());
        // …and validate_edits surfaces the first invalid cell before Apply.
        let mut st = OnDeviceUi::default();
        st.drafts.insert((0x01, 70), big);
        let err = st.validate_edits().unwrap_err();
        assert!(err.contains("button 70"), "{err}");
        // a valid draft passes the post-encode capacity guard
        st.drafts.insert((0x01, 70), ActionDraft::Off);
        assert!(st.validate_edits().is_ok());
    }

    #[test]
    fn typed_prefill_from_readback() {
        // Old Raw writes of typed fnIds normalize to their typed drafts…
        let raw_key = DeviceAction::Raw { fn_id: 2, data: vec![0, 21], thresholds: [0, 0] };
        assert_eq!(
            ActionDraft::from_written(Some(&raw_key)),
            ActionDraft::Key { modifiers: [false; 8], key: keys::KEY_R }
        );
        // …stored typed actions prefill their fields…
        let play = DeviceAction::MacroPlay { macro_id: 0x1211, repeats: 2 };
        assert_eq!(
            ActionDraft::from_written(Some(&play)),
            ActionDraft::Macro {
                macro_id_text: "0x1211".into(),
                variant: MacroVariant::Play,
                repeats: 2,
            }
        );
        let turbo = DeviceAction::TurboButton { button: DeviceButton(10), interval_ms: 20 };
        assert_eq!(
            ActionDraft::from_written(Some(&turbo)),
            ActionDraft::Turbo(TurboDraft {
                target: TurboTarget::Button { button_id: 10 },
                keys_per_second: 50, // 1000/50 = 20 ms (log-verified layout)
            })
        );
        let chord = DeviceAction::KeyCode { modifiers: 0x83, key: keys::KEY_C };
        assert_eq!(
            ActionDraft::from_written(Some(&chord)),
            ActionDraft::Key {
                modifiers: {
                    let mut m = [false; 8];
                    m[0] = true; // LCtrl
                    m[1] = true; // LShift
                    m[7] = true; // RGUI
                    m
                },
                key: keys::KEY_C,
            }
        );
        // …and catalog entries without a picker group keep their exact bytes.
        let p180 = DeviceAction::Perfect180 { left: true, report_count: 500, enabled: true };
        let (f, d) = p180.encode();
        assert_eq!(
            ActionDraft::from_written(Some(&p180)),
            ActionDraft::Raw {
                fn_id_text: format!("0x{f:02X}"),
                data_text: d.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
            }
        );
        assert_eq!(ActionDraft::from_written(Some(&DeviceAction::Off)), ActionDraft::Off);
        assert_eq!(ActionDraft::from_written(None), ActionDraft::Off);
    }

    #[test]
    fn switch_kind_preserves_and_absorbs() {
        use ActionKind::*;
        // re-picking the current group keeps the edits
        let d = ActionDraft::Dpi(DpiAction::Clutch { x: 1600, y: 1600 });
        assert_eq!(switch_kind(Some(&d), Dpi), d);
        // typed → Raw absorbs the exact wire bytes
        let raw = switch_kind(Some(&d), Raw);
        assert_eq!(
            raw,
            ActionDraft::Raw { fn_id_text: "0x06".into(), data_text: "05 06 40 06 40".into() }
        );
        assert_eq!(raw.to_device_action().unwrap().encode(), d.to_device_action().unwrap().encode());
        // switching groups resets to that group's defaults
        assert_eq!(switch_kind(Some(&d), Key), ActionDraft::default_for(Key));
        assert_eq!(switch_kind(None, Turbo), ActionDraft::default_for(Turbo));
    }

    #[test]
    fn picker_defaults_cover_every_kind() {
        for kind in ActionKind::ALL {
            let d = ActionDraft::default_for(kind);
            assert_eq!(d.kind(), kind);
            // every fresh typed draft is immediately writable (Raw and Macro
            // carry free-form fields the user must fill first)
            if !matches!(kind, ActionKind::Raw | ActionKind::Macro) {
                assert!(d.to_device_action().is_ok(), "default {kind:?} invalid");
            }
        }
    }

    #[test]
    fn labels_are_typed_and_readable() {
        assert_eq!(ActionDraft::Off.label(), "Off");
        assert_eq!(ActionDraft::Key { modifiers: [false; 8], key: keys::KEY_R }.label(), "R");
        let mut ctrl = [false; 8];
        ctrl[0] = true;
        assert_eq!(ActionDraft::Key { modifiers: ctrl, key: keys::KEY_C }.label(), "LCtrl+C");
        assert_eq!(ActionDraft::Media { key: keys::CONSUMER_NEXT }.label(), "Next Track");
        assert_eq!(ActionDraft::Button { button_id: 4 }.label(), "Mouse: X1");
        assert_eq!(
            ActionDraft::Macro {
                macro_id_text: "0x1211".into(),
                variant: MacroVariant::Play,
                repeats: 2,
            }
            .label(),
            "macro 0x1211 ×2"
        );
        assert_eq!(
            ActionDraft::Macro {
                macro_id_text: String::new(),
                variant: MacroVariant::Hold,
                repeats: 1,
            }
            .label(),
            "macro (invalid id)"
        );
        assert_eq!(ActionDraft::Dpi(DpiAction::Clutch { x: 3000, y: 3000 }).label(), "DPI Clutch 3000·3000");
        assert_eq!(ActionDraft::Profile(ProfileAction::Specific { profile_id: 2 }).label(), "Profile → 2");
        assert_eq!(ActionDraft::HypershiftToggle.label(), "Hypershift");
        assert_eq!(ActionDraft::Win8Shortcut(Win8Shortcut::Screenshot).label(), "Win: Screenshot");
        assert_eq!(ActionDraft::Power(PowerAction::SystemSleep).label(), "Power: Sleep");
        assert_eq!(ActionDraft::RazerKey { code: 89 }.label(), "Razer: HyperShift Button");
        assert_eq!(ActionDraft::RazerKey { code: 0x5A }.label(), "Razer key 0x5A");
        assert_eq!(ActionDraft::Controller { fw_id: 9 }.label(), "Controller fw 9");
        assert_eq!(
            ActionDraft::Raw { fn_id_text: "0x08".into(), data_text: "01 02".into() }.label(),
            "lighting · 01 02"
        );

        // stored-action labels ride decode of the wire encoding
        assert_eq!(action_label(&DeviceAction::KeyCode { modifiers: 0, key: keys::KEY_R }), "R");
        assert_eq!(action_label(&DeviceAction::Off), "Off");
        assert_eq!(action_label(&DeviceAction::DoubleClick), "Double click");
        assert_eq!(action_label(&DeviceAction::ButtonCode { button: DeviceButton(64) }), "button 64");
        assert_eq!(action_label(&DeviceAction::Media { key: keys::CONSUMER_NEXT }), "Next Track");
        assert_eq!(action_label(&DeviceAction::ScrollWheel(ScrollWheelAction::Down)), "Scroll Down");
        // unresolved fnId 8 keeps the wire form
        assert_eq!(
            action_label(&DeviceAction::Raw { fn_id: 8, data: vec![1, 2], thresholds: [0, 0] }),
            "lighting · 01 02"
        );
    }

    #[test]
    fn validate_edits_reports_first_invalid_cell() {
        let mut st = OnDeviceUi::default();
        st.drafts.insert((0x01, 65), ActionDraft::Off);
        st.drafts.insert((0x01, 66), ActionDraft::Raw { fn_id_text: "bad".into(), data_text: String::new() });
        let err = st.validate_edits().unwrap_err();
        assert!(err.contains("button 66"), "{err}");
        st.drafts.insert((0x01, 66), ActionDraft::Raw { fn_id_text: "0x7".into(), data_text: String::new() });
        let writes = st.validate_edits().unwrap();
        assert_eq!(writes, vec![(65, 0x01, DeviceAction::Off), (66, 0x01, DeviceAction::Raw { fn_id: 7, data: vec![], thresholds: [0, 0] })]);
    }

    #[test]
    fn region_draft_builds_effects_and_clamps() {
        let mut d = RegionDraft::default();
        d.kind = RegionKind::Static;
        d.color = [1, 2, 3];
        assert_eq!(d.to_effect(), RegionEffect::Static { r: 1, g: 2, b: 3 });
        d.kind = RegionKind::Wave;
        d.wave_dir = 9;
        assert_eq!(d.to_effect(), RegionEffect::Wave { dir: 2 });
        d.kind = RegionKind::Reactive;
        d.reactive_speed = 0;
        assert_eq!(
            d.to_effect(),
            RegionEffect::Reactive { speed: 1, r: 1, g: 2, b: 3 }
        );
        d.kind = RegionKind::BreathDual;
        d.color2 = [4, 5, 6];
        assert_eq!(
            d.to_effect(),
            RegionEffect::BreathDual { r1: 1, g1: 2, b1: 3, r2: 4, g2: 5, b2: 6 }
        );
    }

    #[test]
    fn region_diff_detects_changes() {
        let applied = (1u8, 0u8, RegionEffect::Spectrum);
        let mut d = RegionDraft::default(); // spectrum @ profile 1 region 0
        assert!(!d.differs_from(&applied));
        d.region_id = 1;
        assert!(d.differs_from(&applied));
        d.region_id = 0;
        d.kind = RegionKind::Static;
        assert!(d.differs_from(&applied));
        d.kind = RegionKind::Spectrum;
        d.profile_id = 4;
        assert!(d.differs_from(&applied));
    }

    #[test]
    fn side_buttons_are_wire_ids_64_to_75() {
        let cells = trinity_side_buttons();
        assert_eq!(cells.len(), 12);
        assert_eq!(cells[0], (1, 64));
        assert_eq!(cells[7], (8, 71)); // log-verified: SPad_num8 → 71 (REA §9.1)
        assert_eq!(cells[11], (12, 75));
    }

    #[test]
    fn fn_id_names_cover_the_catalog() {
        assert_eq!(fn_id_name(0), "Off");
        assert_eq!(fn_id_name(2), "key");
        assert_eq!(fn_id_name(8), "lighting");
        assert_eq!(fn_id_name(12), "hypershift");
        assert_eq!(fn_id_name(99), "fn");
    }

    #[test]
    fn region_names_cover_live_ids() {
        assert_eq!(region_name(0), "All (aggregate)");
        assert_eq!(region_name(1), "Scroll wheel");
        assert_eq!(region_name(4), "Logo");
        assert_eq!(region_name(17), "Side panel");
        assert_eq!(region_name(99), "Region");
    }

    #[test]
    fn mem_label_formats_kib() {
        assert_eq!(mem_label(0), "0 B");
        assert_eq!(mem_label(512), "512 B");
        assert_eq!(mem_label(131_072), "128 KiB (131072 B)");
    }

    #[test]
    fn layer_code_roundtrip() {
        // Corrected REA §9.0 codes: 0 = Normal, 1 = Hypershift.
        for code in [0x00u8, 0x01] {
            assert_eq!(layer_from_code(code).code(), code);
        }
        assert_eq!(layer_from_code(0x99), ButtonLayer::Normal); // unknown → Normal
        assert_eq!(layer_name(0x00), "Normal");
        assert_eq!(layer_name(0x01), "Hypershift");
        assert_eq!(layer_name(0x02), "?");
    }

    #[test]
    fn standard_buttons_use_the_documented_bx_ids() {
        let std = standard_buttons();
        assert_eq!(std[0], ("Left", 1));
        assert_eq!(std[1], ("Right", 2));
        assert_eq!(std[2], ("Middle", 3));
        assert_eq!(std[3], ("X1", 4));
        assert_eq!(std[4], ("X2", 5));
        assert_eq!(std[5], ("Wheel Up", 9));
        assert_eq!(std[6], ("Wheel Down", 10));
    }

    #[test]
    fn region_effect_names_are_readable() {
        assert_eq!(region_effect_name(&RegionEffect::Spectrum), "spectrum");
        assert_eq!(region_effect_name(&RegionEffect::None), "none");
        assert_eq!(region_effect_name(&RegionEffect::Static { r: 0, g: 0, b: 255 }), "static #0000FF");
    }

    fn sample_ui_with_profiles(active: Option<u8>, ids: Vec<u8>) -> OnDeviceUi {
        let mut names = BTreeMap::new();
        names.insert(2, "mc".to_string());
        names.insert(4, "Fortnite".to_string());
        OnDeviceUi {
            profiles_queried: true,
            active_source: active.map(ActiveProfileSource::OnDevice),
            profiles: Some(crate::bg_worker::ProfileSnapshot {
                ids,
                active,
                names,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn active_profile_poll_unchanged_is_ignored_and_preserves_pc_override() {
        let mut st = sample_ui_with_profiles(Some(1), vec![1, 2, 4]);
        st.active_source = Some(ActiveProfileSource::Pc("Desktop".into()));
        st.buttons_loaded_for = Some((1, 0));
        st.written.insert((0, 64), DeviceAction::Off);
        st.active_poll_in_flight = true;

        let now = std::time::Instant::now();
        let out = apply_active_profile_poll(&mut st, 0, Ok(1), now);
        assert_eq!(out, PollOutcome::Ignored);
        assert!(!st.active_poll_in_flight);
        assert_eq!(st.active_source, Some(ActiveProfileSource::Pc("Desktop".into())));
        assert_eq!(st.buttons_loaded_for, Some((1, 0)));
        assert_eq!(st.written.len(), 1);
    }

    #[test]
    fn active_profile_poll_detects_known_slot_switch_and_clears_cached_bindings() {
        let mut st = sample_ui_with_profiles(Some(1), vec![1, 2, 4]);
        st.buttons_loaded_for = Some((1, 0));
        st.keys_loaded_for = Some((1, 0));
        st.written.insert((0, 64), DeviceAction::Off);
        st.keys_written.insert((0, 10), DeviceAction::Off);
        st.active_poll_in_flight = true;

        let now = std::time::Instant::now();
        let out = apply_active_profile_poll(&mut st, 0, Ok(4), now);
        assert_eq!(
            out,
            PollOutcome::Switched {
                prev: Some(1),
                new_id: 4,
                slot_name: "Fortnite".into(),
                need_full_refresh: false,
                layer_code: 0,
            }
        );
        assert!(!st.active_poll_in_flight);
        assert_eq!(st.profiles.as_ref().and_then(|s| s.active), Some(4));
        assert_eq!(st.active_source, Some(ActiveProfileSource::OnDevice(4)));
        assert!(st.buttons_loaded_for.is_none());
        assert!(st.keys_loaded_for.is_none());
        assert!(st.written.is_empty());
        assert!(st.keys_written.is_empty());
    }

    #[test]
    fn active_profile_poll_requests_full_refresh_for_unknown_slot() {
        let mut st = sample_ui_with_profiles(Some(1), vec![1, 2]);
        let out = apply_active_profile_poll(&mut st, 0, Ok(3), std::time::Instant::now());
        assert_eq!(
            out,
            PollOutcome::Switched {
                prev: Some(1),
                new_id: 3,
                slot_name: "Slot 3".into(),
                need_full_refresh: true,
                layer_code: 0,
            }
        );
    }

    #[test]
    fn active_profile_poll_ignores_stale_epoch_busy_or_err() {
        let mut st = sample_ui_with_profiles(Some(1), vec![1, 2, 4]);
        st.profile_poll_epoch = 3;
        let now = std::time::Instant::now();

        assert_eq!(apply_active_profile_poll(&mut st, 2, Ok(4), now), PollOutcome::Ignored);
        assert_eq!(st.profiles.as_ref().and_then(|s| s.active), Some(1));

        st.profile_op_running = true;
        assert_eq!(apply_active_profile_poll(&mut st, 3, Ok(4), now), PollOutcome::Ignored);
        st.profile_op_running = false;

        assert_eq!(
            apply_active_profile_poll(&mut st, 3, Err("timeout".into()), now),
            PollOutcome::Ignored
        );
        assert_eq!(st.profiles.as_ref().and_then(|s| s.active), Some(1));
    }
}
