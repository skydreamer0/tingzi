//! Historical Claudio cloud frames, independent of connection and account access.
//! This is a wire decoder, not a registered provider or proof of the current service contract.
#![allow(
    dead_code,
    reason = "No authorized production transport is registered."
)]

use super::session::{Event, Pcm16Le, RecoveryReason, MAX_TEXT};
use serde_json::Value;
use std::time::Duration;

// Independently bound wire data: escaped JSON can exceed the decoded text limit.
pub(super) const MAX_FRAME: usize = 128 * 1024;

/// Application frames, not RFC 6455 Ping/Close or an acknowledgement.
pub(super) enum Control {
    KeepAlive,
    EndAudio,
}

impl Control {
    pub(super) fn text(self) -> &'static str {
        match self {
            Self::KeepAlive => r#"{"type":"KeepAlive"}"#,
            Self::EndAudio => r#"{"type":"CloseStream"}"#,
        }
    }
}

/// Verify that one binary frame is canonical PCM16LE. The existing capture
/// supplies the 16 kHz mono samples; the wire frame has no container header.
pub(super) fn audio(bytes: &[u8]) -> Option<&[u8]> {
    Pcm16Le::new(bytes).map(|pcm| pcm.as_bytes())
}

#[derive(PartialEq, Eq)]
pub(super) enum Message<'a> {
    Interim(&'a str),
    /// Ends a segment, not the whole recording. Never eligible for direct insertion.
    Endpoint,
    TranscriptError {
        description: Option<&'a str>,
        code: Option<&'a Value>,
    },
    Error(Option<&'a str>),
    Ignored,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DecodeError {
    Oversized,
    InvalidJson,
}

pub(super) struct Frame(Value);

impl Frame {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > MAX_FRAME {
            return Err(DecodeError::Oversized);
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| DecodeError::InvalidJson)?;
        if !value.is_object() {
            return Err(DecodeError::InvalidJson);
        }
        if matches!(
            value["type"].as_str(),
            Some("TranscriptText" | "TranscriptInterim")
        ) && value["data"]
            .as_str()
            .is_some_and(|text| text.len() > MAX_TEXT)
        {
            return Err(DecodeError::Oversized);
        }
        Ok(Self(value))
    }

    pub(super) fn message(&self) -> Message<'_> {
        let obj = &self.0;
        match obj["type"].as_str() {
            Some("TranscriptText" | "TranscriptInterim") => obj["data"]
                .as_str()
                .filter(|text| !text.is_empty())
                .map_or(Message::Ignored, Message::Interim),
            Some("TranscriptEndpoint") => Message::Endpoint,
            Some("TranscriptError") => Message::TranscriptError {
                description: obj["description"].as_str(),
                code: obj
                    .get("error_code")
                    .filter(|code| code.is_string() || code.is_number()),
            },
            Some("error") => Message::Error(obj["message"].as_str()),
            _ => Message::Ignored,
        }
    }
}

/// One translator per verified transport session. Service errors retain their
/// original classification until the provider can decide which abort the round.
#[derive(Default)]
pub(super) struct Transcript {
    provisional: String,
    segments: usize,
}

impl Transcript {
    pub(super) fn preview(&mut self, message: Message<'_>) -> Option<Event> {
        match message {
            Message::Interim(text) => {
                self.provisional.clear();
                self.provisional.push_str(text);
                Some(Event::Interim(text.to_owned()))
            }
            Message::Endpoint if !self.provisional.is_empty() => {
                self.segments += 1;
                Some(Event::Segment {
                    sequence: self.segments,
                    // A short final tail must not pin the largest prior interim
                    // allocation in every queued immutable segment.
                    text: std::mem::take(&mut self.provisional).into_boxed_str().into_string(),
                })
            }
            _ => None,
        }
    }
}

const KEEP_ALIVE: Duration = Duration::from_secs(8);
const NO_DATA: Duration = Duration::from_millis(1_500);
/// A round is over once the service has had its own endpointing window to say so. Staying quiet
/// for longer than that is the answer, and holding the pill up for the full deadline below only
/// made the user wait for nothing; the tail still goes to the preview as an unconfirmed draft.
const TAIL_QUIET: Duration = Duration::from_millis(1_200);
const FINAL_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opening,
    Streaming,
    Stopping {
        since: Duration,
        received_text: bool,
        last_text: Duration,
    },
    Finished,
    Closed,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StopReason {
    Endpoint,
    Recovery(RecoveryReason),
}

/// Historical helper outcome only. Neither this reason nor a fallback tail
/// can prove the installed product's current service completed a recording.
pub(super) struct HistoricalStop {
    pub(super) reason: StopReason,
    pub(super) unconfirmed_tail: String,
}

