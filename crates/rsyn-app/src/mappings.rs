//! Pure mapping/label helpers used by the GUI (unit-tested; no egui here).

use rsyn_core::keys::{self, KeyCode};
use rsyn_core::{Action, MappingRule, MediaKey, Trigger};

// --- Simulation keys the mock engine cycles through ------------------------

pub const SIM_KEY_A: KeyCode = keys::KEY_Q;
pub const SIM_KEY_B: KeyCode = keys::KEY_F13;

// --- Trigger/action labels --------------------------------------------------

/// Human-readable trigger, e.g. "Q", "Side Button 1".
pub fn trigger_label(trigger: &Trigger) -> String {
    match trigger {
        Trigger::Key { code } => keys::key_display_name(*code),
        Trigger::Mouse { button } => button.display_name().to_string(),
    }
}

/// Kind glyph for a trigger, e.g. "Key Q" / "Mouse: Side Button 1".
pub fn trigger_long_label(trigger: &Trigger) -> String {
    match trigger {
        Trigger::Key { .. } => format!("Key {}", trigger_label(trigger)),
        Trigger::Mouse { .. } => format!("Mouse: {}", trigger_label(trigger)),
    }
}

/// Human-readable action. `macro_names` resolves `Action::Macro` ids.
pub fn action_label(action: &Action, macro_names: &dyn Fn(&str) -> Option<String>) -> String {
    match action {
        Action::Disabled => "Disable".into(),
        Action::Key { code } => format!("Key: {}", keys::key_display_name(*code)),
        Action::Mouse { button } => format!("Mouse: {}", button.display_name()),
        Action::Media { key } => format!("Media: {}", media_label(*key)),
        Action::Macro { id } => {
            let name = macro_names(id).unwrap_or_else(|| id.clone());
            format!("Macro: {name}")
        }
        Action::Launch { program, args } => match args {
            Some(a) if !a.is_empty() => format!("Launch: {program} {a}"),
            _ => format!("Launch: {program}"),
        },
        Action::DpiStage { index } => format!("DPI Stage {index}"),
    }
}

pub fn media_label(key: MediaKey) -> &'static str {
    match key {
        MediaKey::PlayPause => "Play/Pause",
        MediaKey::Stop => "Stop",
        MediaKey::Next => "Next Track",
        MediaKey::Prev => "Prev Track",
        MediaKey::VolUp => "Volume Up",
        MediaKey::VolDown => "Volume Down",
        MediaKey::Mute => "Mute",
    }
}

// --- Mapping table edits -----------------------------------------------------

/// Replace the rule for `trigger` (or append). A rule mapping to the same
/// action as before is kept (idempotent no-op at the caller's discretion).
pub fn upsert_rule(rules: &mut Vec<MappingRule>, trigger: Trigger, action: Action) {
    match rules.iter_mut().find(|r| r.trigger == trigger) {
        Some(r) => r.action = action,
        None => rules.push(MappingRule { trigger, action }),
    }
}

/// Remove the rule for `trigger`. Returns true when something was removed.
pub fn remove_rule(rules: &mut Vec<MappingRule>, trigger: &Trigger) -> bool {
    let before = rules.len();
    rules.retain(|r| &r.trigger != trigger);
    rules.len() != before
}

/// Action currently bound to `trigger`, if any (and not a no-op Disable).
pub fn bound_action<'a>(rules: &'a [MappingRule], trigger: &Trigger) -> Option<&'a Action> {
    rules
        .iter()
        .find(|r| &r.trigger == trigger)
        .map(|r| &r.action)
        .filter(|a| **a != Action::Disabled)
}

// --- Key list for pickers / grids --------------------------------------------

