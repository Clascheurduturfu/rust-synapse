//! SendInput wrappers with the RSYN `dwExtraInfo` markers (REMAP_ENGINE_DESIGN
//! §8.1, §8.3, §8.6).
//!
//! Two-tier reentry guard [VERIFIED in PoC]:
//! - `LLKHF_INJECTED` / `LLMHF_INJECTED` mark *any* synthetic input;
//! - `dwExtraInfo` magic `0x5253_594E` ("RSYN") distinguishes *our* echoes:
//!   `MARKER_PING` echoes are swallowed entirely by the hook, `MARKER_REMAP`
//!   echoes pass through untouched, `MARKER_PHYS` is a test-only escape hatch
//!   that makes injected input take the physical decision path (see report
//!   "test markers" — user mode cannot fabricate un-flagged input, so the
//!   remap pipeline is only drivable end-to-end this way).
//!
//! PoC-verified: SendInput from *within* the LL hook callback is safe and
//! fast (~25 µs); the injected event is processed on a later pump iteration.
//! Wheel/buttons/keys inject fine; `MOUSEEVENTF_MOVE` is broken on this
//! Windows build (§10) and is intentionally absent here.

use rsyn_core::config::MouseButton;
use rsyn_core::keys::{self, KeyCode};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    VIRTUAL_KEY,
};

/// Marker magic: "RSY" + marker id in the low byte. **32-bit by necessity**
/// [VERIFIED, build 26300]: `MSLLHOOKSTRUCT.dwExtraInfo` truncates the value
/// the keyboard hook preserves (64-bit `0x5253_594E_0000_00xx` arrives at the
/// mouse hook as bare `0x…xx`), so 64-bit markers never match on the mouse
/// path. 32-bit markers survive both hook structures. The design doc's
/// §8.1 64-bit constants are superseded by this encoding (flagged in report).
pub const MARKER_MAGIC: usize = 0x5253_5900;
/// Heartbeat echo — swallowed by the hook, invisible to the OS (§8.5).
pub const MARKER_PING: usize = 0x5253_5901;
/// Our remap/macro output — passes the hook untouched (never re-decided).
pub const MARKER_REMAP: usize = 0x5253_5902;
/// Test-only: injected input that should be *decided as if physical*.
pub const MARKER_PHYS: usize = 0x5253_5903;
/// Heartbeat ping key: F15 (dead key on real layouts; swallowed by our hook).
pub const PING_VK: u16 = 0x7E;

#[inline]
pub fn is_ours(extra_info: usize) -> bool {
    extra_info & 0xFFFF_FF00 == MARKER_MAGIC
}

#[inline]
pub fn marker_id(extra_info: usize) -> usize {
    extra_info & 0xFF
}

fn send(inputs: &[INPUT]) -> bool {
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32
    }
}

fn key_input(wvk: u16, wscan: u16, flags: u32, marker: usize) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(wvk),
                wScan: wscan,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: marker,
            },
        },
    }
}

fn mouse_input(dwflags: u32, mouse_data: u32, marker: usize) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS(dwflags),
                time: 0,
                dwExtraInfo: marker,
            },
        },
    }
}

/// Set-1 scancode injection: `KEYEVENTF_SCANCODE` (+ `KEYEVENTF_EXTENDEDKEY`
/// for E0 keys) — the game-friendly path (design §8.2).
pub fn send_key_scancode(make_code: u8, extended: bool, up: bool, marker: usize) -> bool {
    let mut flags = KEYEVENTF_SCANCODE.0;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY.0;
    }
    if up {
        flags |= KEYEVENTF_KEYUP.0;
    }
    send(&[key_input(0, make_code as u16, flags, marker)])
}

/// VK injection for keys without a usable Set-1 make code (Pause, media keys).
pub fn send_key_vk(vk: u16, up: bool, marker: usize) -> bool {
    let flags = if up { KEYEVENTF_KEYUP.0 } else { 0 };
    send(&[key_input(vk, 0, flags, marker)])
}

