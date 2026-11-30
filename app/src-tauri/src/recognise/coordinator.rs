//! One worker owns the input, provider round and original insertion target together. The
//! desktop must establish provider eligibility before opening I/O. No provider is registered
//! for Claude Max; QA supplies its own explicitly, never as a fallback for the installed app.
#![allow(dead_code, reason = "No eligible product provider is registered yet.")]

use super::controls::{Controls, Status};
use super::presentation::ConfirmedText;
use super::session::{Failure, Notice};
use crate::audio::b2::source::{Drain, DrainError, SourceFailure, Step};
use std::{num::NonZeroU64, task::Poll, time::Instant};

/// The provider binds this local generation to exactly one service-side session. A previous
/// connection, unrelated transcript or transport EOF cannot complete the new recording.
pub trait Provider {
    type Round: ProviderRound;
    /// Validate local readiness/options without starting capture, a session or network I/O.
    fn preflight(&self, language: &str) -> Result<(), Failure>;
    fn open(&self, generation: NonZeroU64, language: &str) -> Result<Self::Round, Failure>;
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
    pub delivery: Option<(T, ConfirmedText)>,
    pub round: R,
}

struct Active<C, R> {
    capture: Option<C>,
    drain: Option<Drain>,
    wire: R,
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

    /// Confirm eligibility before capture or dial. Start capture before the handshake so
    /// connection setup cannot silently drop the user's onset. The bounded source reports
    /// overflow if the provider blocks too long; that round aborts rather than transcribing
    /// a truncated utterance. Call on the owner worker, not the UI thread.
    pub(crate) fn begin<P: Provider<Round = R>>(
        &mut self,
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
        let id = self.ui.begin(target, held_since).ok_or(StartError::Busy)?;
        provider.preflight(language).map_err(|why| {
            self.ui.fail(id, why);
            StartError::Failed(why)
        })?;
        let (source, drain) = open_capture().map_err(|why| {
            self.ui.fail(id, why);
            StartError::Failed(why)
        })?;
        let wire = match provider.open(id, language) {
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
            wire,
        });
        Ok(id)
    }

    /// Only the current round's owner can feed or reconfigure its in-process test source.
    pub(crate) fn capture_mut(&mut self, id: NonZeroU64) -> Option<&mut C> {
        (self.ui.active() == Some(id)).then_some(())?;
        self.live.as_mut()?.capture.as_mut()
    }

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
        if let Some(source) = self.live.as_mut().and_then(|r| r.capture.take()) {
            source.stop();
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
        if self.ui.active() != Some(id) {
            return Ok(Step::Closed);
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
            live.wire
                .stop_after_tail()
                .map_err(|why| self.fail(id, why))?;
            self.ui.stop(id);
        }
        Ok(step)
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
        let next = live.wire.next(wait).map_err(|why| self.fail(id, why))?;
        let Poll::Ready(Some(notice)) = next else {
            return Ok(None);
        };
        let delivery = self.ui.observe(notice);
        if let Status::Failed(why) = self.ui.status {
            return Err(self.fail(id, why));
        }
        if self.ui.status == Status::Finished {
            let live = self.live.take().unwrap();
            return Ok(Some(Completion {
                delivery,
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
