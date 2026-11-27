//! Decision core — the only place remap policy lives (REMAP_ENGINE_DESIGN §5.1,
//! §6, §8.4). Pure functions over the current `MappingTable` snapshot so the
//! whole policy is unit-testable without hooks.

use rsyn_core::config::Action;
use std::collections::HashMap;

use crate::keys_map;

/// Normalized trigger identity — scancode-first (design §1 #10, §8.2).
/// `KeyCode` in `rsyn-core::keys` maps 1:1 through `keys_map`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct KeyId {
    /// Windows Set-1 make code (masked to 0xFF for real codes).
    /// Sentinel for Pause (E1 1D 45 flattened by the OS): `0xE11D`.
    pub make_code: u16,
    /// E0 prefix (LLKHF_EXTENDED / RI_KEY_E0).
    pub extended: bool,
}

/// Pause sentinel: the LL hook reports Pause as sc 0x45 (same as NumLock);
/// only the VK / RI_KEY_E1 flag disambiguates it. We give it its own KeyId
/// per design §8.2 ("make_code=0xE1_1D sentinel").
pub const PAUSE_MAKE_CODE: u16 = 0xE11D;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MouseId {
    Left,
    Right,
    Middle,
    /// XBUTTON index 1|2 (HIWORD of `MSLLHOOKSTRUCT.mouseData`).
    X(u8),
    /// Wheel notch, normalized to ±1 (design §8.3).
    Wheel(i16),
    /// Horizontal tilt notch, normalized to ±1 (positive = right).
    Tilt(i16),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TriggerId {
    Key(KeyId),
    Mouse(MouseId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Down,
    Up,
}

impl Phase {
    pub fn is_down(self) -> bool {
        self == Phase::Down
    }
}

/// Attribution verdict at decision time (design §6 `DeviceSlot`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceSlot {
    /// Resolved through the attribution cache: interned `DeviceId` index in the
    /// registry plus a raw pointer to the immortal `Arc<DeviceId>` registry
    /// entry (the hook must never lock or allocate; see state.rs).
    Device { idx: u32, ptr: usize },
    /// No matching raw-input observation (first press / virtual device).
    Unknown,
    /// Synthetic (SendInput) — hDevice == NULL [VERIFIED].
    Synthetic,
}

/// One observed input event, normalized across both observation points
/// (design §6 `InputEvent`).
#[derive(Clone, Copy, Debug)]
pub struct InputEvent {
    pub trigger: TriggerId,
    pub phase: Phase,
    /// as reported by the hook (may be L/R-agnostic)
    pub vk: u16,
    pub device: DeviceSlot,
    /// LLKHF_INJECTED / LLMHF_INJECTED
    pub injected: bool,
    /// dwExtraInfo carries one of our RSYN markers
    pub ours: bool,
    pub t_us: u64,
}

/// Non-injectable deferred actions, executed on the executor thread.
#[derive(Clone, Debug)]
pub enum Deferred {
    Macro(String),
    Launch { program: String, args: Option<String> },
    DpiStage { index: u8 },
}

/// What the hook should do with an event (design §8.4).
#[derive(Clone, Debug)]
pub enum Decision {
    /// CallNextHookEx — the common path (cost: two hash probes).
    Pass,
    /// Return 1, inject nothing (Disabled / heartbeat echo).
    Swallow,
    /// Return 1 + inject the replacement synchronously inside the callback.
    FastPath { replacement: TriggerId },
    /// Return 1 + enqueue for the executor thread.
    Defer(Deferred),
}

/// Decision-time view of the rules (design §6 `MappingTable` / `RuleSet`).
/// Copy-on-write: rebuilt wholesale on every mapping change, one atomic store.
pub struct MappingTable {
    /// Suspend switch rides in the snapshot so the hook reads it with the
    /// same atomic load as the rules.
    pub suspended: bool,
    pub keys: HashMap<KeyId, RuleSet>,
    pub mouse: HashMap<MouseId, RuleSet>,
}

impl Default for MappingTable {
    fn default() -> Self {
        Self {
            suspended: false,
            keys: HashMap::new(),
            mouse: HashMap::new(),
        }
    }
}

#[derive(Default, Debug)]
pub struct RuleSet {
    /// Applies to any device including unattributed ones.
    pub any: Option<Action>,
    /// Applies only when attributed to this interned device; wins over `any`.
    pub devices: HashMap<u32, Action>,
}

/// Decide for a *physical, non-ping, non-suspended* event (those filters are
/// applied by the caller — hook.rs — before reaching here; see §8.4 table).
pub fn decide(table: &MappingTable, ev: &InputEvent) -> Decision {
    if table.suspended {
        return Decision::Pass;
    }
    let rules = match ev.trigger {
        TriggerId::Key(k) => table.keys.get(&k),
        TriggerId::Mouse(m) => table.mouse.get(&m),
    };
    let Some(rules) = rules else { return Decision::Pass };

    let action = match ev.device {
        DeviceSlot::Device { idx, .. } => rules.devices.get(&idx).or(rules.any.as_ref()),
        DeviceSlot::Unknown => rules.any.as_ref(),
        DeviceSlot::Synthetic => return Decision::Pass,
    };
    let Some(action) = action else { return Decision::Pass };

    match action {
        Action::Disabled => Decision::Swallow,
        Action::Key { code } => match keys_map::keycode_to_replacement(*code) {
            Some(k) => Decision::FastPath {
                replacement: TriggerId::Key(k),
            },
            None => Decision::Pass, // unmappable action: keep native behavior
        },
        Action::Mouse { button } => Decision::FastPath {
            replacement: TriggerId::Mouse(MouseId::from_button(*button)),
        },
        Action::Media { key } => {
            // Media keys ride the consumer-page encoding (rsyn-core::keys).
            match keys_map::keycode_to_replacement(key.key_code()) {
                Some(k) => Decision::FastPath {
                    replacement: TriggerId::Key(k),
                },
                None => Decision::Pass,
            }
        }
        Action::Macro { id } => {
            if ev.phase.is_down() {
                Decision::Defer(Deferred::Macro(id.clone()))
            } else {
                Decision::Swallow
            }
        }
        Action::Launch { program, args } => {
            if ev.phase.is_down() {
                Decision::Defer(Deferred::Launch {
                    program: program.clone(),
                    args: args.clone(),
                })
            } else {
                Decision::Swallow
            }
        }
        Action::DpiStage { index } => {
            if !ev.phase.is_down() {
                Decision::Swallow
            } else if matches!(ev.device, DeviceSlot::Device { .. }) {
                Decision::Defer(Deferred::DpiStage { index: *index })
            } else {
                // Can't switch DPI stage of an unknown device; pass through
                // rather than eat the button (§7.3 first-press policy).
                Decision::Pass
            }
        }
    }
}

impl MouseId {
    pub fn from_button(b: rsyn_core::config::MouseButton) -> MouseId {
        use rsyn_core::config::MouseButton as B;
        match b {
            B::Left => MouseId::Left,
            B::Right => MouseId::Right,
            B::Middle => MouseId::Middle,
            B::X1 => MouseId::X(1),
            B::X2 => MouseId::X(2),
            B::WheelUp => MouseId::Wheel(1),
            B::WheelDown => MouseId::Wheel(-1),
            B::TiltLeft => MouseId::Tilt(-1),
            B::TiltRight => MouseId::Tilt(1),
        }
    }

    pub fn to_button(self) -> rsyn_core::config::MouseButton {
        use rsyn_core::config::MouseButton as B;
        match self {
            MouseId::Left => B::Left,
            MouseId::Right => B::Right,
            MouseId::Middle => B::Middle,
            MouseId::X(1) => B::X1,
            MouseId::X(_) => B::X2,
            MouseId::Wheel(n) if n > 0 => B::WheelUp,
            MouseId::Wheel(_) => B::WheelDown,
            MouseId::Tilt(n) if n > 0 => B::TiltRight,
            MouseId::Tilt(_) => B::TiltLeft,
        }
    }

    /// True for triggers that have a real Up phase (latchable).
    pub fn latchable(self) -> bool {
        !matches!(self, MouseId::Wheel(_) | MouseId::Tilt(_))
    }
}

impl TriggerId {
    pub fn latchable(self) -> bool {
        match self {
            TriggerId::Key(_) => true,
            TriggerId::Mouse(m) => m.latchable(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys_map;
    use rsyn_core::config::{Action, MappingRule, MouseButton, Trigger};
    use rsyn_core::device::DeviceId;
    use rsyn_core::keys;
    use std::sync::Arc;

    fn table_with(rules: &[(DeviceId, Vec<MappingRule>)], registry: &crate::state::DeviceRegistry) -> MappingTable {
        let mut map: HashMap<DeviceId, Vec<MappingRule>> = HashMap::new();
        for (d, r) in rules {
            map.entry(d.clone()).or_default().extend(r.iter().cloned());
        }
        let mut problems = Vec::new();
        crate::state::build_table(&map, registry, false, &mut problems)
    }

    // tiny registry double for tests
    fn keys_map_test_registry() -> crate::state::DeviceRegistry {
        crate::state::DeviceRegistry::new()
    }

    fn ev(trigger: TriggerId, phase: Phase, device: DeviceSlot) -> InputEvent {
        InputEvent {
            trigger,
            phase,
            vk: 0,
            device,
            injected: false,
            ours: false,
            t_us: 0,
        }
    }

    fn reg_intern(reg: &crate::state::DeviceRegistry, id: &str) -> u32 {
        reg.intern(&DeviceId(id.into()))
    }

    #[test]
    fn no_rule_passes() {
        let reg = keys_map_test_registry();
        let t = table_with(&[], &reg);
        let e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_A).unwrap()),
            Phase::Down,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e), Decision::Pass));
    }

    #[test]
    fn disabled_swallows() {
        let reg = keys_map_test_registry();
        let t = table_with(
            &[(
                DeviceId("".into()),
                vec![MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Disabled,
                }],
            )],
            &reg,
        );
        let e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Down,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e), Decision::Swallow));
    }

    #[test]
    fn device_scoped_wins_over_any() {
        let reg = keys_map_test_registry();
        let idx = reg_intern(&reg, "USB\\VID_1532&PID_0067\\1");
        let t = table_with(
            &[
                (
                    DeviceId("".into()),
                    vec![MappingRule {
                        trigger: Trigger::Mouse { button: MouseButton::X1 },
                        action: Action::Key { code: keys::KEY_A },
                    }],
                ),
                (
                    DeviceId("USB\\VID_1532&PID_0067\\1".into()),
                    vec![MappingRule {
                        trigger: Trigger::Mouse { button: MouseButton::X1 },
                        action: Action::Key { code: keys::KEY_B },
                    }],
                ),
            ],
            &reg,
        );
        let trig = TriggerId::Mouse(MouseId::X(1));
        let attributed = ev(trig, Phase::Down, DeviceSlot::Device { idx, ptr: 0 });
        match decide(&t, &attributed) {
            Decision::FastPath { replacement } => {
                // KEY_B → Set-1 0x30
                assert_eq!(replacement, TriggerId::Key(KeyId { make_code: 0x30, extended: false }));
            }
            other => panic!("expected FastPath, got {other:?}"),
        }
        let unknown = ev(trig, Phase::Down, DeviceSlot::Unknown);
        match decide(&t, &unknown) {
            Decision::FastPath { replacement } => {
                // KEY_A → Set-1 0x1E
                assert_eq!(replacement, TriggerId::Key(KeyId { make_code: 0x1E, extended: false }));
            }
            other => panic!("expected FastPath (any), got {other:?}"),
        }
    }

    #[test]
    fn unknown_without_any_passes() {
        let reg = keys_map_test_registry();
        let _idx = reg_intern(&reg, "USB\\VID_1532&PID_026C\\1");
        let t = table_with(
            &[(
                DeviceId("USB\\VID_1532&PID_026C\\1".into()),
                vec![MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Disabled,
                }],
            )],
            &reg,
        );
        let e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Down,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e), Decision::Pass));
    }

    #[test]
    fn suspend_disables_everything() {
        let reg = keys_map_test_registry();
        let mut t = table_with(
            &[(
                DeviceId("".into()),
                vec![MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Disabled,
                }],
            )],
            &reg,
        );
        t.suspended = true;
        let e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Down,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e), Decision::Pass));
    }

    #[test]
    fn dpi_stage_unknown_device_passes() {
        let reg = keys_map_test_registry();
        let t = table_with(
            &[(
                DeviceId("".into()),
                vec![MappingRule {
                    trigger: Trigger::Mouse { button: MouseButton::X2 },
                    action: Action::DpiStage { index: 2 },
                }],
            )],
            &reg,
        );
        let e = ev(TriggerId::Mouse(MouseId::X(2)), Phase::Down, DeviceSlot::Unknown);
        assert!(matches!(decide(&t, &e), Decision::Pass));
        // attributed → defer
        let idx = reg_intern(&reg, "USB\\VID_1532&PID_0067\\1");
        let e2 = ev(
            TriggerId::Mouse(MouseId::X(2)),
            Phase::Down,
            DeviceSlot::Device { idx, ptr: 0 },
        );
        assert!(matches!(
            decide(&t, &e2),
            Decision::Defer(Deferred::DpiStage { index: 2 })
        ));
    }

    #[test]
    fn macro_defers_down_swallows_up() {
        let reg = keys_map_test_registry();
        let t = table_with(
            &[(
                DeviceId("".into()),
                vec![MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Macro { id: "m1".into() },
                }],
            )],
            &reg,
        );
        let e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Down,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e), Decision::Defer(Deferred::Macro(id)) if id == "m1"));
        let e2 = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Up,
            DeviceSlot::Unknown,
        );
        assert!(matches!(decide(&t, &e2), Decision::Swallow));
    }

    #[test]
    fn synthetic_never_remapped() {
        let reg = keys_map_test_registry();
        let t = table_with(
            &[(
                DeviceId("".into()),
                vec![MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Key { code: keys::KEY_F16 },
                }],
            )],
            &reg,
        );
        let mut e = ev(
            TriggerId::Key(keys_map::keycode_to_keyid(keys::KEY_F13).unwrap()),
            Phase::Down,
            DeviceSlot::Synthetic,
        );
        assert!(matches!(decide(&t, &e), Decision::Pass));
        e.device = DeviceSlot::Unknown;
        assert!(matches!(decide(&t, &e), Decision::FastPath { .. }));
    }

    #[test]
    fn arc_device_id_stability() {
        // registry entries are leaked Arc-backed; stable_ptr must round-trip
        let reg = keys_map_test_registry();
        let idx = reg_intern(&reg, "USB\\VID_1532&PID_0067\\1");
        let ptr = reg.stable_ptr(idx);
        let back: Arc<DeviceId> = unsafe { Arc::clone(&*(ptr as *const Arc<DeviceId>)) };
        assert_eq!(back.0, "USB\\VID_1532&PID_0067\\1");
        assert_eq!(reg.get(idx).unwrap().0, "USB\\VID_1532&PID_0067\\1");
    }

    #[test]
    fn mouse_id_button_roundtrip() {
        for b in [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::X1,
            MouseButton::X2,
            MouseButton::WheelUp,
            MouseButton::WheelDown,
            MouseButton::TiltLeft,
            MouseButton::TiltRight,
        ] {
            assert_eq!(MouseId::from_button(b).to_button(), b);
        }
        assert_eq!(MouseId::from_button(MouseButton::X2), MouseId::X(2));
    }
}
