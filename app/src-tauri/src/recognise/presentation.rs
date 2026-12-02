//! Project one B2 round onto the existing floating preview. No host/transport or desktop I/O here.
#![allow(dead_code, reason = "B2 remains unavailable in the installed app.")]
use super::session::{Notice, Output};
use crate::streaming_preview::Preview;
use std::num::NonZeroU64;

/// A delivery reservation, not a paste. The caller must recheck this recording at actual delivery.
pub struct ConfirmedText {
    pub round: NonZeroU64,
    pub text: String,
}

/// The recording owner calls Preview::begin when the shortcut starts the round. Network events
/// may change that preview, never open it for a superseded round. The bool means emit a new view.
pub fn project(view: &mut Preview, notice: Notice) -> (bool, Option<ConfirmedText>) {
    let id = notice.run.get();
    match notice.output {
        Output::Interim(text) => {
            let changed = view.update(id, |p| {
                let previous_tail = p.sentences.get(p.segments).map_or("", String::as_str);
                if previous_tail == text {
                    return false;
                }
                // The first segments items are append-only. Only the last line is mutable.
                p.sentences.truncate(p.segments);
                if !text.is_empty() {
                    p.sentences.push(text);
                }
                true
            });
            (changed, None)
        }
        Output::Segment { sequence, text } => {
            let changed = view.update(id, |p| {
                if p.segments.checked_add(1) != Some(sequence) {
                    return false;
                }
                p.sentences.truncate(p.segments);
                p.sentences.push(text);
                p.segments = sequence;
                true
            });
            (changed, None)
        }
        Output::Completed(text) => {
            let cleared = view.clear_recording(id);
            let delivery = text
                .filter(|s| cleared && !s.trim().is_empty())
                .map(|text| ConfirmedText {
                    round: notice.run,
                    text,
                });
            (cleared, delivery)
        }
        Output::Error(_) | Output::Recovered(_) => (view.clear_recording(id), None),
        Output::Ready | Output::Final => (false, None),
    }
}
