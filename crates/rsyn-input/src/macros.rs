//! Macro recorder state machine (REMAP_ENGINE_DESIGN §9) + playback helpers.
//!
//! Recording: armed via `Control::StartMacroRecord`; the **first physical
//! Down** after arming is captured as the macro's trigger and excluded from
//! frames; its re-press is a stop condition. Frames are contract
//! `MacroFrame { action, delay_ms }` with QPC-derived relative delays,
//! first frame = 0. Physical events arrive from the hook thread via
//! `Job::RecordEvent` while `shared.recording` is set.
//!
//! Stop conditions: trigger re-press, physical Esc, 60 s or 512 frames cap,
//! `Control::CancelMacroRecord`.

use crate::engine::{MouseId, Phase, TriggerId};
use rsyn_core::keys::{self, KeyCode};
use std::time::Duration;

pub const MAX_FRAMES: usize = 512;
pub const MAX_DURATION_US: u64 = 60_000_000;
/// per-frame delay clamp (safety against pathological deltas)
pub const MAX_FRAME_DELAY_MS: u32 = 5_000;

/// Set-1 scancode of Esc — the stop gesture (physical, any device).
pub const ESC_KEY_ID: TriggerId = TriggerId::Key(crate::engine::KeyId {
    make_code: 0x01,
    extended: false,
});

#[derive(Debug, Default)]
pub struct RecorderState {
    pub armed: bool,
    pub device: Option<rsyn_core::device::DeviceId>,
    /// captured trigger — excluded from frames; re-press stops
    trigger: Option<TriggerId>,
    pub frames: Vec<crate::MacroFrame>,
    last_t_us: u64,
    started_t_us: u64,
}

#[derive(Debug, PartialEq)]
pub enum FeedOutcome {
    /// event absorbed (frame added / trigger captured / excluded)
    Captured,
    /// recording finished with these frames
    Stopped(Vec<crate::MacroFrame>),
}

impl RecorderState {
    pub fn arm(&mut self, device: rsyn_core::device::DeviceId) {
        *self = Self {
            armed: true,
            device: Some(device),
            trigger: None,
            frames: Vec::new(),
            last_t_us: 0,
            started_t_us: 0,
        };
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    /// Feed one physical event (hook thread → executor). Returns frames when
    /// a stop condition fired.
    pub fn feed(&mut self, trigger_id: TriggerId, phase: Phase, t_us: u64) -> FeedOutcome {
        if !self.armed {
            return FeedOutcome::Captured;
        }

        // stop conditions (checked before frame capture)
        if let Some(trig) = self.trigger {
            if trigger_id == trig {
                // (a) trigger re-pressed → stop; its Up is excluded entirely
                if phase.is_down() {
                    return FeedOutcome::Stopped(self.finish());
                }
                return FeedOutcome::Captured;
            }
            // (b) physical Esc
            if trigger_id == ESC_KEY_ID && phase.is_down() {
                return FeedOutcome::Stopped(self.finish());
            }
        } else {
            // First physical event = the trigger being recorded; excluded.
            self.trigger = Some(trigger_id);
            self.started_t_us = t_us;
            self.last_t_us = t_us;
            return FeedOutcome::Captured;
        }

        // caps (c)
        if self.frames.len() >= MAX_FRAMES || t_us.saturating_sub(self.started_t_us) > MAX_DURATION_US {
            return FeedOutcome::Stopped(self.finish());
        }

        // (d) cancel handled by `cancel()` from Control::CancelMacroRecord

        let Some(action) = trigger_action(trigger_id, phase) else {
            return FeedOutcome::Captured; // unmappable code — skip
        };
        let delay_ms = if self.frames.is_empty() {
            0
        } else {
            ((t_us.saturating_sub(self.last_t_us) / 1000) as u32).min(MAX_FRAME_DELAY_MS)
        };
        self.last_t_us = t_us;
        self.frames.push(crate::MacroFrame { action, delay_ms });
        FeedOutcome::Captured
    }

    fn finish(&mut self) -> Vec<crate::MacroFrame> {
        self.armed = false;
        let mut frames = std::mem::take(&mut self.frames);
        if !frames.is_empty() {
            frames[0].delay_ms = 0; // first frame executes immediately (§9)
        }
        frames
    }

    /// Control::CancelMacroRecord — discard silently.
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    /// Deadline check between executor polls (a 60 s idle recording must
    /// still auto-stop).
    pub fn deadline_check(&mut self, now_us: u64) -> Option<Vec<crate::MacroFrame>> {
        if self.armed
            && self.trigger.is_some()
            && now_us.saturating_sub(self.started_t_us) > MAX_DURATION_US
        {
            return Some(self.finish());
        }
        None
    }

    /// The captured trigger (for diagnostics / GUI echo).
    pub fn captured_trigger(&self) -> Option<TriggerId> {
        self.trigger
    }
}

/// TriggerId+Phase → contract MacroAction. Wheel/tilt and unmappable keys are
/// skipped (v1 macros are key/button frames per §9).
pub fn trigger_action(trigger: TriggerId, phase: Phase) -> Option<crate::MacroAction> {
    use crate::MacroAction;
    match (trigger, phase) {
        (TriggerId::Key(k), Phase::Down) => {
            crate::keys_map::keyid_to_keycode(k).map(MacroAction::KeyDown)
        }
        (TriggerId::Key(k), Phase::Up) => {
            crate::keys_map::keyid_to_keycode(k).map(MacroAction::KeyUp)
        }
        (TriggerId::Mouse(m), Phase::Down) => match m {
            MouseId::Wheel(_) | MouseId::Tilt(_) => None,
            other => Some(MacroAction::MouseDown(other.to_button())),
        },
        (TriggerId::Mouse(m), Phase::Up) => match m {
            MouseId::Wheel(_) | MouseId::Tilt(_) => None,
            other => Some(MacroAction::MouseUp(other.to_button())),
        },
    }
}

/// Playback of one macro on the executor thread: SendInput per frame with the
/// RSYN_REMAP marker, relative `delay_ms` sleeps (drift-free by construction,
/// §9), `timeBeginPeriod(1)` around the whole set, cancellation checked
/// between frames, open downs always closed on cancel (§9 playback).
pub fn play(
    frames: &[crate::MacroFrame],
    cancel: impl Fn() -> bool,
    inject_frame: impl Fn(&crate::MacroAction),
    close_open: impl Fn(&[crate::MacroAction]),
) {
    if frames.is_empty() {
        return;
    }
    #[cfg(windows)]
    unsafe {
        windows::Win32::Media::timeBeginPeriod(1);
    }

    let mut held: Vec<crate::MacroAction> = Vec::new();
    for frame in frames {
        if cancel() {
            break;
        }
        if frame.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(frame.delay_ms as u64));
        }
        // never cancel between a down and its up: track held downs
        track_held(&frame.action, &mut held);
        inject_frame(&frame.action);
    }
    if !held.is_empty() {
        close_open(&held);
    }

    #[cfg(windows)]
    unsafe {
        windows::Win32::Media::timeEndPeriod(1);
    }
}