/// Inject a contract KeyCode with the best strategy: consumer/media keys via
/// VK, standard keys via scancode, Pause via VK, unknown codes via VK
/// fallback, otherwise fail.
pub fn send_keycode(code: KeyCode, up: bool, marker: usize) -> bool {
    if keys::is_consumer(code) {
        let Some(vk) = crate::keys_map::consumer_usage_to_vk(keys::consumer_usage(code)) else {
            return false;
        };
        return send_key_vk(vk, up, marker);
    }
    if code == keys::KEY_PAUSE {
        return send_key_vk(0x13, up, marker); // VK_PAUSE
    }
    if let Some((sc, ext)) = crate::keys_map::hid_to_set1(code) {
        return send_key_scancode(sc, ext, up, marker);
    }
    if let Some(vk) = crate::keys_map::hid_to_vk(code) {
        return send_key_vk(vk, up, marker);
    }
    false
}

fn button_flags(button: MouseButton, down: bool) -> (u32, u32) {
    match (button, down) {
        (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN.0, 0),
        (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP.0, 0),
        (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN.0, 0),
        (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP.0, 0),
        (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN.0, 0),
        (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP.0, 0),
        (MouseButton::X1, true) => (MOUSEEVENTF_XDOWN.0, 1),
        (MouseButton::X1, false) => (MOUSEEVENTF_XUP.0, 1),
        (MouseButton::X2, true) => (MOUSEEVENTF_XDOWN.0, 2),
        (MouseButton::X2, false) => (MOUSEEVENTF_XUP.0, 2),
        // wheel triggers are momentary — injected through wheel functions
        _ => (0, 0),
    }
}

/// Button injection. `MOUSEEVENTF_XDOWN/XUP` carry the X index in
/// `mouseData` (design §8.3 — must be mouseData, not flags).
pub fn send_button(button: MouseButton, down: bool, marker: usize) -> bool {
    let (flags, data) = button_flags(button, down);
    if flags == 0 {
        return false;
    }
    send(&[mouse_input(flags, data, marker)])
}

/// Wheel notch injection (`MOUSEEVENTF_WHEEL`, ±`WHEEL_DELTA` per notch).
/// PoC-verified round trip [§12.4].
pub fn send_wheel(notches: i16, marker: usize) -> bool {
    if notches == 0 {
        return false;
    }
    let delta = (notches as i32) * 120; // WHEEL_DELTA
    send(&[mouse_input(MOUSEEVENTF_WHEEL.0, delta as u32, marker)])
}

/// Tilt injection (`MOUSEEVENTF_HWHEEL`, positive = right).
pub fn send_tilt(notches: i16, marker: usize) -> bool {
    if notches == 0 {
        return false;
    }
    let delta = (notches as i32) * 120;
    send(&[mouse_input(MOUSEEVENTF_HWHEEL.0, delta as u32, marker)])
}

/// Heartbeat ping: F15 down+up with `MARKER_PING`. The hook swallows these
/// (return 1) and stamps `last_ping_us`; suppressed events produce no raw
/// input and reach no application [VERIFIED §12.2].
pub fn ping() -> bool {
    let down = key_input(PING_VK, 0x66, 0, MARKER_PING); // VK_F15 (0x7E), Set-1 sc 0x66
    let up = key_input(PING_VK, 0x66, KEYEVENTF_KEYUP.0, MARKER_PING);
    send(&[down, up])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_encoding() {
        assert!(is_ours(MARKER_PING));
        assert!(is_ours(MARKER_REMAP));
        assert!(is_ours(MARKER_PHYS));
        // survives 64→32 truncation (the mouse hook quirk)
        assert!(is_ours(MARKER_REMAP as u32 as usize));
        assert_eq!(marker_id(MARKER_REMAP as u32 as usize), 2);
        assert!(!is_ours(0));
        assert!(!is_ours(0x1234_5678_9ABC_DEF0));
        assert!(!is_ours(0xeac6_03d0)); // other apps' extra info
        assert_eq!(marker_id(MARKER_PING), 1);
        assert_eq!(marker_id(MARKER_REMAP), 2);
        assert_eq!(marker_id(MARKER_PHYS), 3);
    }
}
