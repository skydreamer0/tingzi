//! The native-rate mono converter used by both WAV capture and the B2 wire adapter.

use std::{borrow::Cow, ops::Range};

pub(super) const TARGET_RATE: u32 = 16_000;

pub(super) fn normalized_i16(sample: i16) -> f32 {
    f32::from(sample) / 32768.0
}

pub(super) fn normalized_u16(sample: u16) -> f32 {
    (f32::from(sample) - 32768.0) / 32768.0
}

/// Matches CPAL capture: an incomplete interleaved frame has no mono sample.
pub(super) fn mono_frames(
    frames: impl IntoIterator<Item = f32>,
    channels: usize,
) -> impl Iterator<Item = f32> {
    let mut frames = frames.into_iter();
    std::iter::from_fn(move || {
        if channels == 0 {
            return None;
        }
        let mut sum = 0.0;
        for _ in 0..channels {
            sum += frames.next()?;
        }
        Some(sum / channels as f32)
    })
}

pub(super) fn s16le(sample: f32) -> [u8; 2] {
    ((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()
}

pub(super) fn resample_span(
    samples: &[f32],
    rate: u32,
    origin: usize,
    range: Range<usize>,
) -> Cow<'_, [f32]> {
    if range.is_empty() {
        return Cow::Borrowed(&[]);
    }
    if rate == TARGET_RATE {
        return Cow::Borrowed(&samples[range.start - origin..range.end - origin]);
    }
    let output = output_boundary(range.start, rate)..output_boundary(range.end, rate);
    if output.is_empty() {
        return Cow::Borrowed(&[]);
    }
    let grid = Grid::new(rate);
    Cow::Owned(output.map(|i| grid.at(samples, origin, i)).collect())
}

fn output_boundary(native_frames: usize, rate: u32) -> usize {
    (native_frames as u64 * u64::from(TARGET_RATE) / u64::from(rate)) as usize
}

pub(super) fn filter_radius(rate: u32) -> usize {
    if rate > TARGET_RATE {
        ((12.0 * (f64::from(rate) / f64::from(TARGET_RATE))).ceil() as usize).min(512)
    } else {
        0
    }
}

pub(super) struct Grid {
    rate: u32,
    radius: usize,
    phases: u32,
    kernels: Vec<f32>,
}

impl Grid {
    pub(super) fn new(rate: u32) -> Self {
        let radius = filter_radius(rate);
        let (phases, kernels) = if radius != 0 {
            build_kernels(rate, radius)
        } else {
            (0, Vec::new())
        };
        Self {
            rate,
            radius,
            phases,
            kernels,
        }
    }

    /// Adjacent input ranges share one output boundary, independent of callback sizes.
    pub(super) fn boundary(&self, native_frames: usize) -> usize {
        output_boundary(native_frames, self.rate)
    }

    pub(super) fn origin_for(&self, output: usize) -> usize {
        self.center(output).saturating_sub(self.radius)
    }

    /// Hold the filter's next native samples to avoid using a false end at a callback boundary.
    pub(super) fn lookahead(&self) -> usize {
        if self.rate < TARGET_RATE {
            1
        } else {
            self.radius
        }
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    fn center(&self, output: usize) -> usize {
        if self.rate < TARGET_RATE {
            // Same arithmetic as the existing WAV interpolation, including at sample edges.
            (output as f64 * (f64::from(self.rate) / f64::from(TARGET_RATE))) as usize
        } else {
            (output as u64 * u64::from(self.rate) / u64::from(TARGET_RATE)) as usize
        }
    }

    pub(super) fn at(&self, samples: &[f32], origin: usize, i: usize) -> f32 {
        if self.rate == TARGET_RATE {
            return samples[i - origin];
        }
        if self.rate < TARGET_RATE {
            let step = f64::from(self.rate) / f64::from(TARGET_RATE);
            let at = i as f64 * step;
            let left = at as usize;
            let mix = (at - left as f64) as f32;
            let get = |index: usize| samples[index.saturating_sub(origin).min(samples.len() - 1)];
            return get(left) * (1.0 - mix) + get(left + 1) * mix;
        }
        let at = i as u64 * u64::from(self.rate);
        let center = (at / u64::from(TARGET_RATE)) as usize;
        let remainder = (at % u64::from(TARGET_RATE)) as u32;
        let radius = self.radius;
        let taps = 2 * radius + 1;
        let phase = (remainder * self.phases / TARGET_RATE) as usize;
        let kernel = &self.kernels[phase * taps..][..taps];
        if center >= origin + radius && center + radius < origin + samples.len() {
            let frame = &samples[center - origin - radius..][..taps];
            frame
                .iter()
                .zip(kernel)
                .map(|(sample, weight)| sample * weight)
                .sum()
        } else {
            kernel
                .iter()
                .enumerate()
                .map(|(tap, weight)| {
                    let index = (center + tap)
                        .saturating_sub(radius + origin)
                        .min(samples.len() - 1);
                    samples[index] * weight
                })
                .sum()
        }
    }
}

fn build_kernels(rate: u32, radius: usize) -> (u32, Vec<f32>) {
    use std::f64::consts::PI;

    let cutoff = 7_400.0 / f64::from(rate);
    let taps = 2 * radius + 1;
    let (mut a, mut b) = (rate, TARGET_RATE);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    // Use exact phases for common device rates, with bounded tables for unusual WAV rates.
    let phases = (TARGET_RATE / a).min(256);
    let mut kernels = Vec::with_capacity(phases as usize * taps);
    for phase in 0..phases {
        let frac = f64::from(phase) / f64::from(phases);
        let start = kernels.len();
        let mut sum = 0.0;
        for tap in 0..taps {
            let offset = tap as f64 - radius as f64 - frac;
            let sinc_at = 2.0 * PI * cutoff * offset;
            let sinc = if sinc_at == 0.0 {
                1.0
            } else {
                sinc_at.sin() / sinc_at
            };
            let angle = PI * offset / radius as f64;
            let window = if offset.abs() <= radius as f64 {
                0.42 + 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos()
            } else {
                0.0
            };
            let weight = 2.0 * cutoff * sinc * window;
            sum += weight;
            kernels.push(weight as f32);
        }
        for weight in &mut kernels[start..] {
            *weight /= sum as f32;
        }
    }
    (phases, kernels)
}
