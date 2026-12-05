//! B2's worker-side PCM framing. This module never captures a device or opens a transport.
#![allow(
    dead_code,
    reason = "The installed app does not enable B2 capture yet."
)]

use super::pcm::{mono_frames, s16le, Grid, TARGET_RATE};

#[path = "b2/source.rs"]
pub(crate) mod source;

/// For interleaved B2 audio, silence invalid channels before averaging, without
/// removing their positions or changing the gain of healthy channels.
fn normalized_mono_frames(
    frames: impl IntoIterator<Item = f32>,
    channels: usize,
) -> impl Iterator<Item = f32> {
    mono_frames(
        frames.into_iter().map(|sample| {
            if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        }),
        channels,
    )
}

const PACKET_BYTES: usize = 320 * 2; // 20 ms at 16 kHz, 16-bit, mono.
const INPUT_BLOCK: usize = 512;
// Same upper duration as ordinary capture. The adapter refuses excess instead of clipping silently.
const MAX_SECONDS: usize = 600;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error<E> {
    Format,
    Limit,
    Closed,
    Sink(E),
}

/// One instance per recording, used off CPAL's realtime callback. A caller may forward each borrowed
/// frame immediately or enqueue it on a bounded writer. Any sink error ends the round; no retries
/// or audio from a failed/cancelled round can spill into the next one.
pub(crate) struct B2Audio {
    grid: Grid,
    channels: Option<u16>,
    native: Vec<f32>,
    origin: usize,
    next: usize,
    packet: [u8; PACKET_BYTES],
    used: usize,
    closed: bool,
}

impl B2Audio {
    pub(crate) fn new(rate_hz: u32) -> Option<Self> {
        if !(8_000..=192_000).contains(&rate_hz) {
            return None;
        }
        let grid = Grid::new(rate_hz);
        // At most half the filter on either side, exact grid alignment and one work block.
        let capacity =
            INPUT_BLOCK + 2 * grid.lookahead() + rate_hz.div_ceil(TARGET_RATE) as usize + 2;
        Some(Self {
            grid,
            channels: None,
            native: Vec::with_capacity(capacity),
            origin: 0,
            next: 0,
            packet: [0; PACKET_BYTES],
            used: 0,
            closed: false,
        })
    }

    pub(crate) fn push_mono<E>(
        &mut self,
        samples: &[f32],
        emit: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        self.bind_channels(1, samples.is_empty())?;
        self.push(samples.iter().copied(), samples.len(), emit)
    }

    /// CPAL-style normalized, frame-aligned f32; channel mixing uses the existing recorder's rule.
    pub(crate) fn push_interleaved<E>(
        &mut self,
        frames: &[f32],
        channels: u16,
        emit: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        if self.closed {
            return Err(Error::Closed);
        }
        if channels == 0 || frames.len() % usize::from(channels) != 0 {
            self.cancel();
            return Err(Error::Format);
        }
        self.bind_channels(channels, frames.is_empty())?;
        let channels = usize::from(channels);
        self.push(
            normalized_mono_frames(frames.iter().copied(), channels),
            frames.len() / channels,
            emit,
        )
    }

    /// A recording must not blend blocks from a differently configured input stream.
    fn bind_channels<E>(&mut self, channels: u16, empty: bool) -> Result<(), Error<E>> {
        if self.closed {
            return Err(Error::Closed);
        }
        if !empty {
            if self.channels.is_some_and(|bound| bound != channels) {
                self.cancel();
                return Err(Error::Format);
            }
            self.channels = Some(channels);
        }
        Ok(())
    }

    fn push<E>(
        &mut self,
        samples: impl Iterator<Item = f32>,
        count: usize,
        mut emit: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        if self.closed {
            return Err(Error::Closed);
        }
        let received = self.origin + self.native.len();
        if count > self.grid.rate() as usize * MAX_SECONDS - received {
            self.cancel();
            return Err(Error::Limit);
        }

        let mut samples = samples;
        let mut remaining = count;
        while remaining > 0 {
            let block = remaining.min(INPUT_BLOCK);
            // Invalid samples should not poison FIR neighbours in an otherwise usable packet.
            self.native.extend(samples.by_ref().take(block).map(|n| {
                if n.is_finite() {
                    n
                } else {
                    0.0
                }
            }));
            remaining -= block;
            let complete = self.origin + self.native.len();
            let safe = self
                .grid
                .boundary(complete.saturating_sub(self.grid.lookahead()));
            self.write_until(safe, &mut emit)?;

            let keep_from = self.grid.origin_for(self.next).min(complete);
            self.native.drain(..keep_from - self.origin);
            self.origin = keep_from;
        }
        Ok(())
    }

    /// Flush the filter's real final edge and then the one possibly short packet. Call before stop.
    pub(crate) fn finish<E>(
        &mut self,
        mut emit: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.write_until(
            self.grid.boundary(self.origin + self.native.len()),
            &mut emit,
        )?;
        let result = if self.used > 0 {
            emit(&self.packet[..self.used]).map_err(Error::Sink)
        } else {
            Ok(())
        };
        self.cancel();
        result
    }

    pub(crate) fn cancel(&mut self) {
        self.native.clear();
        self.used = 0;
        self.closed = true;
    }

    fn write_until<E>(
        &mut self,
        end: usize,
        emit: &mut impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        while self.next < end {
            let sample = self.grid.at(&self.native, self.origin, self.next);
            self.packet[self.used..self.used + 2].copy_from_slice(&s16le(sample));
            self.used += 2;
            self.next += 1;
            if self.used == PACKET_BYTES {
                if let Err(error) = emit(&self.packet) {
                    self.cancel();
                    return Err(Error::Sink(error));
                }
                self.used = 0;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn retained(&self) -> (usize, usize, usize) {
        (self.native.len(), self.native.capacity(), self.used)
    }
}
