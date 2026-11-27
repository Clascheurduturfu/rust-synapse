//! Normalized key codes shared by the remap engine (scancode mapping) and the
//! GUI (key grids, display names).
//!
//! ## Encoding (stable — do NOT change)
//! - HID Keyboard/Keypad page (0x01) usages used verbatim: `0x00–0xFF`.
//! - HID Consumer page (0x0C) usages encoded as `0x1000 | usage`.
//! - Engine-defined aliases start at `0x2000` (document before use).
//!
//! Scancode → KeyCode mapping tables (Windows Set 1 incl. extended keys) are
//! implemented in `rsyn-input`; this module is the shared vocabulary.

pub type KeyCode = u16;

pub const CONSUMER_BASE: KeyCode = 0x1000;

#[inline]
pub const fn consumer(usage: u16) -> KeyCode {
    CONSUMER_BASE | usage
}
#[inline]
pub const fn is_consumer(code: KeyCode) -> bool {
    code & CONSUMER_BASE != 0
}
#[inline]
pub const fn consumer_usage(code: KeyCode) -> u16 {
    code & 0x0FFF
}

// --- Keyboard page 0x01 (HID usage ids) ---
pub const KEY_A: KeyCode = 0x04;
pub const KEY_B: KeyCode = 0x05;
pub const KEY_C: KeyCode = 0x06;
pub const KEY_D: KeyCode = 0x07;
pub const KEY_E: KeyCode = 0x08;
pub const KEY_F: KeyCode = 0x09;
pub const KEY_G: KeyCode = 0x0A;
pub const KEY_H: KeyCode = 0x0B;
pub const KEY_I: KeyCode = 0x0C;
pub const KEY_J: KeyCode = 0x0D;
pub const KEY_K: KeyCode = 0x0E;
pub const KEY_L: KeyCode = 0x0F;
pub const KEY_M: KeyCode = 0x10;
pub const KEY_N: KeyCode = 0x11;
pub const KEY_O: KeyCode = 0x12;
pub const KEY_P: KeyCode = 0x13;
pub const KEY_Q: KeyCode = 0x14;
pub const KEY_R: KeyCode = 0x15;
pub const KEY_S: KeyCode = 0x16;
pub const KEY_T: KeyCode = 0x17;
pub const KEY_U: KeyCode = 0x18;
pub const KEY_V: KeyCode = 0x19;
pub const KEY_W: KeyCode = 0x1A;
pub const KEY_X: KeyCode = 0x1B;
pub const KEY_Y: KeyCode = 0x1C;
pub const KEY_Z: KeyCode = 0x1D;
pub const KEY_1: KeyCode = 0x1E;
pub const KEY_2: KeyCode = 0x1F;
pub const KEY_3: KeyCode = 0x20;
pub const KEY_4: KeyCode = 0x21;
pub const KEY_5: KeyCode = 0x22;
pub const KEY_6: KeyCode = 0x23;
pub const KEY_7: KeyCode = 0x24;
pub const KEY_8: KeyCode = 0x25;
pub const KEY_9: KeyCode = 0x26;
pub const KEY_0: KeyCode = 0x27;
pub const KEY_ENTER: KeyCode = 0x28;
pub const KEY_ESC: KeyCode = 0x29;
pub const KEY_BACKSPACE: KeyCode = 0x2A;
pub const KEY_TAB: KeyCode = 0x2B;
pub const KEY_SPACE: KeyCode = 0x2C;
pub const KEY_MINUS: KeyCode = 0x2D;
pub const KEY_EQUAL: KeyCode = 0x2E;
pub const KEY_LBRACKET: KeyCode = 0x2F;
pub const KEY_RBRACKET: KeyCode = 0x30;
pub const KEY_BACKSLASH: KeyCode = 0x31;
pub const KEY_SEMICOLON: KeyCode = 0x33;
pub const KEY_APOSTROPHE: KeyCode = 0x34;
pub const KEY_GRAVE: KeyCode = 0x35;
pub const KEY_COMMA: KeyCode = 0x36;
pub const KEY_DOT: KeyCode = 0x37;
pub const KEY_SLASH: KeyCode = 0x38;
pub const KEY_CAPSLOCK: KeyCode = 0x39;
pub const KEY_F1: KeyCode = 0x3A;
pub const KEY_F2: KeyCode = 0x3B;
pub const KEY_F3: KeyCode = 0x3C;
pub const KEY_F4: KeyCode = 0x3D;
pub const KEY_F5: KeyCode = 0x3E;
pub const KEY_F6: KeyCode = 0x3F;
pub const KEY_F7: KeyCode = 0x40;
pub const KEY_F8: KeyCode = 0x41;
pub const KEY_F9: KeyCode = 0x42;
pub const KEY_F10: KeyCode = 0x43;
pub const KEY_F11: KeyCode = 0x44;
pub const KEY_F12: KeyCode = 0x45;
pub const KEY_PRINTSCREEN: KeyCode = 0x46;
pub const KEY_SCROLLLOCK: KeyCode = 0x47;
pub const KEY_PAUSE: KeyCode = 0x48;
pub const KEY_INSERT: KeyCode = 0x49;
pub const KEY_HOME: KeyCode = 0x4A;
pub const KEY_PAGEUP: KeyCode = 0x4B;
pub const KEY_DELETE: KeyCode = 0x4C;
pub const KEY_END: KeyCode = 0x4D;
pub const KEY_PAGEDOWN: KeyCode = 0x4E;
pub const KEY_RIGHT: KeyCode = 0x4F;
pub const KEY_LEFT: KeyCode = 0x50;
pub const KEY_DOWN: KeyCode = 0x51;
pub const KEY_UP: KeyCode = 0x52;
pub const KEY_NUMLOCK: KeyCode = 0x53;
pub const KEY_KP_SLASH: KeyCode = 0x54;
pub const KEY_KP_ASTERISK: KeyCode = 0x55;
pub const KEY_KP_MINUS: KeyCode = 0x56;
pub const KEY_KP_PLUS: KeyCode = 0x57;
pub const KEY_KP_ENTER: KeyCode = 0x58;
pub const KEY_KP_1: KeyCode = 0x59;
pub const KEY_KP_2: KeyCode = 0x5A;
pub const KEY_KP_3: KeyCode = 0x5B;
pub const KEY_KP_4: KeyCode = 0x5C;
pub const KEY_KP_5: KeyCode = 0x5D;
pub const KEY_KP_6: KeyCode = 0x5E;
pub const KEY_KP_7: KeyCode = 0x5F;
pub const KEY_KP_8: KeyCode = 0x60;
pub const KEY_KP_9: KeyCode = 0x61;
pub const KEY_KP_0: KeyCode = 0x62;
pub const KEY_KP_DOT: KeyCode = 0x63;
pub const KEY_APPLICATION: KeyCode = 0x65;
/// Keyboard Non-US Backslash and | (ISO 102nd key; Windows Set-1 0x56).
pub const KEY_NONUS_BACKSLASH: KeyCode = 0x64;
pub const KEY_KP_EQUAL: KeyCode = 0x67;
pub const KEY_F13: KeyCode = 0x68;
pub const KEY_F14: KeyCode = 0x69;
pub const KEY_F15: KeyCode = 0x6A;
pub const KEY_F16: KeyCode = 0x6B;
pub const KEY_F17: KeyCode = 0x6C;
pub const KEY_F18: KeyCode = 0x6D;
pub const KEY_F19: KeyCode = 0x6E;
pub const KEY_F20: KeyCode = 0x6F;
pub const KEY_F21: KeyCode = 0x70;
pub const KEY_F22: KeyCode = 0x71;
pub const KEY_F23: KeyCode = 0x72;
pub const KEY_F24: KeyCode = 0x73;
pub const KEY_LCTRL: KeyCode = 0xE0;
pub const KEY_LSHIFT: KeyCode = 0xE1;
pub const KEY_LALT: KeyCode = 0xE2;
pub const KEY_LGUI: KeyCode = 0xE3;
pub const KEY_RCTRL: KeyCode = 0xE4;
pub const KEY_RSHIFT: KeyCode = 0xE5;
pub const KEY_RALT: KeyCode = 0xE6;
pub const KEY_RGUI: KeyCode = 0xE7;

