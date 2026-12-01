//! Historical Claudio cloud frames, independent of connection and account access.
//! This is a wire decoder, not a registered provider or proof of the current service contract.
#![allow(
    dead_code,
    reason = "No authorized production transport is registered."
)]

use super::session::{Event, Pcm16Le};
use serde_json::Value;

// Independently bound wire data: escaped JSON can exceed the decoded text limit.
const MAX_FRAME: usize = 128 * 1024;
const MAX_TEXT: usize = 64 * 1024;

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
                    text: std::mem::take(&mut self.provisional),
                })
            }
            _ => None,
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
