//! Admission and finalization for a future authorized streaming recognizer.
//! This module neither opens a transport nor marks a recognizer available.
//! Only a supported host may translate its messages to these in-process events.
#![allow(
    dead_code,
    reason = "Direct speech has no authorized transport yet; keep the gate private."
)]

use std::num::NonZeroU64;

pub(super) const MAX_TEXT: usize = 64 * 1024;
pub(super) const MAX_SEGMENTS: usize = 1024;
pub(super) const MAX_PCM_CHUNK: usize = 2 * 16_000 * 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Transport,
    Protocol,
    MissingFinal,
    /// Device stop returned but its callback never sealed the last native block.
    CaptureTimeout,
}

/// The provider stopped without confirming the end of this round. This text has
/// no insertion target or history capability; only the user can choose to copy it.
#[derive(Debug, Eq, PartialEq)]
pub struct RecoveredDraft {
    pub reason: RecoveryReason,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryReason {
    NoData,
    Deadline,
    PeerClosed,
}

pub(super) enum Event {
    Ready,
    /// A full snapshot of the current mutable tail (empty clears only that tail).
    Interim(String),
    /// The next immutable preview segment, one-based. Replaces the current tail.
    /// Not a whole-recording final and never eligible for insertion.
    Segment {
        sequence: usize,
        text: String,
    },
    /// The host's explicit whole-round result, not a segment endpoint or partial.
    Final(String),
    /// A terminal recovery, not a Final/Completed pair.
    Recovered(RecoveredDraft),
    /// The host's explicit acknowledgement after the tail, never EOF or a timeout.
    Completed,
    Error(Failure),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Output {
    Ready,
    Interim(String),
    Segment {
        sequence: usize,
        text: String,
    },
    /// The final is held; no text can leave the gate until Completed.
    Final,
    Completed(Option<String>),
    Recovered(RecoveredDraft),
    Error(Failure),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Finish {
    Drain,
    Abort,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Notice {
    pub run: NonZeroU64,
    pub output: Output,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Connecting,
    Recording,
    Draining,
    Closed,
}

/// The existing recorder supplies canonical 16 kHz mono PCM16LE. This view
/// admits an already converted chunk; it never copies audio or reads a file.
pub(super) struct Pcm16Le<'a>(&'a [u8]);

impl<'a> Pcm16Le<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Option<Self> {
        (!bytes.is_empty() && bytes.len() <= MAX_PCM_CHUNK && bytes.len() % 2 == 0)
            .then_some(Self(bytes))
    }

    pub(super) fn as_bytes(&self) -> &'a [u8] {
        self.0
    }
}

/// Own one gate on the recording-session coordinator. The coordinator must
/// use a new id each time, cancel before fallback, and recheck generation and
/// focus at actual desktop delivery, as with the existing capture path.
pub(super) struct Gate {
    run: NonZeroU64,
    language: String,
    phase: Phase,
    final_text: Option<String>,
    committed_segments: usize,
    committed_bytes: usize,
    preroll_limit: usize,
    preroll: Vec<u8>,
}

