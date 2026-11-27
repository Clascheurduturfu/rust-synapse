//! Windows Set-1 scancode ↔ `rsyn-core::keys` KeyCode tables + VK helpers.
//!
//! Per `docs/REMAP_ENGINE_DESIGN.md` §8.2 ("Decide on scancode, inject with
//! both") and the keys.rs doc comment, these tables live in `rsyn-input`:
//!
//! - forward: `(Set-1 make code, extended)` → KeyCode (HID or `0x1000|consumer`)
//! - reverse: KeyCode → `(make code, extended)` for building `MappingTable`
//!   trigger identities
//! - consumer (media) usages → Set-1 E0 codes and → VK codes for injection
//!
//! Verified against the OS by live tests (`tests/live.rs`): injected
//! `VK_MEDIA_*` / F13–F16 events report the scancodes this table predicts.
//!
//! Media/AL usage values follow the USB HID Usage Tables consumer page
//! (verified via the Linux kernel's faithful mapping in `hid-input.c`):
//! Scan Next Track = 0xB5, Scan Previous Track = 0xB6, Stop = 0xB7,
//! Play/Pause = 0xCD, Mute = 0xE2, Vol+ = 0xE9, Vol- = 0xEA.

use crate::engine::{KeyId, PAUSE_MAKE_CODE};
use rsyn_core::keys::{self, KeyCode};
use std::collections::HashMap;
use std::sync::OnceLock;

