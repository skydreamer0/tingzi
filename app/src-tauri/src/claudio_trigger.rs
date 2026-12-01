//! Claudio's trigger key, ported from `dictate.swift` (`handleHold`, `handleToggle`, `armRecording`,
//! Claudio `e89fde0`, lines 338-433).
//!
//! Hold mode: pressing the key lets it through and starts a timer. If the key comes up before
//! the hold delay, nothing happens and the key behaves as usual (a short press of Space types a
//! space). Once the delay passes the recording is armed, and the key's later presses and its
//! release are swallowed; the release finishes the recording. Toggle mode: each press starts or
//! stops; the key never reaches the program.
//!
//! Nothing here reads the keyboard or the clock. The platform hook asks `key` whether to swallow
//! each event, a timer calls `delay_passed`, and the app reports what arming found.

use serde::{Deserialize, Serialize};

/// Claudio's `TRIGGER_KEY_CHOICES`, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Space,
    RightOption,
    RightCommand,
    CapsLock,
    F13,
    F14,
    F15,
}

impl Key {
    pub const ALL: [Key; 7] = [Key::Space, Key::RightOption, Key::RightCommand, Key::CapsLock, Key::F13, Key::F14, Key::F15];

    /// The macOS virtual key code Claudio compares against.
    #[allow(dead_code, reason = "Read by the macOS hook only.")]
    pub fn mac_code(self) -> u16 {
        match self {
            Key::Space => 49,
            Key::RightOption => 61,
            Key::RightCommand => 54,
            Key::CapsLock => 57,
            Key::F13 => 105,
            Key::F14 => 107,
            Key::F15 => 113,
        }
    }

    /// The Windows virtual key in the same place: Right Alt for Right Option, the right Windows
    /// key for Right Command.
    #[allow(dead_code, reason = "Read by the Windows hook only.")]
    pub fn windows_code(self) -> u16 {
        match self {
            Key::Space => 0x20,
            Key::RightOption => 0xA5,
            Key::RightCommand => 0x5C,
            Key::CapsLock => 0x14,
            Key::F13 => 0x7C,
            Key::F14 => 0x7D,
            Key::F15 => 0x7E,
        }
    }

    /// A modifier on macOS: it arrives as a change of modifier flags, not as a key press.
    #[allow(dead_code, reason = "Read by the macOS hook only.")]
    pub fn mac_modifier(self) -> bool {
        matches!(self, Key::RightOption | Key::RightCommand | Key::CapsLock)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Hold,
    Toggle,
}

/// Claudio's hold delay: 0.20 s by default, 0.05-0.60 s on its slider.
pub const DEFAULT_DELAY_MS: u32 = 200;
pub const SHORTEST_DELAY_MS: u32 = 50;
pub const LONGEST_DELAY_MS: u32 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Waiting,
    Recording,
    Passthrough,
}

/// What the app must do after a key event, besides letting it through or swallowing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Start the hold timer; report back with this number when it fires.
    StartTimer(u64),
    /// Toggle mode pressed the key while idle: arm now.
    Arm,
    /// Finish the recording (Claudio `finishRecording`).
    Finish,
}

/// What `armed` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Armed {
    /// Recording; `erase_space` asks to backspace over the space the held key already typed.
    Recording { erase_space: bool },
    /// The focus is not a text field, or recording could not start; the key works as usual.
    Passthrough,
}

#[derive(Debug)]
pub struct Trigger {
    pub key: Key,
    pub mode: Mode,
    state: State,
    timer: u64,
}

