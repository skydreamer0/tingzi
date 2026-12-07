//! B2 provider boundary. Keep provider I/O separate from capture, round admission and delivery.
//! The loopback QA crate explicitly injects its own transport; the installed app does not.
#![allow(
    dead_code,
    reason = "No eligible production B2 provider is registered yet."
)]

use super::session::{Event, Failure, Finish, Gate, Notice, Output, Pcm16Le, MAX_PCM_CHUNK};
use std::{num::NonZeroU64, task::Poll};

/// Exactly one connection and provider session per round. Translate wire events here rather
/// than in capture or the desktop. The session ID must come from a verified provider-session
/// binding, not be overwritten with the current local ID just because an event arrived.
pub(super) trait Transport {
    /// Check cancellation/time limits even while queuing pre-Ready audio in memory.
    fn check(&mut self) -> Result<(), Failure>;
    /// Reads at most one event without waiting for a new frame.
    fn poll(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure>;
    /// Waits for I/O, cancellation or an absolute deadline; ordinary recording silence is not EOF.
    fn wait(&mut self) -> Result<(), Failure>;
    /// Updates any transport phase deadline (e.g., Ready -> recording), without publishing text.
    fn ready(&mut self);
    fn send_pcm(&mut self, bytes: &[u8]) -> Result<(), Failure>;
    fn end_audio(&mut self) -> Result<(), Failure>;
    /// Business completion and wire closure are different. A transport with a closing handshake
    /// should arm it here without blocking text delivery and let its owner drive it afterwards.
    fn completed(&mut self) {}
    /// Releases local resources promptly without network I/O; does not imply a peer close receipt.
    /// Must also be safe after an already finished close handshake. Must not drain on
    /// cancellation, try another engine, or cause redelivery.
    /// A provider's transport-level close receipt is separate from business Completed.
    fn close(&mut self);
    /// Drive optional bounded peer-close I/O after handing off the result.
    fn finish_close(&mut self) {}
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn check(&mut self) -> Result<(), Failure> {
        (**self).check()
    }
    fn poll(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure> {
        (**self).poll()
    }
    fn wait(&mut self) -> Result<(), Failure> {
        (**self).wait()
    }
    fn ready(&mut self) {
        (**self).ready()
    }
    fn send_pcm(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        (**self).send_pcm(bytes)
    }
    fn end_audio(&mut self) -> Result<(), Failure> {
        (**self).end_audio()
    }
    fn completed(&mut self) {
        (**self).completed()
    }
    fn close(&mut self) {
        (**self).close()
    }
    fn finish_close(&mut self) {
        (**self).finish_close()
    }
}

/// An input-side owner combines an already authorized transport with the single shared Gate.
/// Outputs pass through the existing preview/confirmation projection, not directly to a field.
pub(super) struct Adapter<T: Transport> {
    id: NonZeroU64,
    gate: Gate,
    transport: T,
}

impl<T: Transport> Adapter<T> {
    pub(super) fn new(id: NonZeroU64, language: &str, transport: T) -> Result<Self, Failure> {
        Self::with_preroll(id, language, transport, 1)
    }

    pub(super) fn with_preroll(
        id: NonZeroU64,
        language: &str,
        transport: T,
        seconds: u8,
    ) -> Result<Self, Failure> {
        Ok(Self {
            id,
            gate: Gate::start(id, language, seconds).ok_or(Failure::Protocol)?,
            transport,
        })
    }

    pub(super) fn id(&self) -> NonZeroU64 {
        self.id
    }

    pub(super) fn transport(&mut self) -> &mut T {
        &mut self.transport
    }

    pub(crate) fn finish_close(&mut self) {
        self.transport.finish_close();
    }

    fn fail(&mut self, why: Failure) -> Failure {
        self.cancel();
        why
    }

    pub(super) fn audio(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.transport.check().map_err(|why| self.fail(why))?;
        let pcm = Pcm16Le::new(bytes).ok_or_else(|| self.fail(Failure::Protocol))?;
        match self.gate.buffer_connecting(self.id, &pcm) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(why) => return Err(self.fail(why)),
        }
        let accepted = self
            .gate
            .push_audio(self.id, pcm)
            .ok_or_else(|| self.fail(Failure::Protocol))?;
        self.transport
            .send_pcm(accepted)
            .map_err(|why| self.fail(why))
    }

    /// Call only after capture has stopped and its final PCM has been synchronously sent.
    /// If the provider never reached Ready, releasing the control aborts instead.
    pub(super) fn stop_after_tail(&mut self) -> Result<(), Failure> {
        match self.gate.finish(self.id) {
            Some(Finish::Drain) => self.transport.end_audio().map_err(|why| self.fail(why)),
            Some(Finish::Abort) => {
                self.transport.close();
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub(super) fn cancel(&mut self) {
        self.gate.cancel(self.id);
        self.transport.close();
    }

    pub(super) fn receive(&mut self) -> Result<Option<Notice>, Failure> {
        loop {
            if let Poll::Ready(notice) = self.poll()? {
                return Ok(notice);
            }
            self.transport.wait().map_err(|why| self.fail(why))?;
        }
    }

    pub(super) fn poll(&mut self) -> Result<Poll<Option<Notice>>, Failure> {
        let value = self.transport.poll().map_err(|why| self.fail(why))?;
        let (round, event) = match value {
            Poll::Pending => return Ok(Poll::Pending),
            Poll::Ready(None) => return Ok(Poll::Ready(None)),
            Poll::Ready(Some(value)) => value,
        };
        let notice = self.gate.event(round, event);
        match notice.as_ref().map(|n| &n.output) {
            Some(Output::Ready) => {
                self.transport.ready();
                if let Some(bytes) = self.gate.take_preroll(round) {
                    // A valid connection window can contain more than one legal wire packet.
                    for packet in bytes.chunks(MAX_PCM_CHUNK) {
                        self.transport
                            .send_pcm(packet)
                            .map_err(|why| self.fail(why))?;
                    }
                }
            }
            Some(Output::Error(why)) => return Err(self.fail(*why)),
            Some(Output::Completed(_) | Output::Recovered(_)) => self.transport.completed(),
            _ => {}
        }
        Ok(Poll::Ready(notice))
    }
}