/// `(make code, extended, KeyCode)` — Windows Set 1 → rsyn-core KeyCode.
/// Pause (E1 1D 45) is NOT in this table: it is handled by the
/// `PAUSE_MAKE_CODE` sentinel (`keycode_to_keyid` / `keyid_to_keycode`).
static SET1_TABLE: &[(u8, bool, u16)] = &[
    // typematic block
    (0x01, false, keys::KEY_ESC),
    (0x02, false, keys::KEY_1),
    (0x03, false, keys::KEY_2),
    (0x04, false, keys::KEY_3),
    (0x05, false, keys::KEY_4),
    (0x06, false, keys::KEY_5),
    (0x07, false, keys::KEY_6),
    (0x08, false, keys::KEY_7),
    (0x09, false, keys::KEY_8),
    (0x0A, false, keys::KEY_9),
    (0x0B, false, keys::KEY_0),
    (0x0C, false, keys::KEY_MINUS),
    (0x0D, false, keys::KEY_EQUAL),
    (0x0E, false, keys::KEY_BACKSPACE),
    (0x0F, false, keys::KEY_TAB),
    (0x10, false, keys::KEY_Q),
    (0x11, false, keys::KEY_W),
    (0x12, false, keys::KEY_E),
    (0x13, false, keys::KEY_R),
    (0x14, false, keys::KEY_T),
    (0x15, false, keys::KEY_Y),
    (0x16, false, keys::KEY_U),
    (0x17, false, keys::KEY_I),
    (0x18, false, keys::KEY_O),
    (0x19, false, keys::KEY_P),
    (0x1A, false, keys::KEY_LBRACKET),
    (0x1B, false, keys::KEY_RBRACKET),
    (0x1C, false, keys::KEY_ENTER),
    (0x1D, false, keys::KEY_LCTRL),
    (0x1E, false, keys::KEY_A),
    (0x1F, false, keys::KEY_S),
    (0x20, false, keys::KEY_D),
    (0x21, false, keys::KEY_F),
    (0x22, false, keys::KEY_G),
    (0x23, false, keys::KEY_H),
    (0x24, false, keys::KEY_J),
    (0x25, false, keys::KEY_K),
    (0x26, false, keys::KEY_L),
    (0x27, false, keys::KEY_SEMICOLON),
    (0x28, false, keys::KEY_APOSTROPHE),
    (0x29, false, keys::KEY_GRAVE),
    (0x2A, false, keys::KEY_LSHIFT),
    (0x2B, false, keys::KEY_BACKSLASH),
    (0x2C, false, keys::KEY_Z),
    (0x2D, false, keys::KEY_X),
    (0x2E, false, keys::KEY_C),
    (0x2F, false, keys::KEY_V),
    (0x30, false, keys::KEY_B),
    (0x31, false, keys::KEY_N),
    (0x32, false, keys::KEY_M),
    (0x33, false, keys::KEY_COMMA),
    (0x34, false, keys::KEY_DOT),
    (0x35, false, keys::KEY_SLASH),
    (0x36, false, keys::KEY_RSHIFT),
    (0x37, false, keys::KEY_KP_ASTERISK),
    (0x38, false, keys::KEY_LALT),
    (0x39, false, keys::KEY_SPACE),
    (0x3A, false, keys::KEY_CAPSLOCK),
    (0x3B, false, keys::KEY_F1),
    (0x3C, false, keys::KEY_F2),
    (0x3D, false, keys::KEY_F3),
    (0x3E, false, keys::KEY_F4),
    (0x3F, false, keys::KEY_F5),
    (0x40, false, keys::KEY_F6),
    (0x41, false, keys::KEY_F7),
    (0x42, false, keys::KEY_F8),
    (0x43, false, keys::KEY_F9),
    (0x44, false, keys::KEY_F10),
    (0x45, false, keys::KEY_NUMLOCK),
    (0x46, false, keys::KEY_SCROLLLOCK),
    // numpad
    (0x47, false, keys::KEY_KP_7),
    (0x48, false, keys::KEY_KP_8),
    (0x49, false, keys::KEY_KP_9),
    (0x4A, false, keys::KEY_KP_MINUS),
    (0x4B, false, keys::KEY_KP_4),
    (0x4C, false, keys::KEY_KP_5),
    (0x4D, false, keys::KEY_KP_6),
    (0x4E, false, keys::KEY_KP_PLUS),
    (0x4F, false, keys::KEY_KP_1),
    (0x50, false, keys::KEY_KP_2),
    (0x51, false, keys::KEY_KP_3),
    (0x52, false, keys::KEY_KP_0),
    (0x53, false, keys::KEY_KP_DOT),
    // OEM / extended F-keys (Set 1 0x56-0x58, 0x64-0x6E, 0x76)
    (0x56, false, keys::KEY_NONUS_BACKSLASH),
    (0x57, false, keys::KEY_F11),
    (0x58, false, keys::KEY_F12),
    (0x64, false, keys::KEY_F13),
    (0x65, false, keys::KEY_F14),
    (0x66, false, keys::KEY_F15),
    (0x67, false, keys::KEY_F16),
    (0x68, false, keys::KEY_F17),
    (0x69, false, keys::KEY_F18),
    (0x6A, false, keys::KEY_F19),
    (0x6B, false, keys::KEY_F20),
    (0x6C, false, keys::KEY_F21),
    (0x6D, false, keys::KEY_F22),
    (0x6E, false, keys::KEY_F23),
    (0x76, false, keys::KEY_F24),
    // extended (E0) cluster — distinguishing L/R + numpad vs row
    (0x1C, true, keys::KEY_KP_ENTER),
    (0x1D, true, keys::KEY_RCTRL),
    (0x35, true, keys::KEY_KP_SLASH),
    (0x37, true, keys::KEY_PRINTSCREEN),
    (0x38, true, keys::KEY_RALT),
    (0x47, true, keys::KEY_HOME),
    (0x48, true, keys::KEY_UP),
    (0x49, true, keys::KEY_PAGEUP),
    (0x4B, true, keys::KEY_LEFT),
    (0x4D, true, keys::KEY_RIGHT),
    (0x4F, true, keys::KEY_END),
    (0x50, true, keys::KEY_DOWN),
    (0x51, true, keys::KEY_PAGEDOWN),
    (0x52, true, keys::KEY_INSERT),
    (0x53, true, keys::KEY_DELETE),
    (0x5B, true, keys::KEY_LGUI),
    (0x5C, true, keys::KEY_RGUI),
    (0x5D, true, keys::KEY_APPLICATION),
    // extended (E0) multimedia / browser / power keys → consumer page.
    // Scancodes per the Microsoft keyboard scan-code specification.
    (0x10, true, keys::CONSUMER_PREV),          // E0,10 Previous Track
    (0x19, true, keys::CONSUMER_NEXT),          // E0,19 Next Track
    (0x20, true, keys::CONSUMER_MUTE),          // E0,20 Mute
    (0x21, true, keys::consumer(0x192)),        // E0,21 Calculator (AL_Calculator)
    (0x22, true, keys::CONSUMER_PLAY_PAUSE),    // E0,22 Play/Pause (0xCD)
    (0x24, true, keys::CONSUMER_STOP),          // E0,24 Stop (0xB7)
    (0x2E, true, keys::CONSUMER_VOL_DOWN),      // E0,2E Volume Down
    (0x30, true, keys::CONSUMER_VOL_UP),        // E0,30 Volume Up
    (0x32, true, keys::consumer(0x196)),        // E0,32 Web home (AL_WWW)
    (0x5E, true, keys::consumer(0x081)),        // E0,5E Power (System Power Down)
    (0x5F, true, keys::consumer(0x082)),        // E0,5F Sleep (System Sleep)
    (0x63, true, keys::consumer(0x083)),        // E0,63 Wake (System Wake Up)
    (0x65, true, keys::consumer(0x221)),        // E0,65 Browser Search
    (0x66, true, keys::consumer(0x22A)),        // E0,66 Browser Favorites
    (0x67, true, keys::consumer(0x227)),        // E0,67 Browser Refresh
    (0x68, true, keys::consumer(0x226)),        // E0,68 Browser Stop
    (0x69, true, keys::consumer(0x225)),        // E0,69 Browser Forward
    (0x6A, true, keys::consumer(0x224)),        // E0,6A Browser Back
    (0x6C, true, keys::consumer(0x18A)),        // E0,6C Mail (AL_Email)
];

