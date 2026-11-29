//! The user's existing recording key: a short tap latches, a held key stops on release.
use std::time::{Duration, Instant};

pub(crate) fn release_stops(pressed_at: Option<Instant>, now: Instant) -> bool {
    pressed_at
        .is_some_and(|start| now.saturating_duration_since(start) >= Duration::from_millis(350))
}