pub(super) struct CloudRound {
    phase: Phase,
    next_keep_alive: Duration,
    transcript: Transcript,
}

impl Default for CloudRound {
    fn default() -> Self {
        Self {
            phase: Phase::Opening,
            next_keep_alive: Duration::ZERO,
            transcript: Transcript::default(),
        }
    }
}

impl CloudRound {
    /// The caller observes websocket readiness, then sends this before audio.
    pub(super) fn opened(&mut self, now: Duration) -> Option<Control> {
        if self.phase != Phase::Opening {
            return None;
        }
        self.phase = Phase::Streaming;
        self.next_keep_alive = now.saturating_add(KEEP_ALIVE);
        Some(Control::KeepAlive)
    }

    pub(super) fn audio<'a>(&self, bytes: &'a [u8]) -> Option<&'a [u8]> {
        (self.phase == Phase::Streaming)
            .then(|| audio(bytes))
            .flatten()
    }

    pub(super) fn keep_alive(&mut self, now: Duration) -> Option<Control> {
        if matches!(self.phase, Phase::Opening | Phase::Closed) || now < self.next_keep_alive {
            return None;
        }
        self.next_keep_alive = now.saturating_add(KEEP_ALIVE);
        Some(Control::KeepAlive)
    }

    /// Call after the last native packet is flushed, not when Stop is first requested.
    pub(super) fn end_after_flush(&mut self, now: Duration) -> Option<Control> {
        if self.phase != Phase::Streaming {
            return None;
        }
        self.phase = Phase::Stopping {
            since: now,
            received_text: false,
            last_text: now,
        };
        Some(Control::EndAudio)
    }

    pub(super) fn received(&mut self, now: Duration, frame: &Frame) -> (Option<Event>, Option<HistoricalStop>) {
        if !matches!(self.phase, Phase::Streaming | Phase::Stopping { .. }) {
            return (None, None);
        }
        // The original cancels the no-data window on the text frame itself,
        // even when that frame has no printable provisional content.
        if let Phase::Stopping {
            received_text,
            last_text,
            ..
        } = &mut self.phase
        {
            if matches!(
                frame.0["type"].as_str(),
                Some("TranscriptText" | "TranscriptInterim")
            ) {
                *received_text = true;
                *last_text = now;
            }
        }
        let message = frame.message();
        let endpoint = message == Message::Endpoint;
        let preview = self.transcript.preview(message);
        let stop = (endpoint && matches!(self.phase, Phase::Stopping { .. }))
            .then(|| self.finish(StopReason::Endpoint));
        (preview, stop)
    }

    pub(super) fn deadline(&mut self, now: Duration) -> Option<HistoricalStop> {
        let Phase::Stopping {
            since,
            received_text,
            last_text,
        } = self.phase
        else {
            return None;
        };
        let elapsed = now.saturating_sub(since);
        if !received_text {
            return (elapsed >= NO_DATA)
                .then(|| self.finish(StopReason::Recovery(RecoveryReason::NoData)));
        }
        (now.saturating_sub(last_text) >= TAIL_QUIET || elapsed >= FINAL_DEADLINE)
            .then(|| self.finish(StopReason::Recovery(RecoveryReason::Deadline)))
    }

    pub(super) fn peer_closed(&mut self) -> Option<HistoricalStop> {
        let pending = matches!(self.phase, Phase::Streaming | Phase::Stopping { .. });
        let stop = pending.then(|| self.finish(StopReason::Recovery(RecoveryReason::PeerClosed)));
        self.phase = Phase::Closed;
        stop
    }

    pub(super) fn cancel(&mut self) {
        self.phase = Phase::Closed;
        self.transcript = Transcript::default();
    }

    fn finish(&mut self, reason: StopReason) -> HistoricalStop {
        self.phase = Phase::Finished;
        HistoricalStop {
            reason,
            unconfirmed_tail: std::mem::take(&mut self.transcript.provisional),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_claudio_application_controls_and_raw_pcm() {
        assert_eq!(Control::KeepAlive.text(), r#"{"type":"KeepAlive"}"#);
        assert_eq!(Control::EndAudio.text(), r#"{"type":"CloseStream"}"#);
        assert_eq!(audio(&[0, 0, 255, 127]), Some([0, 0, 255, 127].as_slice()));
        assert!(audio(&[]).is_none());
        assert!(audio(&[0]).is_none());
    }

    #[test]
    fn preserves_mutable_text_and_does_not_treat_an_endpoint_as_round_completion() {
        let frame =
            Frame::decode(r#"{"type":"TranscriptText","data":"繁中 API 📝"}"#.as_bytes()).unwrap();
        assert!(frame.message() == Message::Interim("繁中 API 📝"));

        let frame = Frame::decode(br#"{"type":"TranscriptInterim","data":"updated"}"#).unwrap();
        assert!(frame.message() == Message::Interim("updated"));

        for bytes in [
            br#"{"type":"TranscriptEndpoint"}"#.as_slice(),
            br#"{"type":"TranscriptEndpoint","data":"not the round result"}"#.as_slice(),
        ] {
            assert!(Frame::decode(bytes).unwrap().message() == Message::Endpoint);
        }
    }

    #[test]
    fn empty_text_or_unknown_event_does_not_change_a_held_preview() {
        for bytes in [
            br#"{"type":"TranscriptText","data":""}"#.as_slice(),
            br#"{"type":"TranscriptText"}"#.as_slice(),
            br#"{"type":"TranscriptText","data":14}"#.as_slice(),
            br#"{"type":"Close"}"#.as_slice(),
            br#"{"type":"Completed"}"#.as_slice(),
        ] {
            assert!(Frame::decode(bytes).unwrap().message() == Message::Ignored);
        }
    }

    #[test]
    fn keeps_service_error_fields_separate_without_marking_text_final() {
        let frame = Frame::decode(br#"{"type":"TranscriptError","error_code":403}"#).unwrap();
        let Message::TranscriptError { description, code } = frame.message() else {
            panic!("expected a service transcription error");
        };
        assert_eq!(description, None);
        assert_eq!(code.and_then(Value::as_u64), Some(403));

        let frame = Frame::decode(
            br#"{"type":"TranscriptError","description":"bad audio","error_code":"INVALID_AUDIO"}"#,
        )
        .unwrap();
        let Message::TranscriptError { description, code } = frame.message() else {
            panic!("expected a service transcription error");
        };
        assert_eq!(description, Some("bad audio"));
        assert_eq!(code.and_then(Value::as_str), Some("INVALID_AUDIO"));
        for (input, expected) in [
            (
                br#"{"type":"error","message":"connection lost"}"#.as_slice(),
                Some("connection lost"),
            ),
            (br#"{"type":"error"}"#.as_slice(), None),
        ] {
            assert!(Frame::decode(input).unwrap().message() == Message::Error(expected));
        }
    }

    #[test]
    fn a_short_committed_segment_does_not_retain_the_largest_interim_allocation() {
        let mut transcript = Transcript::default();
        for sequence in 1..=3 {
            let long = "緒".repeat(2_800);
            transcript.preview(Message::Interim(&long));
            transcript.preview(Message::Interim("短"));
            let Some(Event::Segment { sequence: seen, text }) = transcript.preview(Message::Endpoint) else {
                panic!("expected a committed segment");
            };
            assert_eq!(seen, sequence);
            assert_eq!(text, "短");
            assert_eq!(text.capacity(), text.len());
        }
    }

    #[test]
    fn updates_only_the_current_segment_and_never_manufactures_a_round_final() {
        let mut transcript = Transcript::default();
        assert!(matches!(
            transcript.preview(Message::Interim("舊稿")),
            Some(Event::Interim(text)) if text == "舊稿"
        ));
        assert!(matches!(
            transcript.preview(Message::Interim("修正稿")),
            Some(Event::Interim(text)) if text == "修正稿"
        ));
        assert!(transcript.preview(Message::Ignored).is_none());
        assert!(matches!(
            transcript.preview(Message::Endpoint),
            Some(Event::Segment { sequence: 1, text }) if text == "修正稿"
        ));
        assert!(transcript.preview(Message::Endpoint).is_none());
        assert!(transcript
            .preview(Message::Error(Some("disconnected")))
            .is_none());

        transcript.preview(Message::Interim("下一段"));
        assert!(matches!(
            transcript.preview(Message::Endpoint),
            Some(Event::Segment { sequence: 2, text }) if text == "下一段"
        ));
    }

    #[test]
    fn historical_round_orders_pcm_heartbeat_and_stop_controls() {
        let mut round = CloudRound::default();
        let pcm = [0, 0, 255, 127];
        let t = Duration::from_millis;
        assert!(round.audio(&pcm).is_none());
        assert!(round.keep_alive(t(0)).is_none());
        assert_eq!(
            round.opened(t(30)).unwrap().text(),
            Control::KeepAlive.text()
        );
        assert!(round.opened(t(31)).is_none());
        assert_eq!(round.audio(&pcm), Some(pcm.as_slice()));
        assert!(round.keep_alive(t(8_029)).is_none());
        assert_eq!(
            round.keep_alive(t(8_030)).unwrap().text(),
            Control::KeepAlive.text()
        );
        assert_eq!(
            round.end_after_flush(t(8_100)).unwrap().text(),
            Control::EndAudio.text()
        );
        assert!(round.audio(&pcm).is_none());
        assert!(round.end_after_flush(t(8_101)).is_none());
        assert!(round.deadline(t(9_599)).is_none());
        assert_eq!(round.deadline(t(9_600)).unwrap().reason, StopReason::Recovery(RecoveryReason::NoData));
        assert!(round.deadline(t(9_601)).is_none());
        assert!(round.peer_closed().is_none());
        assert!(round.keep_alive(t(30_000)).is_none());
    }

    #[test]
    fn historical_endpoint_is_timed_to_the_current_stop_and_does_not_confirm_final() {
        let mut round = CloudRound::default();
        let text = Frame::decode(br#"{"type":"TranscriptText","data":"one"}"#).unwrap();
        let endpoint = Frame::decode(br#"{"type":"TranscriptEndpoint"}"#).unwrap();
        round.opened(Duration::ZERO);
        round.received(Duration::ZERO, &text);
        let (preview, stop) = round.received(Duration::ZERO, &endpoint);
        assert!(matches!(preview, Some(Event::Segment { sequence: 1, .. })));
        assert!(stop.is_none());

        round.end_after_flush(Duration::from_secs(1));
        round.received(Duration::from_secs(1), &text);
        let (preview, stop) = round.received(Duration::from_secs(1), &endpoint);
        assert!(matches!(preview, Some(Event::Segment { sequence: 2, .. })));
        let stop = stop.unwrap();
        assert_eq!(stop.reason, StopReason::Endpoint);
        assert!(stop.unconfirmed_tail.is_empty());
        assert!(round.received(Duration::from_secs(1), &endpoint).1.is_none());
    }

    #[test]
    fn historical_post_stop_text_restarts_the_quiet_window_and_peer_close_stays_distinct() {
        let t = Duration::from_millis;
        let mut round = CloudRound::default();
        let text = Frame::decode(br#"{"type":"TranscriptText","data":"hold"}"#).unwrap();
        let empty = Frame::decode(br#"{"type":"TranscriptText","data":""}"#).unwrap();
        round.opened(t(0));
        round.received(t(0), &text);
        round.end_after_flush(t(0));
        assert!(round.received(t(200), &empty).0.is_none());
        // The empty frame disarmed the no-data window and restarted the quiet one, so the tail is
        // kept while the service is still answering, and released once it has plainly stopped.
        assert!(round.deadline(t(1_399)).is_none());
        let stop = round.deadline(t(1_400)).unwrap();
        assert_eq!(stop.reason, StopReason::Recovery(RecoveryReason::Deadline));
        assert_eq!(stop.unconfirmed_tail, "hold");
        assert!(round.peer_closed().is_none());

        // A service that keeps revising is still bounded by the overall deadline.
        let mut round = CloudRound::default();
        round.opened(t(0));
        round.end_after_flush(t(0));
        for revision in [1_000, 2_000, 3_000] {
            round.received(t(revision), &text);
            assert!(round.deadline(t(revision + 1_199)).is_none(), "{revision}");
        }
        round.received(t(3_900), &text);
        assert_eq!(
            round.deadline(t(5_000)).unwrap().reason,
            StopReason::Recovery(RecoveryReason::Deadline)
        );

        let mut round = CloudRound::default();
        round.opened(Duration::ZERO);
        round.received(Duration::ZERO, &text);
        assert_eq!(round.peer_closed().unwrap().reason, StopReason::Recovery(RecoveryReason::PeerClosed));
        assert!(round.peer_closed().is_none());

        let mut round = CloudRound::default();
        round.opened(Duration::ZERO);
        round.received(Duration::ZERO, &text);
        round.cancel();
        assert!(round.received(Duration::ZERO, &text).0.is_none());
        assert!(round.peer_closed().is_none());
    }

    #[test]
    fn rejects_non_json_non_object_and_excessive_payloads() {
        for input in [b"".as_slice(), b"{", b"[]", b"null", b"\xff"] {
            assert_eq!(Frame::decode(input).err(), Some(DecodeError::InvalidJson));
        }
        let text = "a".repeat(MAX_TEXT);
        let valid = serde_json::json!({"type": "TranscriptText", "data": text}).to_string();
        assert!(Frame::decode(valid.as_bytes()).is_ok());
        let over = serde_json::json!({"type": "TranscriptText", "data": "a".repeat(MAX_TEXT + 1)})
            .to_string();
        assert_eq!(
            Frame::decode(over.as_bytes()).err(),
            Some(DecodeError::Oversized)
        );
        assert_eq!(
            Frame::decode(&vec![b' '; MAX_FRAME + 1]).err(),
            Some(DecodeError::Oversized)
        );
    }
}