fn reverse_map() -> &'static HashMap<u16, (u8, bool)> {
    static REVERSE: OnceLock<HashMap<u16, (u8, bool)>> = OnceLock::new();
    REVERSE.get_or_init(|| {
        let mut m = HashMap::with_capacity(SET1_TABLE.len());
        for &(_, _ext, hid) in SET1_TABLE {
            // Media/consumer targets have no Set-1 reverse entry need — they
            // are handled by `consumer_usage_to_set1`; keyboard-page targets
            // must be unique.
            if keys::is_consumer(hid) {
                continue;
            }
            m.insert(hid, hid_to_set1_from_table(hid));
        }
        m
    })
}

fn hid_to_set1_from_table(hid: u16) -> (u8, bool) {
    for &(sc, ext, h) in SET1_TABLE {
        if h == hid && !keys::is_consumer(h) {
            return (sc, ext);
        }
    }
    unreachable!("reverse_map only built from keyboard-page targets")
}

/// Set-1 make code (+E0) → KeyCode (HID keyboard page or consumer encoding).
pub fn set1_to_hid(make_code: u8, extended: bool) -> Option<u16> {
    SET1_TABLE
        .iter()
        .find(|&&(sc, ext, _)| sc == make_code && ext == extended)
        .map(|&(_, _, hid)| hid)
}

/// KeyCode (keyboard page) → `(make code, extended)`.
pub fn hid_to_set1(code: KeyCode) -> Option<(u8, bool)> {
    reverse_map().get(&code).copied()
}

/// Consumer (media) usage → `(make code, extended)` — the E0 multimedia codes.
pub fn consumer_usage_to_set1(usage: u16) -> Option<(u8, bool)> {
    const MEDIA: &[(u16, u8, bool)] = &[
        (0x0CD, 0x22, true),  // Play/Pause → E0,22
        (0x0B7, 0x24, true),  // Stop → E0,24
        (0x0B5, 0x19, true),  // Scan Next Track → E0,19
        (0x0B6, 0x10, true),  // Scan Previous Track → E0,10
        (0x0E2, 0x20, true),  // Mute → E0,20
        (0x0E9, 0x30, true),  // Volume Up → E0,30
        (0x0EA, 0x2E, true),  // Volume Down → E0,2E
        (0x192, 0x21, true),  // AL Calculator
        (0x18A, 0x6C, true),  // AL Email
        (0x196, 0x32, true),  // AL WWW
        (0x221, 0x65, true),  // AC Search
        (0x22A, 0x66, true),  // AC Favorites
        (0x227, 0x67, true),  // AC Refresh
        (0x226, 0x68, true),  // AC Stop
        (0x225, 0x69, true),  // AC Forward
        (0x224, 0x6A, true),  // AC Back
        (0x081, 0x5E, true),  // System Power Down
        (0x082, 0x5F, true),  // System Sleep
        (0x083, 0x63, true),  // System Wake Up
    ];
    MEDIA
        .iter()
        .find(|&&(u, _, _)| u == usage)
        .map(|&(_, sc, ext)| (sc, ext))
}

/// Consumer (media) usage → Windows VK for injection ("media keys inject
/// cleanly as plain VKs", design §8.2).
pub fn consumer_usage_to_vk(usage: u16) -> Option<u16> {
    match usage {
        0x0CD => Some(0xB3), // VK_MEDIA_PLAY_PAUSE
        0x0B7 => Some(0xB2), // VK_MEDIA_STOP
        0x0B5 => Some(0xB0), // VK_MEDIA_NEXT_TRACK
        0x0B6 => Some(0xB1), // VK_MEDIA_PREV_TRACK
        0x0E2 => Some(0xAD), // VK_VOLUME_MUTE
        0x0E9 => Some(0xAF), // VK_VOLUME_UP
        0x0EA => Some(0xAE), // VK_VOLUME_DOWN
        _ => None,
    }
}