/// All key codes offered in pickers and the keyboard grid (letters, digits,
/// punctuation, F-row, nav cluster, modifiers, numpad, media/consumer keys).
pub fn all_key_codes() -> Vec<KeyCode> {
    use keys::*;
    vec![
        // Letters
        KEY_A, KEY_B, KEY_C, KEY_D, KEY_E, KEY_F, KEY_G, KEY_H, KEY_I, KEY_J, KEY_K, KEY_L, KEY_M,
        KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R, KEY_S, KEY_T, KEY_U, KEY_V, KEY_W, KEY_X, KEY_Y, KEY_Z,
        // Digits
        KEY_1, KEY_2, KEY_3, KEY_4, KEY_5, KEY_6, KEY_7, KEY_8, KEY_9, KEY_0,
        // Punctuation
        KEY_MINUS, KEY_EQUAL, KEY_LBRACKET, KEY_RBRACKET, KEY_BACKSLASH, KEY_SEMICOLON,
        KEY_APOSTROPHE, KEY_GRAVE, KEY_COMMA, KEY_DOT, KEY_SLASH,
        // Whitespace/control
        KEY_TAB, KEY_SPACE, KEY_ENTER, KEY_ESC, KEY_BACKSPACE, KEY_CAPSLOCK,
        // F-row
        KEY_F1, KEY_F2, KEY_F3, KEY_F4, KEY_F5, KEY_F6, KEY_F7, KEY_F8, KEY_F9, KEY_F10, KEY_F11,
        KEY_F12, KEY_F13, KEY_F14, KEY_F15, KEY_F16, KEY_F17, KEY_F18, KEY_F19, KEY_F20, KEY_F21,
        KEY_F22, KEY_F23, KEY_F24,
        // Nav
        KEY_PRINTSCREEN, KEY_SCROLLLOCK, KEY_PAUSE, KEY_INSERT, KEY_HOME, KEY_PAGEUP, KEY_DELETE,
        KEY_END, KEY_PAGEDOWN, KEY_UP, KEY_DOWN, KEY_LEFT, KEY_RIGHT, KEY_APPLICATION,
        // Modifiers
        KEY_LCTRL, KEY_LSHIFT, KEY_LALT, KEY_LGUI, KEY_RCTRL, KEY_RSHIFT, KEY_RALT, KEY_RGUI,
        // Numpad
        KEY_NUMLOCK, KEY_KP_SLASH, KEY_KP_ASTERISK, KEY_KP_MINUS, KEY_KP_PLUS, KEY_KP_ENTER,
        KEY_KP_EQUAL, KEY_KP_1, KEY_KP_2, KEY_KP_3, KEY_KP_4, KEY_KP_5, KEY_KP_6, KEY_KP_7,
        KEY_KP_8, KEY_KP_9, KEY_KP_0, KEY_KP_DOT,
        // Media / consumer
        CONSUMER_PLAY_PAUSE, CONSUMER_STOP, CONSUMER_PREV, CONSUMER_NEXT, CONSUMER_VOL_UP,
        CONSUMER_VOL_DOWN, CONSUMER_MUTE,
    ]
}

/// Case-insensitive substring match of a key's display name (picker filter).
pub fn key_matches(filter: &str, code: KeyCode) -> bool {
    let f = filter.trim().to_lowercase();
    if f.is_empty() {
        return true;
    }
    keys::key_display_name(code).to_lowercase().contains(&f)
}

/// Filtered, ordered key list for a picker.
pub fn filtered_keys(filter: &str) -> Vec<KeyCode> {
    all_key_codes()
        .into_iter()
        .filter(|c| key_matches(filter, *c))
        .collect()
}

// --- DPI stages --------------------------------------------------------------

