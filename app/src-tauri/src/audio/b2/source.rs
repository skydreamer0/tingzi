//! A bounded, single-source handoff. Neither side opens a microphone or a transport.

use super::{normalized_mono_frames, B2Audio, Error as PcmError};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    atomic::{AtomicU8, Ordering::SeqCst},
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
    NoAudio,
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
            9 => Some(NoAudio),
            _ => Some(Cancelled),
        }
    }

    fn source_closed(&self) {
        // Linearize before Producer::drop, so a late Stop cannot turn a lost source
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

pub(crate) struct Feed {
    channels: usize,
    send: Producer<f32>,
    control: Control,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.control.source_closed();
    }
}

pub(crate) struct Drain {
    receive: Option<Consumer<f32>>,
    audio: B2Audio,
    control: Control,
    needs_pcm: bool,
    /// Loudest frame since `take_level`, in the same -1.0..1.0 range the encoder is fed.
    level: f32,
}

/// Capacity is 250 ms of native mono frames (rounded up), independent of callback size.
/// Both socket writes and resampling stay off the capture callback.
pub(crate) fn handoff(rate: u32, channels: u16) -> Option<(Feed, Drain, Control)> {
    build_handoff(rate, channels, false)
}

/// An actual recording cannot end normally until at least one PCM sample was produced.
pub(crate) fn native_handoff(rate: u32, channels: u16) -> Option<(Feed, Drain, Control)> {
    build_handoff(rate, channels, true)
}

fn build_handoff(rate: u32, channels: u16, needs_pcm: bool) -> Option<(Feed, Drain, Control)> {
    if channels == 0 {
        return None;
    }
    let audio = B2Audio::new(rate)?;
    let control = Control(Arc::new(AtomicU8::new(CAPTURING)));
    let (send, receive) = RingBuffer::new((rate as usize).div_ceil(4));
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
            needs_pcm,
            level: 0.0,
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
        if input.is_empty() {
            return;
        }
        if self.send.is_abandoned() {
            self.control.fail(SourceFailure::MissingStop);
            return;
        }
        let count = input.len() / self.channels;
        let Ok(chunk) = self.send.write_chunk_uninit(count) else {
            self.control.fail(SourceFailure::Backpressure);
            return;
        };
        // Publish the whole callback at once: no wait, padding, or delayed partial block.
        chunk.fill_from_iter(normalized_mono_frames(
            input.iter().copied().map(normalize),
            self.channels,
        ));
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
        let Some(receive) = &mut self.receive else {
            return Ok(Step::Closed);
        };
        if let Some(failure) = self.control.failure() {
            self.disconnect();
            return Err(DrainError::Source(failure));
        }
        let control = &self.control;
        let needs_pcm = &mut self.needs_pcm;
        let mut guarded = |packet: &[u8]| {
            if let Some(failure) = control.failure() {
                return Err(DrainError::Source(failure));
            }
            emit(packet).map_err(DrainError::Sink)?;
            *needs_pcm = false;
            Ok(())
        };
        // Observe closure before polling. A producer sealing concurrently can cause
        // one extra Waiting; its last publication cannot be skipped.
        let sealed = control.0.load(SeqCst) == SEALED;
        let mut samples = [0.0; FRAMES];
        let (available, _) = receive.pop_partial_slice(&mut samples);
        let peak = available
            .iter()
            .fold(0.0f32, |loudest, sample| loudest.max(sample.abs()));
        let result = if !available.is_empty() {
            self.audio
                .push_mono(available, guarded)
                .map(|()| Step::Consumed(available.len()))
                .map_err(DrainError::from)
        } else if sealed {
            self.audio
                .finish(&mut guarded)
                .map_err(DrainError::from)
                .and_then(|()| {
                    if *needs_pcm {
                        // Record the cause before complete(); a prior cancellation or
                        // device failure still wins over empty capture.
                        control.fail(SourceFailure::NoAudio);
                    }
                    control.complete().map_err(DrainError::Source)
                })
                .map(|()| Step::Finished)
        } else {
            Ok(Step::Waiting)
        };
        self.level = self.level.max(peak);
        if result.is_err() {
            // Preserve any specific source failure; otherwise stop feeding a failed worker.
            self.control.cancel();
        }
        if matches!(result, Ok(Step::Finished) | Err(_)) {
            self.disconnect();
        }
        result
    }

    /// The floating pill moves with the microphone, and only this worker drains audio, so the
    /// level is read here rather than in the capture callback.
    pub(crate) fn take_level(&mut self) -> f32 {
        std::mem::replace(&mut self.level, 0.0)
    }

    fn disconnect(&mut self) {
        self.receive.take();
        self.audio.cancel();
    }
}