/// KeyCode → Windows virtual key, used as injection fallback for codes with
/// no Set-1 make code (Pause) and for media keys.
pub fn hid_to_vk(code: KeyCode) -> Option<u16> {
    if keys::is_consumer(code) {
        return consumer_usage_to_vk(keys::consumer_usage(code));
    }
    match code {
        // letters
        c @ 0x04..=0x1D => Some(0x41 + (c - 0x04)), // 'A'..
        // digits
        c @ 0x1E..=0x26 => Some(0x31 + (c - 0x1E)), // '1'..'9'
        0x27 => Some(0x30),                         // '0'
        // control keys
        0x28 => Some(0x0D),  // VK_RETURN
        0x29 => Some(0x1B),  // VK_ESCAPE
        0x2A => Some(0x08),  // VK_BACK
        0x2B => Some(0x09),  // VK_TAB
        0x2C => Some(0x20),  // VK_SPACE
        // OEM
        0x2D => Some(0xBD), // VK_OEM_MINUS
        0x2E => Some(0xBB), // VK_OEM_PLUS
        0x2F => Some(0xDB), // VK_OEM_4  [
        0x30 => Some(0xDD), // VK_OEM_6  ]
        0x31 => Some(0xDC), // VK_OEM_5  \
        0x33 => Some(0xBA), // VK_OEM_1  ;
        0x34 => Some(0xDE), // VK_OEM_7  '
        0x35 => Some(0xC0), // VK_OEM_3  `
        0x36 => Some(0xBC), // VK_OEM_COMMA
        0x37 => Some(0xBE), // VK_OEM_PERIOD
        0x38 => Some(0xBF), // VK_OEM_2  /
        0x39 => Some(0x14), // VK_CAPITAL
        // F1-F12 → 0x70..0x7B, F13-F24 → 0x7C..0x87
        c @ 0x3A..=0x45 => Some(0x70 + (c - 0x3A)),
        c @ 0x68..=0x73 => Some(0x7C + (c - 0x68)),
        // nav cluster
        0x46 => Some(0x2C), // VK_SNAPSHOT
        0x47 => Some(0x91), // VK_SCROLL
        0x48 => Some(0x13), // VK_PAUSE
        0x49 => Some(0x2D), // VK_INSERT
        0x4A => Some(0x24), // VK_HOME
        0x4B => Some(0x21), // VK_PRIOR
        0x4C => Some(0x2E), // VK_DELETE
        0x4D => Some(0x23), // VK_END
        0x4E => Some(0x22), // VK_NEXT
        0x4F => Some(0x27), // VK_RIGHT
        0x50 => Some(0x25), // VK_LEFT
        0x51 => Some(0x28), // VK_DOWN
        0x52 => Some(0x26), // VK_UP
        // numpad
        0x53 => Some(0x90), // VK_NUMLOCK
        0x54 => Some(0x6F), // VK_DIVIDE
        0x55 => Some(0x6A), // VK_MULTIPLY
        0x56 => Some(0x6D), // VK_SUBTRACT
        0x57 => Some(0x6B), // VK_ADD
        0x58 => Some(0x0D), // VK_RETURN (numpad enter)
        c @ 0x59..=0x61 => Some(0x61 + (c - 0x59)), // VK_NUMPAD1..9
        0x62 => Some(0x60), // VK_NUMPAD0
        0x63 => Some(0x6E), // VK_DECIMAL
        0x65 => Some(0x5D), // VK_APPS
        // modifiers
        0xE0 => Some(0xA2), // VK_LCONTROL
        0xE1 => Some(0xA0), // VK_LSHIFT
        0xE2 => Some(0xA4), // VK_LMENU
        0xE3 => Some(0x5B), // VK_LWIN
        0xE4 => Some(0xA3), // VK_RCONTROL
        0xE5 => Some(0xA1), // VK_RSHIFT
        0xE6 => Some(0xA5), // VK_RMENU
        0xE7 => Some(0x5C), // VK_RWIN
        _ => None,
    }
}