/// Parse a comma/space separated DPI stage list ("800, 1600, 3200").
/// Values clamped to 100..=30000; duplicates removed; empty input → None.
pub fn parse_dpi_stages(text: &str) -> Option<Vec<u16>> {
    let mut out: Vec<u16> = Vec::new();
    for part in text.split([',', ' ', ';']) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let v: u32 = p.parse().ok()?;
        let v = v.clamp(100, 30_000) as u16;
        if !out.contains(&v) {
            out.push(v);
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsyn_core::MouseButton;

    fn no_macros(id: &str) -> Option<String> {
        let _ = id;
        None
    }

    #[test]
    fn trigger_labels() {
        assert_eq!(trigger_label(&Trigger::Key { code: keys::KEY_Q }), "Q");
        assert_eq!(trigger_label(&Trigger::Key { code: keys::KEY_F13 }), "F13");
        assert_eq!(trigger_label(&Trigger::Key { code: keys::CONSUMER_MUTE }), "Mute");
        assert_eq!(
            trigger_label(&Trigger::Mouse { button: MouseButton::X1 }),
            "Side Button 1"
        );
        assert_eq!(trigger_long_label(&Trigger::Mouse { button: MouseButton::Left }), "Mouse: Left Click");
    }

    #[test]
    fn action_labels() {
        assert_eq!(action_label(&Action::Disabled, &no_macros), "Disable");
        assert_eq!(
            action_label(&Action::Key { code: keys::KEY_W }, &no_macros),
            "Key: W"
        );
        assert_eq!(
            action_label(&Action::Media { key: MediaKey::VolUp }, &no_macros),
            "Media: Volume Up"
        );
        assert_eq!(
            action_label(&Action::DpiStage { index: 3 }, &no_macros),
            "DPI Stage 3"
        );
        assert_eq!(
            action_label(
                &Action::Launch { program: "notepad.exe".into(), args: None },
                &no_macros
            ),
            "Launch: notepad.exe"
        );
        assert_eq!(
            action_label(&Action::Macro { id: "m1".into() }, &|id: &str| {
                (id == "m1").then(|| "Combo".to_string())
            }),
            "Macro: Combo"
        );
        assert_eq!(
            action_label(&Action::Macro { id: "gone".into() }, &no_macros),
            "Macro: gone"
        );
    }

    #[test]
    fn upsert_replaces_same_trigger() {
        let mut rules = vec![MappingRule {
            trigger: Trigger::Mouse { button: MouseButton::X1 },
            action: Action::Key { code: keys::KEY_Q },
        }];
        upsert_rule(
            &mut rules,
            Trigger::Mouse { button: MouseButton::X1 },
            Action::Media { key: MediaKey::Mute },
        );
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].action, Action::Media { key: MediaKey::Mute });

        upsert_rule(&mut rules, Trigger::Key { code: keys::KEY_A }, Action::Disabled);
        assert_eq!(rules.len(), 2);
    }

    #[test]
    fn remove_rule_and_bound_action() {
        let mut rules = vec![MappingRule {
            trigger: Trigger::Key { code: keys::KEY_A },
            action: Action::Disabled,
        }];
        assert!(remove_rule(&mut rules, &Trigger::Key { code: keys::KEY_A }));
        assert!(!remove_rule(&mut rules, &Trigger::Key { code: keys::KEY_A }));

        rules.push(MappingRule {
            trigger: Trigger::Mouse { button: MouseButton::X2 },
            action: Action::Disabled,
        });
        assert!(bound_action(&rules, &Trigger::Mouse { button: MouseButton::X2 }).is_none(),
            "Disabled bindings are not surfaced as actions");
    }

    #[test]
    fn key_filter() {
        assert!(key_matches("f13", keys::KEY_F13));
        assert!(key_matches("vol", keys::CONSUMER_VOL_UP));
        assert!(key_matches("", keys::KEY_Z));
        assert!(!key_matches("q", keys::KEY_W));
        let f = filtered_keys("num ");
        assert!(f.contains(&keys::KEY_NUMLOCK));
        assert!(!f.contains(&keys::KEY_A));
    }

    #[test]
    fn dpi_stage_parsing() {
        assert_eq!(parse_dpi_stages("800, 1600, 3200"), Some(vec![800, 1600, 3200]));
        assert_eq!(parse_dpi_stages("800 800 400"), Some(vec![800, 400]));
        assert_eq!(parse_dpi_stages("50"), Some(vec![100]), "clamped to >= 100");
        assert_eq!(parse_dpi_stages(""), None);
        assert_eq!(parse_dpi_stages("abc"), None);
    }

    #[test]
    fn all_keys_are_named() {
        for code in all_key_codes() {
            let name = keys::key_display_name(code);
            assert!(!name.contains("Key 0x"), "unnamed key 0x{code:02X} in picker list");
        }
    }
}