impl Gate {
    pub(super) fn start(run: NonZeroU64, language: &str, preroll_seconds: u8) -> Option<Self> {
        // A shape check, not a claim that the chosen service supports a locale.
        let mut parts = language.split('-');
        let primary = parts.next()?;
        if !(2..=3).contains(&primary.len())
            || !primary.bytes().all(|b| b.is_ascii_alphabetic())
            || language.len() > 35
            || !parts
                .all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return None;
        }
        Some(Self {
            run,
            language: language.into(),
            phase: Phase::Connecting,
            final_text: None,
            committed_segments: 0,
            committed_bytes: 0,
            preroll_limit: usize::from(preroll_seconds) * 16_000 * 2,
            preroll: Vec::new(),
        })
    }

    pub(super) fn language(&self) -> &str {
        &self.language
    }

    /// Returns true if this chunk was queued before Ready. Other phases/rounds never buffer.
    pub(super) fn buffer_connecting(
        &mut self,
        run: NonZeroU64,
        pcm: &Pcm16Le<'_>,
    ) -> Result<bool, Failure> {
        if run != self.run || self.phase != Phase::Connecting {
            return Ok(false);
        }
        if pcm.as_bytes().len() > self.preroll_limit - self.preroll.len() {
            self.close();
            return Err(Failure::Transport);
        }
        self.preroll.extend_from_slice(pcm.as_bytes());
        Ok(true)
    }

    pub(super) fn take_preroll(&mut self, run: NonZeroU64) -> Option<Vec<u8>> {
        (run == self.run && self.phase == Phase::Recording && !self.preroll.is_empty())
            .then(|| std::mem::take(&mut self.preroll))
    }

    pub(super) fn push_audio<'a>(&self, run: NonZeroU64, pcm: Pcm16Le<'a>) -> Option<&'a [u8]> {
        (run == self.run && self.phase == Phase::Recording && self.preroll.is_empty())
            .then(|| pcm.as_bytes())
    }

    /// Admit the active round's finish only after its capture tail was sent.
    /// Releasing before Ready means abort the connection rather than drain it.
    pub(super) fn finish(&mut self, run: NonZeroU64) -> Option<Finish> {
        if run != self.run {
            return None;
        }
        match self.phase {
            Phase::Recording => {
                self.phase = Phase::Draining;
                Some(Finish::Drain)
            }
            Phase::Connecting => {
                self.close();
                Some(Finish::Abort)
            }
            Phase::Draining | Phase::Closed => None,
        }
    }

    /// True allows its caller to cancel I/O belonging to this same round only.
    pub(super) fn cancel(&mut self, run: NonZeroU64) -> bool {
        if run != self.run || self.phase == Phase::Closed {
            return false;
        }
        self.close();
        true
    }

    fn close(&mut self) {
        self.phase = Phase::Closed;
        self.final_text = None;
        self.committed_segments = 0;
        self.committed_bytes = 0;
        self.preroll = Vec::new();
    }

    fn fail(&mut self, why: Failure) -> Option<Output> {
        self.close();
        Some(Output::Error(why))
    }

    pub(super) fn event(&mut self, run: NonZeroU64, event: Event) -> Option<Notice> {
        self.accept(run, event).map(|output| Notice { run, output })
    }

    fn accept(&mut self, run: NonZeroU64, event: Event) -> Option<Output> {
        if run != self.run || self.phase == Phase::Closed {
            return None;
        }
        match (self.phase, event) {
            (Phase::Connecting, Event::Ready) => {
                self.phase = Phase::Recording;
                Some(Output::Ready)
            }
            (Phase::Recording | Phase::Draining, Event::Interim(text))
                if self.final_text.is_none() =>
            {
                if text.len() > MAX_TEXT - self.committed_bytes {
                    return self.fail(Failure::Protocol);
                }
                Some(Output::Interim(text))
            }
            (Phase::Recording | Phase::Draining, Event::Segment { sequence, text })
                if self.final_text.is_none() =>
            {
                // Never rewrite a published prefix, nor invent a missing segment. The host
                // may still provide the next exact sequence and an independent whole final.
                if sequence != self.committed_segments + 1 {
                    return None;
                }
                if sequence > MAX_SEGMENTS
                    || text.len() > MAX_TEXT - self.committed_bytes
                    || text.trim().is_empty()
                {
                    return self.fail(Failure::Protocol);
                }
                self.committed_segments = sequence;
                self.committed_bytes += text.len();
                Some(Output::Segment { sequence, text })
            }
            (Phase::Draining, Event::Final(text)) => {
                if text.len() > MAX_TEXT || self.final_text.as_ref().is_some_and(|old| *old != text)
                {
                    return self.fail(Failure::Protocol);
                }
                if self.final_text.is_some() {
                    return None;
                }
                self.final_text = Some(text);
                Some(Output::Final)
            }
            (Phase::Draining, Event::Recovered(draft)) => {
                if draft.text.len() > MAX_TEXT || self.final_text.is_some() {
                    return self.fail(Failure::Protocol);
                }
                self.close();
                Some(Output::Recovered(draft))
            }
            (Phase::Draining, Event::Completed) => {
                let Some(text) = self.final_text.take() else {
                    return self.fail(Failure::MissingFinal);
                };
                self.close();
                Some(Output::Completed((!text.trim().is_empty()).then_some(text)))
            }
            (_, Event::Completed) => self.fail(Failure::Protocol),
            (_, Event::Error(why)) => self.fail(why),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Gate {
        fn observed(&mut self, run: NonZeroU64, event: Event) -> Option<Output> {
            self.event(run, event).map(|notice| {
                assert_eq!(notice.run, run);
                notice.output
            })
        }
    }

    fn id(n: u64) -> NonZeroU64 {
        NonZeroU64::new(n).unwrap()
    }

    fn gate() -> Gate {
        Gate::start(id(1), "zh-TW", 1).unwrap()
    }

    #[test]
    fn recovery_is_terminal_round_scoped_and_never_becomes_a_confirmed_final() {
        let recovered = || Event::Recovered(RecoveredDraft {
            reason: RecoveryReason::NoData,
            text: "draft".into(),
        });
        let mut gate = gate();
        gate.observed(id(1), Event::Ready);
        gate.finish(id(1));
        assert_eq!(gate.observed(id(2), recovered()), None);
        assert!(matches!(gate.observed(id(1), recovered()), Some(Output::Recovered(_))));
        assert_eq!(gate.observed(id(1), Event::Final("late".into())), None);
        assert_eq!(gate.observed(id(1), Event::Completed), None);
        assert_eq!(gate.observed(id(1), recovered()), None);
    }

    #[test]
    fn full_preroll_fails_closed_without_dropping_the_first_sample() {
        let mut gate = Gate::start(id(1), "en", 4).unwrap();
        let second = [1; 32_000];
        for _ in 0..4 {
            assert_eq!(gate.buffer_connecting(id(1), &Pcm16Le::new(&second).unwrap()), Ok(true));
        }
        assert_eq!(
            gate.buffer_connecting(id(1), &Pcm16Le::new(&[2, 0]).unwrap()),
            Err(Failure::Transport)
        );
        assert!(gate.observed(id(1), Event::Ready).is_none());
        assert!(gate.take_preroll(id(1)).is_none());
    }

    #[test]
    fn ready_and_finish_fence_audio_and_accept_one_explicit_completion() {
        let mut gate = gate();
        assert_eq!(gate.language(), "zh-TW");
        let bytes = [0_u8, 0, 0xff, 0xff];
        assert_eq!(gate.push_audio(id(1), Pcm16Le::new(&bytes).unwrap()), None);
        assert_eq!(gate.observed(id(2), Event::Ready), None);
        assert_eq!(gate.observed(id(1), Event::Ready), Some(Output::Ready));
        assert_eq!(gate.observed(id(1), Event::Ready), None);
        assert_eq!(gate.push_audio(id(2), Pcm16Le::new(&bytes).unwrap()), None);
        assert_eq!(
            gate.push_audio(id(1), Pcm16Le::new(&bytes).unwrap()),
            Some(&bytes[..])
        );
        assert_eq!(
            gate.observed(id(1), Event::Interim("測".into())),
            Some(Output::Interim("測".into()))
        );
        assert_eq!(gate.observed(id(1), Event::Final("early".into())), None);
        assert_eq!(gate.finish(id(1)), Some(Finish::Drain));
        assert_eq!(gate.finish(id(1)), None);
        assert_eq!(gate.push_audio(id(1), Pcm16Le::new(&bytes).unwrap()), None);
        assert_eq!(gate.observed(id(2), Event::Final("other".into())), None);
        assert_eq!(
            gate.observed(id(1), Event::Final("測試".into())),
            Some(Output::Final)
        );
        assert_eq!(gate.observed(id(1), Event::Final("測試".into())), None);
        assert_eq!(gate.observed(id(1), Event::Interim("late".into())), None);
        assert_eq!(gate.observed(id(2), Event::Completed), None);
        assert_eq!(
            gate.observed(id(1), Event::Completed),
            Some(Output::Completed(Some("測試".into())))
        );
        assert_eq!(gate.observed(id(1), Event::Completed), None);
    }

    #[test]
    fn cancellation_closes_connecting_recording_and_draining_rounds() {
        let mut warming = gate();
        assert_eq!(warming.finish(id(1)), Some(Finish::Abort));
        assert_eq!(warming.observed(id(1), Event::Ready), None);
        for drain in [false, true] {
            let mut gate = gate();
            gate.observed(id(1), Event::Ready);
            if drain {
                assert_eq!(gate.finish(id(1)), Some(Finish::Drain));
                gate.observed(id(1), Event::Final("withhold".into()));
            }
            assert!(gate.cancel(id(1)));
            for stale in [
                Event::Ready,
                Event::Interim("late".into()),
                Event::Final("late".into()),
                Event::Completed,
                Event::Error(Failure::Transport),
            ] {
                assert_eq!(gate.observed(id(1), stale), None);
            }
            assert_eq!(gate.finish(id(1)), None);
        }
    }

    #[test]
    fn interim_is_not_final_and_transport_loss_cannot_deliver_buffered_text() {
        let mut partial = gate();
        partial.observed(id(1), Event::Ready);
        partial.observed(id(1), Event::Interim("preview".into()));
        assert_eq!(partial.finish(id(1)), Some(Finish::Drain));
        assert_eq!(
            partial.observed(id(1), Event::Completed),
            Some(Output::Error(Failure::MissingFinal))
        );

        let mut lost = gate();
        lost.observed(id(1), Event::Ready);
        assert_eq!(lost.finish(id(1)), Some(Finish::Drain));
        lost.observed(id(1), Event::Final("withhold".into()));
        assert_eq!(
            lost.observed(id(1), Event::Error(Failure::Transport)),
            Some(Output::Error(Failure::Transport))
        );
        assert_eq!(lost.observed(id(1), Event::Completed), None);
    }

    #[test]
    fn rejects_conflicting_round_results_and_accepts_explicit_silence_without_text() {
        let mut conflict = gate();
        conflict.observed(id(1), Event::Ready);
        assert_eq!(conflict.finish(id(1)), Some(Finish::Drain));
        conflict.observed(id(1), Event::Final("one".into()));
        assert_eq!(
            conflict.observed(id(1), Event::Final("two".into())),
            Some(Output::Error(Failure::Protocol))
        );
        assert_eq!(conflict.observed(id(1), Event::Completed), None);

        let mut silent = gate();
        silent.observed(id(1), Event::Ready);
        assert_eq!(silent.finish(id(1)), Some(Finish::Drain));
        silent.observed(id(1), Event::Final(" ".into()));
        assert_eq!(
            silent.observed(id(1), Event::Completed),
            Some(Output::Completed(None))
        );
    }

    #[test]
    fn late_stop_or_cancel_cannot_touch_the_next_round() {
        let mut next = Gate::start(id(2), "zh-TW", 1).unwrap();
        assert_eq!(next.finish(id(1)), None);
        assert!(!next.cancel(id(1)));
        assert_eq!(next.observed(id(2), Event::Ready), Some(Output::Ready));
        let pcm = [0, 1];
        assert_eq!(next.finish(id(1)), None);
        assert!(!next.cancel(id(1)));
        assert_eq!(
            next.push_audio(id(2), Pcm16Le::new(&pcm).unwrap()),
            Some(&pcm[..])
        );

        assert_eq!(next.finish(id(2)), Some(Finish::Drain));
        assert_eq!(
            next.observed(id(2), Event::Final("current".into())),
            Some(Output::Final)
        );
        assert_eq!(next.finish(id(1)), None);
        assert!(!next.cancel(id(1)));
        assert_eq!(
            next.observed(id(2), Event::Completed),
            Some(Output::Completed(Some("current".into())))
        );
        assert!(!next.cancel(id(2)));
    }

    #[test]
    fn bounds_locale_pcm_and_text_and_rejects_early_completed() {
        for lang in [
            "",
            "zh--TW",
            "x",
            "en\n",
            "中文",
            "en-longer-than-an-allowed-locale-here",
        ] {
            assert!(Gate::start(id(1), lang, 1).is_none());
        }
        assert!(Pcm16Le::new(&[]).is_none());
        assert!(Pcm16Le::new(&[0]).is_none());
        assert!(Pcm16Le::new(&vec![0; MAX_PCM_CHUNK + 2]).is_none());
        let mut big = gate();
        big.observed(id(1), Event::Ready);
        assert_eq!(
            big.observed(id(1), Event::Interim("x".repeat(MAX_TEXT + 1))),
            Some(Output::Error(Failure::Protocol))
        );
        let mut early = gate();
        assert_eq!(
            early.observed(id(1), Event::Completed),
            Some(Output::Error(Failure::Protocol))
        );
    }

    #[test]
    fn bounds_stable_preview_count_and_shared_bytes() {
        let event = |sequence, text: &str| Event::Segment {
            sequence,
            text: text.into(),
        };
        let mut ready = gate();
        ready.observed(id(1), Event::Ready);
        for sequence in 1..=MAX_SEGMENTS {
            assert!(matches!(
                ready.observed(id(1), event(sequence, "x")),
                Some(Output::Segment { sequence: got, .. }) if got == sequence
            ));
        }
        assert_eq!(
            ready.observed(id(1), event(MAX_SEGMENTS + 1, "x")),
            Some(Output::Error(Failure::Protocol))
        );

        let mut ready = gate();
        ready.observed(id(1), Event::Ready);
        let prefix = "x".repeat(MAX_TEXT - 3);
        assert!(matches!(
            ready.observed(id(1), event(1, &prefix)),
            Some(Output::Segment { .. })
        ));
        assert_eq!(
            ready.observed(id(1), Event::Interim("聽".into())),
            Some(Output::Interim("聽".into()))
        );
        assert_eq!(
            ready.observed(id(1), Event::Interim("聽字".into())),
            Some(Output::Error(Failure::Protocol))
        );
        assert_eq!(ready.observed(id(1), Event::Completed), None);
    }

    #[test]
    fn a_stable_segment_never_substitutes_for_the_whole_final() {
        let mut ready = gate();
        ready.observed(id(1), Event::Ready);
        let stable = ready.observed(
            id(1),
            Event::Segment {
                sequence: 1,
                text: "僅有段落".into(),
            },
        );
        assert!(matches!(stable, Some(Output::Segment { .. })));
        assert_eq!(ready.finish(id(1)), Some(Finish::Drain));
        assert_eq!(
            ready.observed(id(1), Event::Completed),
            Some(Output::Error(Failure::MissingFinal))
        );
    }
}