/// KeyCode (contract trigger) → engine `KeyId` (scancode-first identity).
///
/// Handles: keyboard page → Set-1 table, consumer page → E0 media codes,
/// Pause → `PAUSE_MAKE_CODE` sentinel. Returns `None` for codes the Set-1
/// pipeline can never observe (build_table reports those as problems).
pub fn keycode_to_keyid(code: KeyCode) -> Option<KeyId> {
    if code == keys::KEY_PAUSE {
        return Some(KeyId {
            make_code: PAUSE_MAKE_CODE,
            extended: false,
        });
    }
    if keys::is_consumer(code) {
        let (sc, ext) = consumer_usage_to_set1(keys::consumer_usage(code))?;
        return Some(KeyId {
            make_code: sc as u16,
            extended: ext,
        });
    }
    let (sc, ext) = hid_to_set1(code)?;
    Some(KeyId {
        make_code: sc as u16,
        extended: ext,
    })
}

/// Engine `KeyId` → KeyCode (for `InputObserved` and macro frames).
pub fn keyid_to_keycode(id: KeyId) -> Option<u16> {
    if id.make_code == PAUSE_MAKE_CODE {
        return Some(keys::KEY_PAUSE);
    }
    set1_to_hid(id.make_code as u8, id.extended)
}

/// KeyCode → replacement `KeyId` for FastPath actions. Pause is a valid
/// replacement (injected via VK by inject.rs), unmappable codes → None.
pub fn keycode_to_replacement(code: KeyCode) -> Option<KeyId> {
    keycode_to_keyid(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsyn_core::keys;

    #[test]
    fn letters_digits_roundtrip() {
        // HID A=0x04 ← Set1 0x1E; HID Z=0x1D ← Set1 0x2C
        assert_eq!(set1_to_hid(0x1E, false), Some(keys::KEY_A));
        assert_eq!(hid_to_set1(keys::KEY_A), Some((0x1E, false)));
        assert_eq!(set1_to_hid(0x2C, false), Some(keys::KEY_Z));
        assert_eq!(set1_to_hid(0x02, false), Some(keys::KEY_1));
        assert_eq!(set1_to_hid(0x0B, false), Some(keys::KEY_0));
    }

    #[test]
    fn extended_disambiguates_modifiers() {
        assert_eq!(set1_to_hid(0x1D, false), Some(keys::KEY_LCTRL));
        assert_eq!(set1_to_hid(0x1D, true), Some(keys::KEY_RCTRL));
        assert_eq!(set1_to_hid(0x38, false), Some(keys::KEY_LALT));
        assert_eq!(set1_to_hid(0x38, true), Some(keys::KEY_RALT));
        assert_eq!(set1_to_hid(0x5B, true), Some(keys::KEY_LGUI));
        assert_eq!(set1_to_hid(0x5C, true), Some(keys::KEY_RGUI));
    }

    #[test]
    fn extended_disambiguates_numpad_and_nav() {
        assert_eq!(set1_to_hid(0x47, false), Some(keys::KEY_KP_7));
        assert_eq!(set1_to_hid(0x47, true), Some(keys::KEY_HOME));
        assert_eq!(set1_to_hid(0x53, false), Some(keys::KEY_KP_DOT));
        assert_eq!(set1_to_hid(0x53, true), Some(keys::KEY_DELETE));
        assert_eq!(set1_to_hid(0x1C, false), Some(keys::KEY_ENTER));
        assert_eq!(set1_to_hid(0x1C, true), Some(keys::KEY_KP_ENTER));
        assert_eq!(set1_to_hid(0x35, false), Some(keys::KEY_SLASH));
        assert_eq!(set1_to_hid(0x35, true), Some(keys::KEY_KP_SLASH));
        assert_eq!(set1_to_hid(0x37, false), Some(keys::KEY_KP_ASTERISK));
        assert_eq!(set1_to_hid(0x37, true), Some(keys::KEY_PRINTSCREEN));
    }

    #[test]
    fn f_keys() {
        // Set-1: F1=0x3B, F11=0x57, F12=0x58, F13=0x64, F16=0x67, F24=0x76
        assert_eq!(set1_to_hid(0x3B, false), Some(keys::KEY_F1));
        assert_eq!(set1_to_hid(0x57, false), Some(keys::KEY_F11));
        assert_eq!(set1_to_hid(0x58, false), Some(keys::KEY_F12));
        assert_eq!(set1_to_hid(0x64, false), Some(keys::KEY_F13));
        assert_eq!(set1_to_hid(0x67, false), Some(keys::KEY_F16));
        assert_eq!(set1_to_hid(0x76, false), Some(keys::KEY_F24));
        assert_eq!(keyid_to_keycode(KeyId { make_code: 0x67, extended: false }), Some(keys::KEY_F16));
    }

    #[test]
    fn pause_sentinel() {
        let id = keycode_to_keyid(keys::KEY_PAUSE).unwrap();
        assert_eq!(id.make_code, PAUSE_MAKE_CODE);
        assert!(!id.extended);
        assert_eq!(keyid_to_keycode(id), Some(keys::KEY_PAUSE));
        // Pause must NOT collide with NumLock (both sc 0x45 non-extended)
        assert_eq!(set1_to_hid(0x45, false), Some(keys::KEY_NUMLOCK));
        assert_ne!(keycode_to_keyid(keys::KEY_PAUSE), keycode_to_keyid(keys::KEY_NUMLOCK));
    }

    #[test]
    fn media_codes_follow_usb_hut() {
        // USB HUT consumer page: Next=0xB5, Prev=0xB6, Stop=0xB7, Play/Pause=0xCD
        assert_eq!(keys::CONSUMER_NEXT, keys::consumer(0x0B5));
        assert_eq!(keys::CONSUMER_PREV, keys::consumer(0x0B6));
        assert_eq!(keys::CONSUMER_STOP, keys::consumer(0x0B7));
        assert_eq!(keys::CONSUMER_PLAY_PAUSE, keys::consumer(0x0CD));
        // triggers
        assert_eq!(
            keycode_to_keyid(keys::CONSUMER_NEXT),
            Some(KeyId { make_code: 0x19, extended: true })
        );
        assert_eq!(
            keycode_to_keyid(keys::CONSUMER_PREV),
            Some(KeyId { make_code: 0x10, extended: true })
        );
        assert_eq!(
            keycode_to_keyid(keys::CONSUMER_PLAY_PAUSE),
            Some(KeyId { make_code: 0x22, extended: true })
        );
        // forward: physical E0 media scancodes → consumer codes
        assert_eq!(set1_to_hid(0x19, true), Some(keys::CONSUMER_NEXT));
        assert_eq!(set1_to_hid(0x10, true), Some(keys::CONSUMER_PREV));
        assert_eq!(set1_to_hid(0x22, true), Some(keys::CONSUMER_PLAY_PAUSE));
        assert_eq!(set1_to_hid(0x24, true), Some(keys::CONSUMER_STOP));
        assert_eq!(set1_to_hid(0x20, true), Some(keys::CONSUMER_MUTE));
        assert_eq!(set1_to_hid(0x30, true), Some(keys::CONSUMER_VOL_UP));
        assert_eq!(set1_to_hid(0x2E, true), Some(keys::CONSUMER_VOL_DOWN));
        // injection VKs
        assert_eq!(consumer_usage_to_vk(0x0CD), Some(0xB3));
        assert_eq!(consumer_usage_to_vk(0x0B5), Some(0xB0));
        assert_eq!(consumer_usage_to_vk(0x0B6), Some(0xB1));
        assert_eq!(consumer_usage_to_vk(0x0B7), Some(0xB2));
        assert_eq!(consumer_usage_to_vk(0x0E2), Some(0xAD));
        assert_eq!(consumer_usage_to_vk(0x0E9), Some(0xAF));
        assert_eq!(consumer_usage_to_vk(0x0EA), Some(0xAE));
    }

    #[test]
    fn reverse_map_covers_all_keyboard_page_targets() {
        // every non-consumer target must reverse back to the same Set-1 code
        for &(sc, ext, hid) in SET1_TABLE {
            if keys::is_consumer(hid) {
                continue;
            }
            assert_eq!(hid_to_set1(hid), Some((sc, ext)), "hid 0x{hid:02X}");
        }
    }

    #[test]
    fn hid_to_vk_spot_checks() {
        assert_eq!(hid_to_vk(keys::KEY_A), Some(0x41));
        assert_eq!(hid_to_vk(keys::KEY_F16), Some(0x7F));
        assert_eq!(hid_to_vk(keys::KEY_F13), Some(0x7C));
        assert_eq!(hid_to_vk(keys::KEY_SPACE), Some(0x20));
        assert_eq!(hid_to_vk(keys::KEY_PAUSE), Some(0x13));
        assert_eq!(hid_to_vk(keys::KEY_RCTRL), Some(0xA3));
        assert_eq!(hid_to_vk(keys::consumer(0x9999)), None);
    }
}
