//! One worker owns the input, provider round and original insertion target together. The
//! desktop verifies the selected provider before opening I/O. The B2 candidate
//! uses this for opted-in Claude rounds; QA uses its own provider, never a production fallback.

use super::controls::{Controls, RoundEnd, Status};
use super::session::{Failure, Notice};
use crate::audio::b2::source::{Drain, DrainError, SourceFailure, Step};
use std::{
    num::NonZeroU64,
    task::Poll,
    time::{Duration, Instant},
};

// The native ring holds only 250 ms. Stop must not leave a recording stuck for the full
// service timeout if a device backend keeps its callback/producer alive after stream drop.
pub(crate) const SOURCE_CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The provider binds this local generation to exactly one service-side session. A previous
/// connection, unrelated transcript or transport EOF cannot complete the new recording.
pub trait Provider {
    type Round: ProviderRound;
    /// Validate local readiness/options without starting capture, a session or network I/O.
    fn preflight(&self, language: &str) -> Result<(), Failure>;
    /// Return a pollable round promptly. Move any slow work to the bounded opener,
    /// not the thread draining the 250 ms native input ring.
    fn start_round(&self, generation: NonZeroU64, language: &str) -> Result<Self::Round, Failure>;
}

/// Provider implementations must pass events through the existing Adapter/Gate, including
/// confirmation of the final. A read error/timeout terminates the round, never delivers a draft.
pub trait ProviderRound {
    fn audio(&mut self, pcm16le: &[u8]) -> Result<(), Failure>;
    fn stop_after_tail(&mut self) -> Result<(), Failure>;
    fn next(&mut self, wait: bool) -> Result<Poll<Option<Notice>>, Failure>;
    fn cancel(&mut self);
}

/// The producer releases its input device on either path. Only stop seals the tail for draining.
pub trait Capture {
    fn stop(self);
    fn cancel(self);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartError {
    Busy,
    Unavailable,
    Failed(Failure),
}

/// The caller can finish the bounded wire-close handshake on the returned handle after
/// publishing the text. Socket closure/EOF is never evidence of business completion.
pub struct Completion<T, R> {
    pub result: RoundEnd<T>,
    pub round: R,
}

struct Active<C, R> {
    capture: Option<C>,
    drain: Option<Drain>,
    wire: R,
    tail_deadline: Option<Instant>,
}

pub struct Coordinator<T, C: Capture, R: ProviderRound> {
    ui: Controls<T>,
    live: Option<Active<C, R>>,
}

impl<T, C: Capture, R: ProviderRound> Default for Coordinator<T, C, R> {
    fn default() -> Self {
        Self {
            ui: Controls::default(),
            live: None,
        }
    }
}

impl<T, C: Capture, R: ProviderRound> Coordinator<T, C, R> {
    pub fn controls(&self) -> &Controls<T> {
        &self.ui
    }

    /// Loudest microphone frame since the last read, for the recording pill. Reads zero once the
    /// captured tail went to the provider, which is when the pill changes state anyway.
    pub(crate) fn take_level(&mut self) -> f32 {
        self.live
            .as_mut()
            .and_then(|active| active.drain.as_mut())
            .map_or(0.0, Drain::take_level)
    }

    /// Confirm eligibility before capture or dial. Start capture before the handshake
    /// returns Ready, then pump the native ring on this worker throughout connection setup.
    /// Both native and canonical pre-roll caps fail closed instead of clipping an onset.
    #[allow(dead_code, reason = "Used by the separate B2 loopback QA crate.")]
    pub(crate) fn begin<P: Provider<Round = R>>(
        &mut self,
        provider: Option<&P>,
        target: T,
        held_since: Option<Instant>,
        language: &str,
        open_capture: impl FnOnce() -> Result<(C, Drain), Failure>,
    ) -> Result<NonZeroU64, StartError> {
        let id = self.ui.next_id().ok_or(StartError::Busy)?;
        self.begin_at(id, provider, target, held_since, language, open_capture)
    }

    /// Native callers supply the app-wide generation mirrored by the focus/delivery fence.
    pub(crate) fn begin_at<P: Provider<Round = R>>(
        &mut self,
        id: NonZeroU64,
        provider: Option<&P>,
        target: T,
        held_since: Option<Instant>,
        language: &str,
        open_capture: impl FnOnce() -> Result<(C, Drain), Failure>,
    ) -> Result<NonZeroU64, StartError> {
        if self.live.is_some() {
            return Err(StartError::Busy);
        }
        let provider = provider.ok_or(StartError::Unavailable)?;
        self.ui
            .begin_at(id, target, held_since)
            .ok_or(StartError::Busy)?;
        provider.preflight(language).map_err(|why| {
            self.ui.fail(id, why);
            StartError::Failed(why)
        })?;
        let (source, drain) = open_capture().map_err(|why| {
            self.ui.fail(id, why);
            StartError::Failed(why)
        })?;
        let wire = match provider.start_round(id, language) {
            Ok(wire) => wire,
            Err(why) => {
                source.cancel();
                self.ui.fail(id, why);
                return Err(StartError::Failed(why));
            }
        };
        self.live = Some(Active {
            capture: Some(source),
            drain: Some(drain),
            tail_deadline: None,
            wire,
        });
        Ok(id)
    }

    /// Only the current round's owner can feed or reconfigure its in-process test source.
    #[allow(dead_code, reason = "Used by the separate B2 loopback QA crate.")]
    pub(crate) fn capture_mut(&mut self, id: NonZeroU64) -> Option<&mut C> {
        (self.ui.active() == Some(id)).then_some(())?;
        self.live.as_mut()?.capture.as_mut()
    }