impl Trigger {
    pub fn new(key: Key, mode: Mode) -> Self {
        Self { key, mode, state: State::Idle, timer: 0 }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// One event of the trigger key. Returns whether to swallow it, and what to do next.
    pub fn key(&mut self, down: bool) -> (bool, Option<Action>) {
        match self.mode {
            Mode::Hold => self.hold(down),
            Mode::Toggle => self.toggle(down),
        }
    }

    // Claudio `handleHold`.
    fn hold(&mut self, down: bool) -> (bool, Option<Action>) {
        match self.state {
            State::Recording => (true, (!down).then_some(Action::Finish)),
            State::Passthrough => {
                if !down {
                    self.state = State::Idle;
                }
                (false, None)
            }
            State::Waiting => {
                if down {
                    // Key repeat while waiting is swallowed.
                    return (true, None);
                }
                // Released before the delay: cancel the timer and let the key behave as usual.
                self.timer += 1;
                self.state = State::Idle;
                (false, None)
            }
            State::Idle => {
                if !down {
                    return (false, None);
                }
                self.state = State::Waiting;
                self.timer += 1;
                (false, Some(Action::StartTimer(self.timer)))
            }
        }
    }

    // Claudio `handleToggle`.
    fn toggle(&mut self, down: bool) -> (bool, Option<Action>) {
        if !down {
            return (self.state == State::Recording || self.state == State::Passthrough, None);
        }
        match self.state {
            State::Idle => {
                // Claudio calls armRecording here, whose `state == .waiting` guard then returns
                // at once, so its toggle mode never records. The documented behaviour is ported.
                self.state = State::Waiting;
                (true, Some(Action::Arm))
            }
            State::Recording => (true, Some(Action::Finish)),
            State::Waiting | State::Passthrough => (true, None),
        }
    }

    /// The hold timer numbered `timer` fired. True means arm now (Claudio `armRecording`).
    pub fn delay_passed(&mut self, timer: u64) -> bool {
        self.state == State::Waiting && timer == self.timer
    }

    /// Claudio `armRecording` after its checks: `ready` is false when the focus is not a text field
    /// or recording could not start.
    pub fn armed(&mut self, ready: bool) -> Armed {
        if self.state != State::Waiting {
            return Armed::Passthrough;
        }
        if !ready {
            // In toggle mode the press was swallowed and its release is not, so the key is not
            // left stuck in Claudio's passthrough state, which only a release in hold mode ends.
            self.state = if self.mode == Mode::Hold { State::Passthrough } else { State::Idle };
            return Armed::Passthrough;
        }
        self.state = State::Recording;
        // Only a held Space has already typed its character (Claudio: hold mode and key 49).
        Armed::Recording { erase_space: self.mode == Mode::Hold && self.key == Key::Space }
    }

    /// The recording ended, by the key or otherwise (cancel, time limit, error).
    /// Claudio `finishRecording`/`resolveFinalize` set the state to idle.
    pub fn ended(&mut self) {
        if self.state == State::Recording {
            self.state = State::Idle;
        }
    }
}

/// The hold delay to use: Claudio's slider range, in milliseconds.
pub fn clamp_delay(ms: u32) -> u32 {
    ms.clamp(SHORTEST_DELAY_MS, LONGEST_DELAY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_press_types_the_key_and_records_nothing() {
        let mut t = Trigger::new(Key::Space, Mode::Hold);
        assert_eq!(t.key(true), (false, Some(Action::StartTimer(1))));
        assert_eq!(t.key(false), (false, None));
        assert_eq!(t.state(), State::Idle);
        // The cancelled timer fires late and is ignored.
        assert!(!t.delay_passed(1));
    }

    #[test]
    fn holding_past_the_delay_records_until_release_and_swallows_repeats() {
        let mut t = Trigger::new(Key::Space, Mode::Hold);
        let (_, Some(Action::StartTimer(n))) = t.key(true) else { panic!() };
        assert_eq!(t.key(true), (true, None)); // repeat while waiting
        assert!(t.delay_passed(n));
        assert_eq!(t.armed(true), Armed::Recording { erase_space: true });
        assert_eq!(t.key(true), (true, None)); // repeat while recording
        assert_eq!(t.key(false), (true, Some(Action::Finish)));
        t.ended();
        assert_eq!(t.state(), State::Idle);
    }

    #[test]
    fn only_a_held_space_has_typed_a_character_to_erase() {
        for (key, mode, erase) in [(Key::Space, Mode::Hold, true), (Key::F13, Mode::Hold, false), (Key::Space, Mode::Toggle, false)] {
            let mut t = Trigger::new(key, mode);
            match t.key(true).1 {
                Some(Action::StartTimer(n)) => assert!(t.delay_passed(n)),
                Some(Action::Arm) => {}
                other => panic!("{other:?}"),
            }
            assert_eq!(t.armed(true), Armed::Recording { erase_space: erase });
        }
    }

    #[test]
    fn no_text_field_lets_the_key_work_as_usual_until_released() {
        let mut t = Trigger::new(Key::Space, Mode::Hold);
        let (_, Some(Action::StartTimer(n))) = t.key(true) else { panic!() };
        assert!(t.delay_passed(n));
        assert_eq!(t.armed(false), Armed::Passthrough);
        assert_eq!(t.key(true), (false, None));
        assert_eq!(t.key(false), (false, None));
        assert_eq!(t.state(), State::Idle);
    }

    #[test]
    fn toggle_starts_and_stops_on_presses_and_swallows_the_key() {
        let mut t = Trigger::new(Key::F14, Mode::Toggle);
        assert_eq!(t.key(true), (true, Some(Action::Arm)));
        assert_eq!(t.armed(true), Armed::Recording { erase_space: false });
        assert_eq!(t.key(false), (true, None));
        assert_eq!(t.key(true), (true, Some(Action::Finish)));
        assert_eq!(t.key(false), (true, None));
        t.ended();
        assert_eq!(t.key(false), (false, None));
        // Not a text field: back to idle, so the next press tries again.
        assert_eq!(t.key(true), (true, Some(Action::Arm)));
        assert_eq!(t.armed(false), Armed::Passthrough);
        assert_eq!(t.key(false), (false, None));
        assert_eq!(t.key(true), (true, Some(Action::Arm)));
    }

    #[test]
    fn a_recording_ended_elsewhere_returns_the_key_to_normal() {
        let mut t = Trigger::new(Key::Space, Mode::Hold);
        let (_, Some(Action::StartTimer(n))) = t.key(true) else { panic!() };
        t.delay_passed(n);
        t.armed(true);
        t.ended(); // cancelled from the window
        assert_eq!(t.key(false), (false, None));
        assert_eq!(t.key(true), (false, Some(Action::StartTimer(2))));
    }

    #[test]
    fn arming_after_the_key_was_released_does_nothing() {
        let mut t = Trigger::new(Key::Space, Mode::Hold);
        t.key(true);
        t.key(false);
        assert_eq!(t.armed(true), Armed::Passthrough);
        assert_eq!(t.state(), State::Idle);
    }

    #[test]
    fn the_delay_stays_within_claudios_slider() {
        assert_eq!(clamp_delay(0), 50);
        assert_eq!(clamp_delay(200), 200);
        assert_eq!(clamp_delay(5000), 600);
    }
}
