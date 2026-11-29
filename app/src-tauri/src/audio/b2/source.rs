//! A bounded, single-source handoff. Neither side opens a microphone or a transport.

use super::super::pcm::mono_frames;
use super::{B2Audio, Error as PcmError};
use std::sync::{
    atomic::{AtomicU8, Ordering::SeqCst},
    mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError},
    Arc,
};

const CAPTURING: u8 = 0;
const STOPPING: u8 = 1;
const SEALED: u8 = 2;
const FINISHED: u8 = 3;
const FRAMES: usize = 512;

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceFailure {
    Format = 4,
    Backpressure,
    DeviceLost,
    MissingStop,
    Cancelled,
}

#[derive(Clone)]
pub(crate) struct Control(Arc<AtomicU8>);

impl Control {
    /// Ask the capture owner to stop and drop its stream. The worker may flush only after
    /// the producer has actually gone away, not merely because a user pressed Stop.
    pub(crate) fn request_stop(&self) {
        let _ = self.0.compare_exchange(CAPTURING, STOPPING, SeqCst, SeqCst);
    }

    pub(crate) fn device_lost(&self) {
        self.fail(SourceFailure::DeviceLost);
    }

    pub(crate) fn cancel(&self) {
        self.fail(SourceFailure::Cancelled);
    }

    fn fail(&self, why: SourceFailure) {
        let mut state = self.0.load(SeqCst);
        while state <= SEALED {
            match self
                .0
                .compare_exchange_weak(state, why as u8, SeqCst, SeqCst)
            {
                Ok(_) => return,
                Err(now) => state = now,
            }
        }
    }

    fn failure(&self) -> Option<SourceFailure> {
        use SourceFailure::*;
        match self.0.load(SeqCst) {
            CAPTURING | STOPPING | SEALED | FINISHED => None,
            4 => Some(Format),
            5 => Some(Backpressure),
            6 => Some(DeviceLost),
            7 => Some(MissingStop),
            _ => Some(Cancelled),
        }
    }

    fn source_closed(&self) {
        // Linearize before SyncSender::drop, so a late Stop cannot turn a lost source
        // into an expected EOF even if the worker hasn't polled the queue yet.
        let mut state = self.0.load(SeqCst);
        loop {
            let next = match state {
                CAPTURING => SourceFailure::MissingStop as u8,
                STOPPING => SEALED,
                _ => return,
            };
            match self.0.compare_exchange_weak(state, next, SeqCst, SeqCst) {
                Ok(_) => return,
                Err(now) => state = now,
            }
        }
    }

    fn complete(&self) -> Result<(), SourceFailure> {
        // Commit only after the tail sink returns. A cancellation winning this race
        // must prevent a successful stop even if the sink has accepted those bytes.
        self.0
            .compare_exchange(SEALED, FINISHED, SeqCst, SeqCst)
            .map(|_| ())
            .map_err(|_| self.failure().unwrap_or(SourceFailure::MissingStop))
    }
}

struct Block {
    samples: [f32; FRAMES],
    len: usize,
}

pub(crate) struct Feed {
    channels: usize,
    send: SyncSender<Block>,
    control: Control,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.control.source_closed();
    }
}

pub(crate) struct Drain {
    receive: Option<Receiver<Block>>,
    audio: B2Audio,
    control: Control,
}

/// At most 250 ms in full blocks (one extra rounding block); small callbacks can reach the
/// slot limit earlier. Both socket writes and resampling stay off the capture callback.
pub(crate) fn handoff(rate: u32, channels: u16) -> Option<(Feed, Drain, Control)> {
    if channels == 0 {
        return None;
    }
    let audio = B2Audio::new(rate)?;
    let control = Control(Arc::new(AtomicU8::new(CAPTURING)));
    let (send, receive) = sync_channel((rate as usize).div_ceil(4 * FRAMES));
    Some((
        Feed {
            channels: usize::from(channels),
            send,
            control: control.clone(),
        },
        Drain {
            receive: Some(receive),
            audio,
            control: control.clone(),
        },
        control,
    ))
}

impl Feed {
    /// Accept a complete interleaved callback with the chosen stream's immutable channel layout.
    /// Convert with the capture site's normalization rule. No I/O, allocation or capacity wait.
    pub(crate) fn callback<T: Copy>(&mut self, input: &[T], normalize: impl Fn(T) -> f32) {
        if self.control.0.load(SeqCst) != CAPTURING {
            return;
        }
        if input.len() % self.channels != 0 {
            self.control.fail(SourceFailure::Format);
            return;
        }
        for part in input.chunks(FRAMES * self.channels) {
            let len = part.len() / self.channels;
            let mut block = Block {
                samples: [0.0; FRAMES],
                len,
            };
            for (out, sample) in block.samples.iter_mut().zip(mono_frames(
                part.iter().copied().map(&normalize),
                self.channels,
            )) {
                *out = sample;
            }
            if let Err(why) = self.send.try_send(block) {
                self.control.fail(match why {
                    TrySendError::Full(_) => SourceFailure::Backpressure,
                    TrySendError::Disconnected(_) => SourceFailure::MissingStop,
                });
                return;
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum DrainError<E> {
    Source(SourceFailure),
    InvalidPcm,
    Sink(E),
}

impl<E> From<PcmError<Self>> for DrainError<E> {
    fn from(error: PcmError<Self>) -> Self {
        match error {
            PcmError::Sink(reason) => reason,
            _ => Self::InvalidPcm,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Waiting,
    Consumed(usize),
    Finished,
    Closed,
}

impl Drain {
    /// Poll from the existing worker. A source failure discards all queued blocks and pending
    /// PCM. No transition after loss emits a short packet or reports a normal end.
    pub(crate) fn step<E>(
        &mut self,
        mut emit: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<Step, DrainError<E>> {
        let Some(receive) = &self.receive else {
            return Ok(Step::Closed);
        };
        if let Some(failure) = self.control.failure() {
            self.disconnect();
            return Err(DrainError::Source(failure));
        }
        let control = &self.control;
        let mut guarded = |packet: &[u8]| {
            if let Some(failure) = control.failure() {
                return Err(DrainError::Source(failure));
            }
            emit(packet).map_err(DrainError::Sink)
        };
        let result = match receive.try_recv() {
            Ok(block) => self
                .audio
                .push_mono(&block.samples[..block.len], guarded)
                .map(|()| Step::Consumed(block.len))
                .map_err(DrainError::from),
            Err(TryRecvError::Empty) => Ok(Step::Waiting),
            Err(TryRecvError::Disconnected) if self.control.0.load(SeqCst) == SEALED => self
                .audio
                .finish(&mut guarded)
                .map_err(DrainError::from)
                .and_then(|()| control.complete().map_err(DrainError::Source))
                .map(|()| Step::Finished),
            Err(TryRecvError::Disconnected) => {
                let failure = self.control.failure().unwrap_or(SourceFailure::MissingStop);
                self.control.fail(failure);
                Err(DrainError::Source(failure))
            }
        };
        if result.is_err() {
            // Preserve any specific source failure; otherwise stop feeding a failed worker.
            self.control.cancel();
        }
        if matches!(result, Ok(Step::Finished) | Err(_)) {
            self.disconnect();
        }
        result
    }

    fn disconnect(&mut self) {
        self.receive.take();
        self.audio.cancel();
    }
}