// --- Consumer page 0x0C (media keys) ---
// Values follow the USB HID Usage Tables consumer page (verified against the
// Linux kernel's faithful `hid-input.c` mapping during live integration):
//   0xB0 Play, 0xB1 Pause, 0xB2 Record, 0xB3 Fast Forward, 0xB4 Rewind,
//   0xB5 Scan Next Track, 0xB6 Scan Previous Track, 0xB7 Stop,
//   0xCD Play/Pause (combined), 0xE2 Mute, 0xE9 Vol+, 0xEA Vol-.
// FIX(input wave 2): the previous stub had Prev/Next swapped (B5/B6) and
// mapped PlayPause→Play(0xB0) / Stop→Pause(0xB1). Names are unchanged.
pub const CONSUMER_PLAY: KeyCode = consumer(0xB0);
pub const CONSUMER_PAUSE: KeyCode = consumer(0xB1);
/// Combined Play/Pause media key (what real keyboards and VK_MEDIA_PLAY_PAUSE
/// emit) — NOT usage 0xB0 (plain "Play").
pub const CONSUMER_PLAY_PAUSE: KeyCode = consumer(0xCD);
/// Stop — NOT usage 0xB1 (that is "Pause").
pub const CONSUMER_STOP: KeyCode = consumer(0xB7);
/// Scan Previous Track (0xB6, not 0xB5).
pub const CONSUMER_PREV: KeyCode = consumer(0xB6);
/// Scan Next Track (0xB5, not 0xB6).
pub const CONSUMER_NEXT: KeyCode = consumer(0xB5);
pub const CONSUMER_VOL_UP: KeyCode = consumer(0xE9);
pub const CONSUMER_VOL_DOWN: KeyCode = consumer(0xEA);
pub const CONSUMER_MUTE: KeyCode = consumer(0xE2);