    #[allow(dead_code, reason = "Used by the separate B2 loopback QA crate.")]
    pub fn release_stops(&mut self, id: NonZeroU64, at: Instant) -> bool {
        self.ui.active() == Some(id) && self.ui.release_stops(at)
    }

    /// Release before Ready aborts. After Ready the device is closed first; eventual
    /// Step::Finished, not the UI gesture, sends the end-of-audio marker.
    pub fn stop(&mut self, id: NonZeroU64) {
        if self.ui.active() != Some(id) {
            return;
        }
        if self.ui.status == Status::Connecting {
            self.cancel(id);
            return;
        }
        self.stop_preserving_preroll(id);
    }

    /// The Claude product finalizes even when the key is released during the handshake.
    /// Stop input now. End-of-audio requires *both* a drained device and provider Ready.
    pub(crate) fn stop_preserving_preroll(&mut self, id: NonZeroU64) {
        if self.ui.active() != Some(id) {
            return;
        }
        if let Some(live) = &mut self.live {
            if let Some(source) = live.capture.take() {
                source.stop();
                live.tail_deadline = Some(Instant::now() + SOURCE_CLOSE_WAIT);
            }
        }
    }

    pub fn cancel(&mut self, id: NonZeroU64) {
        if self.ui.active() == Some(id) {
            self.ui.cancel(id);
            self.abort_resources();
        }
    }

    fn abort_resources(&mut self) {
        if let Some(mut live) = self.live.take() {
            if let Some(capture) = live.capture.take() {
                capture.cancel();
            }
            live.wire.cancel();
        }
    }

    fn fail(&mut self, id: NonZeroU64, why: Failure) -> Failure {
        self.ui.fail(id, why);
        self.abort_resources();
        why
    }

    /// Bounded to one native block so that audio cannot starve cancellation or network events.
    pub(crate) fn pump(&mut self, id: NonZeroU64) -> Result<Step, Failure> {
        self.pump_at(id, Instant::now())
    }

    pub(crate) fn pump_at(&mut self, id: NonZeroU64, now: Instant) -> Result<Step, Failure> {
        if self.ui.active() != Some(id) {
            return Ok(Step::Closed);
        }
        if self
            .live
            .as_ref()
            .and_then(|r| r.tail_deadline)
            .is_some_and(|end| now >= end)
        {
            return Err(self.fail(id, Failure::CaptureTimeout));
        }
        let live = self.live.as_mut().ok_or(Failure::Protocol)?;
        let Some(drain) = &mut live.drain else {
            return Ok(Step::Closed);
        };
        let step = drain
            .step(|pcm| live.wire.audio(pcm))
            .map_err(|err| match err {
                DrainError::Sink(e) => e,
                DrainError::Source(SourceFailure::Format) | DrainError::InvalidPcm => {
                    Failure::Protocol
                }
                DrainError::Source(_) => Failure::Transport,
            })
            .map_err(|why| self.fail(id, why))?;
        if step == Step::Finished {
            let live = self.live.as_mut().unwrap();
            live.drain = None;
            live.tail_deadline = None;
            self.finish_if_drained(id)?;
        }
        Ok(step)
    }

    fn finish_if_drained(&mut self, id: NonZeroU64) -> Result<(), Failure> {
        let live = self.live.as_mut().ok_or(Failure::Protocol)?;
        if live.drain.is_none() && self.ui.status == Status::Recording {
            live.wire.stop_after_tail().map_err(|why| self.fail(id, why))?;
            self.ui.stop(id);
        }
        Ok(())
    }

    /// Native worker integration: service both channels on every tick, so a busy socket or
    /// a quiet recording cannot starve the other. Wait/sleep between idle ticks outside the UI.
    pub(crate) fn tick(
        &mut self,
        id: NonZeroU64,
    ) -> Result<(Step, Option<Completion<T, R>>), Failure> {
        let step = self.pump(id)?;
        Ok((step, self.read(id, false)?))
    }

    /// Poll on an I/O worker, not a desktop event loop. Blocking is only appropriate while
    /// the audio worker does not need servicing (e.g. after the capture tail was drained).
    pub fn read(
        &mut self,
        id: NonZeroU64,
        wait: bool,
    ) -> Result<Option<Completion<T, R>>, Failure> {
        if self.ui.active() != Some(id) {
            return Ok(None);
        }
        let live = self.live.as_mut().ok_or(Failure::Protocol)?;
        let wait = wait && live.tail_deadline.is_none();
        let next = live.wire.next(wait).map_err(|why| self.fail(id, why))?;
        let Poll::Ready(Some(notice)) = next else {
            return Ok(None);
        };
        let terminal = self.ui.observe_round(notice);
        // Ready may be the last of the two conditions after an early stop. Observing it
        // here also guarantees the Adapter has already written the complete pre-roll.
        self.finish_if_drained(id)?;
        if let Status::Failed(why) = self.ui.status {
            return Err(self.fail(id, why));
        }
        if let Some(result) = terminal {
            let live = self.live.take().unwrap();
            return Ok(Some(Completion {
                result,
                round: live.wire,
            }));
        }
        Ok(None)
    }
}

impl<T, C: Capture, R: ProviderRound> Drop for Coordinator<T, C, R> {
    fn drop(&mut self) {
        self.abort_resources();
    }
}