fn track_held(action: &crate::MacroAction, held: &mut Vec<crate::MacroAction>) {
    use crate::MacroAction as A;
    match action {
        A::KeyDown(c) => held.push(A::KeyUp(*c)),
        A::MouseDown(b) => held.push(A::MouseUp(*b)),
        _ => {}
    }
}

/// Inverse of `track_held` — close open downs in reverse order.
pub fn close_held(held: &[crate::MacroAction], inject: impl Fn(&crate::MacroAction)) {
    for action in held.iter().rev() {
        inject(action);
    }
}

/// Esc's contract KeyCode (for tests and diagnostics).
pub const ESC_CODE: KeyCode = keys::KEY_ESC;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{KeyId, MouseId, Phase, TriggerId};
    use crate::MacroAction;
    use rsyn_core::config::MouseButton;
    use rsyn_core::keys;

    fn key(sc: u16) -> TriggerId {
        TriggerId::Key(KeyId { make_code: sc, extended: false })
    }

    fn feed_seq(rec: &mut RecorderState, events: &[(TriggerId, Phase, u64)]) -> Vec<Vec<crate::MacroFrame>> {
        let mut out = Vec::new();
        for (t, p, t_us) in events {
            if let FeedOutcome::Stopped(frames) = rec.feed(*t, *p, *t_us) {
                out.push(frames);
            }
        }
        out
    }

    #[test]
    fn trigger_excluded_frames_recorded() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        // trigger F13 down/up — excluded
        let stops = feed_seq(
            &mut rec,
            &[
                (key(0x67), Phase::Down, 1_000_000),
                (key(0x67), Phase::Up, 1_100_000),
                // then Q down/up + release
                (key(0x10), Phase::Down, 1_200_000), // Q
                (key(0x10), Phase::Up, 1_400_000),
            ],
        );
        assert!(stops.is_empty());
        assert_eq!(rec.frames.len(), 2);
        assert_eq!(rec.frames[0].action, MacroAction::KeyDown(keys::KEY_Q));
        assert_eq!(rec.frames[0].delay_ms, 0); // first frame normalized to 0
        assert_eq!(rec.frames[1].action, MacroAction::KeyUp(keys::KEY_Q));
        assert_eq!(rec.frames[1].delay_ms, 200);
        assert_eq!(rec.captured_trigger(), Some(key(0x67)));
    }

    #[test]
    fn trigger_repress_stops() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        let stops = feed_seq(
            &mut rec,
            &[
                (key(0x67), Phase::Down, 1_000_000),  // trigger
                (key(0x10), Phase::Down, 1_100_000),  // Q down
                (key(0x10), Phase::Up, 1_200_000),    // Q up
                (key(0x67), Phase::Down, 1_500_000),  // trigger again → stop
            ],
        );
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].len(), 2);
        assert_eq!(stops[0][0].action, MacroAction::KeyDown(keys::KEY_Q));
    }

    #[test]
    fn esc_stops_and_is_not_recorded() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        let stops = feed_seq(
            &mut rec,
            &[
                (key(0x67), Phase::Down, 1_000_000), // trigger (not Esc)
                (key(0x10), Phase::Down, 1_100_000),
                (key(0x01), Phase::Down, 1_200_000), // Esc → stop, not a frame
            ],
        );
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].len(), 1);
    }

    #[test]
    fn esc_as_trigger_uses_repress_stop() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        let stops = feed_seq(
            &mut rec,
            &[
                (key(0x01), Phase::Down, 1_000_000), // Esc captured as trigger
                (key(0x10), Phase::Down, 1_100_000),
                (key(0x01), Phase::Down, 1_200_000), // re-press → stop
            ],
        );
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].len(), 1);
    }

    #[test]
    fn mouse_frames() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        let stops = feed_seq(
            &mut rec,
            &[
                (TriggerId::Mouse(MouseId::X(1)), Phase::Down, 1_000_000), // trigger
                (TriggerId::Mouse(MouseId::Left), Phase::Down, 1_100_000),
                (TriggerId::Mouse(MouseId::Left), Phase::Up, 1_250_000),
            ],
        );
        assert!(stops.is_empty());
        assert_eq!(rec.frames.len(), 2);
        assert_eq!(rec.frames[0].action, MacroAction::MouseDown(MouseButton::Left));
        assert_eq!(rec.frames[1].action, MacroAction::MouseUp(MouseButton::Left));
        assert_eq!(rec.frames[1].delay_ms, 150);
    }

    #[test]
    fn wheel_not_recorded() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        feed_seq(
            &mut rec,
            &[
                (key(0x67), Phase::Down, 1_000_000),
                (TriggerId::Mouse(MouseId::Wheel(1)), Phase::Down, 1_100_000),
            ],
        );
        assert!(rec.frames.is_empty());
    }

    #[test]
    fn frame_cap_stops() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        let mut events = Vec::new();
        let mut t = 1_000_000u64;
        events.push((key(0x67), Phase::Down, t)); // trigger
        for i in 0..600u64 {
            t += 1000;
            let id = key(0x10 + ((i % 2) as u16)); // Q / W
            events.push((id, Phase::Down, t));
            t += 1000;
            events.push((id, Phase::Up, t));
        }
        let stops = feed_seq(&mut rec, &events);
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].len(), MAX_FRAMES);
    }

    #[test]
    fn deadline_check_stops() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        feed_seq(
            &mut rec,
            &[
                (key(0x67), Phase::Down, 1_000_000),
                (key(0x10), Phase::Down, 1_100_000),
            ],
        );
        assert!(rec.deadline_check(1_200_000).is_none());
        let frames = rec.deadline_check(1_000_000 + MAX_DURATION_US + 1);
        assert!(frames.is_some());
        assert_eq!(frames.unwrap().len(), 1);
        assert!(!rec.is_armed());
    }

    #[test]
    fn cancel_discards() {
        let mut rec = RecorderState::default();
        rec.arm(rsyn_core::device::DeviceId("D".into()));
        feed_seq(&mut rec, &[(key(0x67), Phase::Down, 1_000_000), (key(0x10), Phase::Down, 1_100_000)]);
        rec.cancel();
        assert!(!rec.is_armed());
        assert!(rec.frames.is_empty());
    }

    #[test]
    fn hold_track_and_close() {
        let mut held = Vec::new();
        track_held(&MacroAction::KeyDown(keys::KEY_Q), &mut held);
        track_held(&MacroAction::KeyDown(keys::KEY_W), &mut held);
        track_held(&MacroAction::KeyUp(keys::KEY_Q), &mut held);
        assert_eq!(held.len(), 2); //KeyUp(Q) tracked? no: KeyUp isn't tracked; held = [KeyUp(Q), KeyUp(W)]
        let injected = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let inj = injected.clone();
        close_held(&held, move |a| inj.lock().unwrap().push(*a));
        let got = injected.lock().unwrap();
        // reverse order: W up first, then Q up
        assert_eq!(got[0], MacroAction::KeyUp(keys::KEY_W));
        assert_eq!(got[1], MacroAction::KeyUp(keys::KEY_Q));
    }
}