/// Human display name for a key code (used by the GUI key grid).
pub fn key_display_name(code: KeyCode) -> String {
    if is_consumer(code) {
        return match code {
            CONSUMER_PLAY_PAUSE => "Play/Pause".into(),
            CONSUMER_STOP => "Stop".into(),
            CONSUMER_PREV => "Prev Track".into(),
            CONSUMER_NEXT => "Next Track".into(),
            CONSUMER_VOL_UP => "Vol +".into(),
            CONSUMER_VOL_DOWN => "Vol -".into(),
            CONSUMER_MUTE => "Mute".into(),
            CONSUMER_PLAY => "Play".into(),
            CONSUMER_PAUSE => "Pause".into(),
            _ => format!("Consumer 0x{:03X}", consumer_usage(code)),
        };
    }
    let s: String = match code {
        KEY_A => "A".into(),
        KEY_B => "B".into(),
        KEY_C => "C".into(),
        KEY_D => "D".into(),
        KEY_E => "E".into(),
        KEY_F => "F".into(),
        KEY_G => "G".into(),
        KEY_H => "H".into(),
        KEY_I => "I".into(),
        KEY_J => "J".into(),
        KEY_K => "K".into(),
        KEY_L => "L".into(),
        KEY_M => "M".into(),
        KEY_N => "N".into(),
        KEY_O => "O".into(),
        KEY_P => "P".into(),
        KEY_Q => "Q".into(),
        KEY_R => "R".into(),
        KEY_S => "S".into(),
        KEY_T => "T".into(),
        KEY_U => "U".into(),
        KEY_V => "V".into(),
        KEY_W => "W".into(),
        KEY_X => "X".into(),
        KEY_Y => "Y".into(),
        KEY_Z => "Z".into(),
        KEY_1 => "1".into(),
        KEY_2 => "2".into(),
        KEY_3 => "3".into(),
        KEY_4 => "4".into(),
        KEY_5 => "5".into(),
        KEY_6 => "6".into(),
        KEY_7 => "7".into(),
        KEY_8 => "8".into(),
        KEY_9 => "9".into(),
        KEY_0 => "0".into(),
        KEY_ENTER => "Enter".into(),
        KEY_ESC => "Esc".into(),
        KEY_BACKSPACE => "Backspace".into(),
        KEY_TAB => "Tab".into(),
        KEY_SPACE => "Space".into(),
        KEY_MINUS => "-".into(),
        KEY_EQUAL => "=".into(),
        KEY_LBRACKET => "[".into(),
        KEY_RBRACKET => "]".into(),
        KEY_BACKSLASH => "\\".into(),
        KEY_SEMICOLON => ";".into(),
        KEY_APOSTROPHE => "'".into(),
        KEY_GRAVE => "`".into(),
        KEY_COMMA => ",".into(),
        KEY_DOT => ".".into(),
        KEY_SLASH => "/".into(),
        KEY_CAPSLOCK => "Caps Lock".into(),
        KEY_PRINTSCREEN => "Print Screen".into(),
        KEY_SCROLLLOCK => "Scroll Lock".into(),
        KEY_PAUSE => "Pause".into(),
        KEY_INSERT => "Insert".into(),
        KEY_HOME => "Home".into(),
        KEY_PAGEUP => "Page Up".into(),
        KEY_DELETE => "Delete".into(),
        KEY_END => "End".into(),
        KEY_PAGEDOWN => "Page Down".into(),
        KEY_NUMLOCK => "Num Lock".into(),
        KEY_KP_SLASH => "Num /".into(),
        KEY_KP_ASTERISK => "Num *".into(),
        KEY_KP_MINUS => "Num -".into(),
        KEY_KP_PLUS => "Num +".into(),
        KEY_KP_ENTER => "Num Enter".into(),
        KEY_KP_DOT => "Num .".into(),
        KEY_KP_0 => "Num 0".into(),
        KEY_KP_1 => "Num 1".into(),
        KEY_KP_2 => "Num 2".into(),
        KEY_KP_3 => "Num 3".into(),
        KEY_KP_4 => "Num 4".into(),
        KEY_KP_5 => "Num 5".into(),
        KEY_KP_6 => "Num 6".into(),
        KEY_KP_7 => "Num 7".into(),
        KEY_KP_8 => "Num 8".into(),
        KEY_KP_9 => "Num 9".into(),
        KEY_APPLICATION => "Menu".into(),
        KEY_NONUS_BACKSLASH => "Non-US \\".into(),
        KEY_KP_EQUAL => "Num =".into(),
        KEY_LCTRL => "Left Ctrl".into(),
        KEY_LSHIFT => "Left Shift".into(),
        KEY_LALT => "Left Alt".into(),
        KEY_LGUI => "Left Win".into(),
        KEY_RCTRL => "Right Ctrl".into(),
        KEY_RSHIFT => "Right Shift".into(),
        KEY_RALT => "Right Alt".into(),
        KEY_RGUI => "Right Win".into(),
        c if (KEY_F1..=KEY_F12).contains(&c) => format!("F{}", c - KEY_F1 + 1),
        c if (KEY_F13..=KEY_F24).contains(&c) => format!("F{}", c - KEY_F13 + 13),
        // FIX(input wave 2): the old `(KEY_UP..=KEY_DOWN)` range was empty
        // (0x52..=0x51) so arrow keys fell through to "Key 0xNN".
        KEY_RIGHT => "Right".into(),
        KEY_LEFT => "Left".into(),
        KEY_DOWN => "Down".into(),
        KEY_UP => "Up".into(),
        _ => format!("Key 0x{:02X}", code),
    };
    s
}

