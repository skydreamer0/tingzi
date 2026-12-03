//! The user's existing recording key: a short tap latches, a held key stops on release.
use std::time::{Duration, Instant};

pub(crate) fn release_stops(pressed_at: Option<Instant>, now: Instant) -> bool {
    pressed_at
        .is_some_and(|start| now.saturating_duration_since(start) >= Duration::from_millis(350))
}


/// A manual speech-script choice applies only within this foreground visit; it never persists.
pub(crate) struct ScriptOverride<T>(Option<(T, bool)>);

impl<T> Default for ScriptOverride<T> {
    fn default() -> Self { Self(None) }
}

impl<T: Copy + Eq> ScriptOverride<T> {
    pub(crate) const fn new() -> Self { Self(None) }

    pub(crate) fn toggle(&mut self, target: T, fallback: bool) -> bool {
        let next = !self.resolve(target, fallback);
        self.0 = Some((target, next));
        next
    }

    pub(crate) fn resolve(&mut self, target: T, fallback: bool) -> bool {
        match self.0 {
            Some((old, value)) if old == target => value,
            _ => {
                self.clear();
                fallback
            }
        }
    }

    pub(crate) fn clear(&mut self) { self.0 = None; }
}

#[cfg(any(windows, test))]
pub(crate) const RIGHT_ALT: u16 = 0xA5;

/// VK_MENU is position-ambiguous. Only the standard Alt scan code plus the extended
/// flag identifies its right side; reject inconsistent explicit right-side events.
#[cfg(any(windows, test))]
pub(crate) fn windows_alt_key(vk: u16, scan: u32, extended: bool) -> u16 {
    match (vk, scan, extended) {
        (0x12, 0x38, false) => 0xA4,
        (0x12 | RIGHT_ALT, 0x38, true) => RIGHT_ALT,
        (RIGHT_ALT, _, _) => 0,
        _ => vk,
    }
}


/// Observe, never consume. Only a physical, isolated, short right-Alt press/release in
/// the same accepted target can report a tap. Auto-repeat cannot re-arm a canceled press.
#[cfg(any(windows, test))]
pub(crate) struct RightAltTap<T> {
    pressed: [bool; 256],
    pending: Option<(T, Instant)>,
    last_injected: Option<Instant>,
}

#[cfg(any(windows, test))]
impl<T: Copy + Eq> RightAltTap<T> {
    pub(crate) const fn new() -> Self {
        Self { pressed: [false; 256], pending: None, last_injected: None }
    }

    pub(crate) fn disarm(&mut self) { self.pending = None; }

    pub(crate) fn observe(&mut self, key: u16, down: bool, physical: bool, target: Option<T>, now: Instant) -> bool {
        if !physical {
            self.last_injected = Some(now);
            self.disarm();
            return false;
        }
        if usize::from(key) >= self.pressed.len() || key == 0 {
            self.disarm();
            return false;
        }
        let index = usize::from(key);
        let was_down = std::mem::replace(&mut self.pressed[index], down);
        if key != RIGHT_ALT {
            self.disarm();
            return false;
        }
        if down {
            if !was_down {
                self.pending = target
                    .filter(|_| !self.pressed.iter().enumerate().any(|(at, down)| at != index && *down))
                    .filter(|_| !self.last_injected.is_some_and(|injected| now.saturating_duration_since(injected) < Duration::from_millis(50)))
                    .map(|t| (t, now));
            }
            false
        } else {
            self.pending.take().is_some_and(|(origin, start)| {
                was_down && Some(origin) == target && !release_stops(Some(start), now)
            })
        }
    }
}

#[cfg(test)]
mod quick_gesture_tests {
    use super::*;

    #[test]
    fn script_is_frozen_by_the_caller_and_does_not_return_after_a_focus_visit() {
        let mut edits = ScriptOverride::new();
        assert_eq!(edits.toggle((42, 7), false), true);
        let round = edits.resolve((42, 7), false);
        assert_eq!(edits.toggle((42, 7), false), false);
        assert!(round);
        assert!(edits.toggle((42, 7), false));
        assert!(!edits.resolve((42, 8), false));
        assert!(edits.resolve((99, 8), true));
    }

    #[test]
    fn distinguishes_alt_position_and_rejects_bad_right_side_scan() {
        assert_eq!(windows_alt_key(0x12, 0x38, false), 0xA4);
        assert_eq!(windows_alt_key(0x12, 0x38, true), RIGHT_ALT);
        assert_eq!(windows_alt_key(RIGHT_ALT, 0x38, true), RIGHT_ALT);
        assert_eq!(windows_alt_key(RIGHT_ALT, 0x38, false), 0);
        assert_eq!(windows_alt_key(RIGHT_ALT, 0x39, true), 0);
        assert_eq!(windows_alt_key(0xA4, 0x38, true), 0xA4);
    }

    #[test]
    fn a_synthetic_control_just_before_right_alt_cannot_trigger() {
        let mut gesture = RightAltTap::new();
        let t = Instant::now();
        gesture.observe(0xA2, true, false, None, t);
        gesture.observe(RIGHT_ALT, true, true, Some(1), t + Duration::from_millis(1));
        assert!(!gesture.observe(RIGHT_ALT, false, true, Some(1), t + Duration::from_millis(30)));
    }

    #[test]
    fn only_one_isolated_tap_is_reported() {
        let mut s = RightAltTap::new();
        let t = Instant::now();
        assert!(!s.observe(RIGHT_ALT, false, true, Some(1), t));
        assert!(!s.observe(0xA4, true, true, None, t));
        assert!(!s.observe(0xA4, false, true, None, t));
        assert!(!s.observe(RIGHT_ALT, true, true, Some(1), t));
        assert!(!s.observe(RIGHT_ALT, true, true, Some(1), t));
        assert!(s.observe(RIGHT_ALT, false, true, Some(1), t + Duration::from_millis(40)));
        assert!(!s.observe(RIGHT_ALT, false, true, Some(1), t));
    }

    #[test]
    fn chords_modifiers_focus_changes_long_hold_and_injected_events_do_not_trigger() {
        let t = Instant::now();
        for case in 0..7 {
            let mut s = RightAltTap::new();
            if case == 0 { s.observe(0xA2, true, true, None, t); }
            s.observe(RIGHT_ALT, true, case != 5, (case != 4).then_some(7), t);
            if case == 1 {
                s.observe(0x46, true, true, None, t);
                s.observe(0x46, false, true, None, t);
                s.observe(RIGHT_ALT, true, true, Some(7), t);
            }
            if case == 6 { s.observe(0x41, true, false, None, t); }
            let end = t + Duration::from_millis(if case == 3 { 350 } else { 30 });
            assert!(!s.observe(RIGHT_ALT, false, true, Some(if case == 2 { 8 } else { 7 }), end));
            if case == 0 { s.observe(0xA2, false, true, None, end); }
        }
    }
}