/// Razer firmware key ID (`kF`, Synapse module 35922 / `SYNAPSE_REA_FINDINGS.md` §9.3)
/// <-> USB HID Keyboard/Keypad usage (`KeyCode`).
const RAZER_FW_KEY_MAP: &[(u8, KeyCode)] = &[
    (1, KEY_GRAVE),
    (2, KEY_1),
    (3, KEY_2),
    (4, KEY_3),
    (5, KEY_4),
    (6, KEY_5),
    (7, KEY_6),
    (8, KEY_7),
    (9, KEY_8),
    (10, KEY_9),
    (11, KEY_0),
    (12, KEY_MINUS),
    (13, KEY_EQUAL),
    (15, KEY_BACKSPACE),
    (16, KEY_TAB),
    (17, KEY_Q),
    (18, KEY_W),
    (19, KEY_E),
    (20, KEY_R),
    (21, KEY_T),
    (22, KEY_Y),
    (23, KEY_U),
    (24, KEY_I),
    (25, KEY_O),
    (26, KEY_P),
    (27, KEY_LBRACKET),
    (28, KEY_RBRACKET),
    (29, KEY_BACKSLASH),
    (30, KEY_CAPSLOCK),
    (31, KEY_A),
    (32, KEY_S),
    (33, KEY_D),
    (34, KEY_F),
    (35, KEY_G),
    (36, KEY_H),
    (37, KEY_J),
    (38, KEY_K),
    (39, KEY_L),
    (40, KEY_SEMICOLON),
    (41, KEY_APOSTROPHE),
    (43, KEY_ENTER),
    (44, KEY_LSHIFT),
    (45, KEY_NONUS_BACKSLASH),
    (46, KEY_Z),
    (47, KEY_X),
    (48, KEY_C),
    (49, KEY_V),
    (50, KEY_B),
    (51, KEY_N),
    (52, KEY_M),
    (53, KEY_COMMA),
    (54, KEY_DOT),
    (55, KEY_SLASH),
    (57, KEY_RSHIFT),
    (58, KEY_LCTRL),
    (59, KEY_RGUI),
    (60, KEY_LALT),
    (61, KEY_SPACE),
    (62, KEY_RALT),
    (64, KEY_RCTRL),
    (75, KEY_INSERT),
    (76, KEY_DELETE),
    (79, KEY_LEFT),
    (80, KEY_HOME),
    (81, KEY_END),
    (83, KEY_UP),
    (84, KEY_DOWN),
    (85, KEY_PAGEUP),
    (86, KEY_PAGEDOWN),
    (89, KEY_RIGHT),
    (90, KEY_NUMLOCK),
    (91, KEY_KP_7),
    (92, KEY_KP_4),
    (93, KEY_KP_1),
    (95, KEY_KP_SLASH),
    (96, KEY_KP_8),
    (97, KEY_KP_5),
    (98, KEY_KP_2),
    (99, KEY_KP_0),
    (100, KEY_KP_ASTERISK),
    (101, KEY_KP_9),
    (102, KEY_KP_6),
    (103, KEY_KP_3),
    (104, KEY_KP_DOT),
    (105, KEY_KP_MINUS),
    (106, KEY_KP_PLUS),
    (107, KEY_KP_EQUAL),
    (108, KEY_KP_ENTER),
    (110, KEY_ESC),
    (112, KEY_F1),
    (113, KEY_F2),
    (114, KEY_F3),
    (115, KEY_F4),
    (116, KEY_F5),
    (117, KEY_F6),
    (118, KEY_F7),
    (119, KEY_F8),
    (120, KEY_F9),
    (121, KEY_F10),
    (122, KEY_F11),
    (123, KEY_F12),
    (124, KEY_PRINTSCREEN),
    (125, KEY_SCROLLLOCK),
    (126, KEY_PAUSE),
    (127, KEY_LGUI),
    (129, KEY_APPLICATION),
];

/// Map a Razer firmware key ID (`kF`) to our normalized HID `KeyCode`.
pub fn razer_fw_id_to_key(fw_id: u8) -> Option<KeyCode> {
    RAZER_FW_KEY_MAP
        .iter()
        .find(|(id, _)| *id == fw_id)
        .map(|(_, k)| *k)
}

/// Map a normalized HID `KeyCode` to its Razer firmware key ID (`kF`).
pub fn key_to_razer_fw_id(key: KeyCode) -> Option<u8> {
    RAZER_FW_KEY_MAP
        .iter()
        .find(|(_, k)| *k == key)
        .map(|(id, _)| *id)
}

/// Factory default `DeviceAction` for a Razer firmware key ID (`kF`).
/// Modifier keys emit `[modifier_bit, 0]` (`fnId 2`, verified live for RCtrl
/// `fw_id 64` → `[16, 0]`); regular keys emit `[0, hid_usage]`.
pub fn default_key_action(fw_id: u8) -> Option<crate::protocol::DeviceAction> {
    let key = razer_fw_id_to_key(fw_id)?;
    let mod_mask = crate::protocol::DeviceAction::modifier_mask(&[key]);
    if mod_mask != 0 {
        Some(crate::protocol::DeviceAction::KeyCode {
            modifiers: mod_mask,
            key: 0,
        })
    } else {
        Some(crate::protocol::DeviceAction::KeyCode { modifiers: 0, key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_roundtrip() {
        assert!(is_consumer(CONSUMER_MUTE));
        assert!(!is_consumer(KEY_A));
        assert_eq!(consumer_usage(CONSUMER_NEXT), 0xB5);
    }

    #[test]
    fn display_names() {
        assert_eq!(key_display_name(KEY_A), "A");
        assert_eq!(key_display_name(KEY_F13), "F13");
        assert_eq!(key_display_name(CONSUMER_VOL_UP), "Vol +");
    }

    // FIX(input wave 2) regression tests — consumer values per USB HUT:
    #[test]
    fn consumer_usages_match_usb_hut() {
        // Scan Next Track = 0xB5, Scan Previous Track = 0xB6 (were swapped)
        assert_eq!(CONSUMER_NEXT, consumer(0x0B5));
        assert_eq!(CONSUMER_PREV, consumer(0x0B6));
        // Stop = 0xB7 (was 0xB1 = Pause); combined Play/Pause = 0xCD (was 0xB0 = Play)
        assert_eq!(CONSUMER_STOP, consumer(0x0B7));
        assert_eq!(CONSUMER_PLAY_PAUSE, consumer(0x0CD));
        assert_eq!(CONSUMER_PLAY, consumer(0x0B0));
        assert_eq!(CONSUMER_PAUSE, consumer(0x0B1));
        // unchanged, verified standard
        assert_eq!(CONSUMER_MUTE, consumer(0x0E2));
        assert_eq!(CONSUMER_VOL_UP, consumer(0x0E9));
        assert_eq!(CONSUMER_VOL_DOWN, consumer(0x0EA));
    }

    // FIX(input wave 2) regression test — the old (KEY_UP..=KEY_DOWN) range
    // was empty (0x52..=0x51) so arrows rendered as "Key 0xNN":
    #[test]
    fn arrow_display_names() {
        assert_eq!(key_display_name(KEY_UP), "Up");
        assert_eq!(key_display_name(KEY_DOWN), "Down");
        assert_eq!(key_display_name(KEY_LEFT), "Left");
        assert_eq!(key_display_name(KEY_RIGHT), "Right");
        assert_eq!(key_display_name(KEY_NONUS_BACKSLASH), "Non-US \\");
        assert_eq!(key_display_name(KEY_ENTER), "Enter");
        assert_eq!(key_display_name(KEY_KP_ENTER), "Num Enter");
    }

    #[test]
    fn media_key_enum_maps_to_fixed_constants() {
        // MediaKey::key_code() rides the corrected consumer constants
        assert_eq!(crate::config::MediaKey::Next.key_code(), CONSUMER_NEXT);
        assert_eq!(crate::config::MediaKey::Prev.key_code(), CONSUMER_PREV);
        assert_eq!(crate::config::MediaKey::Stop.key_code(), CONSUMER_STOP);
        assert_eq!(crate::config::MediaKey::PlayPause.key_code(), CONSUMER_PLAY_PAUSE);
    }

    #[test]
    fn razer_fw_id_mapping_roundtrips() {
        use crate::protocol::DeviceAction;
        assert_eq!(razer_fw_id_to_key(17), Some(KEY_Q));
        assert_eq!(key_to_razer_fw_id(KEY_Q), Some(17));
        assert_eq!(razer_fw_id_to_key(52), Some(KEY_M));
        assert_eq!(key_to_razer_fw_id(KEY_SEMICOLON), Some(40));
        // Modifier default: RCtrl (fwID 64) → mask 0x10, key 0 (verified live)
        assert_eq!(
            default_key_action(64),
            Some(DeviceAction::KeyCode { modifiers: 0x10, key: 0 })
        );
        // Regular key default: Q (fwID 17) → mask 0, KEY_Q
        assert_eq!(
            default_key_action(17),
            Some(DeviceAction::KeyCode { modifiers: 0, key: KEY_Q })
        );
    }
}
