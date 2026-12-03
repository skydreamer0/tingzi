//! Same-thread owner of a B2 native input stream. Only open after provider preflight.
//! CPAL normalizes directly into the bounded handoff: no WAV, network I/O, or resampling
//! on the realtime thread. The coordinator pumps the returned Drain separately.
#![allow(
    dead_code,
    reason = "The Claude provider is gated until supported service access exists."
)]

use super::b2::source::{native_handoff, Control, Drain, Feed};
#[cfg(target_os = "macos")]
use super::cpal;
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, SampleFormat, SizedSample,
};

/// A CPAL stream must stay on its owning thread. Stop is deliberately distinct from
/// dropping this handle: an abandoned/failed recording must not flush a success tail.
pub(crate) struct Capture<S = cpal::Stream> {
    stream: Option<S>,
    control: Control,
}

impl<S> Capture<S> {
    fn new(stream: S, control: Control) -> Self {
        Self {
            stream: Some(stream),
            control,
        }
    }

    pub(crate) fn stop(mut self) {
        self.control.request_stop();
        // Feed::drop (inside the device callback owner) seals after its last publication.
        // Drain may observe Waiting during backend teardown; never synthesize EOF here.
        drop(self.stream.take());
    }

    pub(crate) fn cancel(self) {
        drop(self)
    }
}

impl<S> Drop for Capture<S> {
    fn drop(&mut self) {
        if self.stream.is_some() {
            self.control.cancel(); // must win before tearing down the callback
        }
    }
}

#[inline]
fn forward<T: SizedSample>(feed: &mut Feed, input: &[T])
where
    f32: FromSample<T>,
{
    feed.callback(input, |s| s.to_sample::<f32>());
}

fn build<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut feed: Feed,
    errors: Control,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    device.build_input_stream(
        config,
        move |data: &[T], _| forward(&mut feed, data),
        move |_| errors.device_lost(),
        None,
    )
}

/// The saved preference is a display name, not a stable device ID. Two identical
/// USB devices can exchange enumeration order after reconnect. Never guess.
fn one_named<T>(
    devices: impl Iterator<Item = T>,
    name: &str,
    mut display_name: impl FnMut(&T) -> Option<String>,
) -> Result<T, String> {
    let mut matches = devices.filter(|d| display_name(d).as_deref() == Some(name));
    let device = matches.next().ok_or_else(|| super::missing(name))?;
    if matches.next().is_some() {
        return Err(format!(
            "有多支同名麥克風「{name}」，請選擇系統預設輸入或重新命名裝置"
        ));
    }
    Ok(device)
}

/// None selects the host default. An explicit unavailable input never falls back to
/// a different room/device. The next round resolves its choice afresh after unplug/replug.
pub(crate) fn open(selected: Option<&str>) -> Result<(Capture, Drain), String> {
    let host = cpal::default_host();
    let device = match selected {
        Some(name) => one_named(
            host.input_devices().map_err(|_| "無法列出麥克風")?,
            name,
            |d| d.name().ok(),
        )?,
        None => host.default_input_device().ok_or("找不到麥克風")?,
    };
    let supported = device
        .default_input_config()
        .map_err(|_| "無法讀取麥克風格式")?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let (feed, drain, control) = native_handoff(config.sample_rate.0, config.channels)
        .ok_or("B2 不支援此麥克風的取樣率或聲道數")?;
    let errors = control.clone();
    let stream = match format {
        SampleFormat::I8 => build::<i8>(&device, &config, feed, errors),
        SampleFormat::U8 => build::<u8>(&device, &config, feed, errors),
        SampleFormat::I16 => build::<i16>(&device, &config, feed, errors),
        SampleFormat::U16 => build::<u16>(&device, &config, feed, errors),
        SampleFormat::I32 => build::<i32>(&device, &config, feed, errors),
        SampleFormat::U32 => build::<u32>(&device, &config, feed, errors),
        SampleFormat::I64 => build::<i64>(&device, &config, feed, errors),
        SampleFormat::U64 => build::<u64>(&device, &config, feed, errors),
        SampleFormat::F32 => build::<f32>(&device, &config, feed, errors),
        SampleFormat::F64 => build::<f64>(&device, &config, feed, errors),
        _ => return Err("不支援這支麥克風的取樣格式".into()),
    }
    .map_err(|_| format!("無法開啟麥克風，請確認 {} 的麥克風權限", crate::sys::SYSTEM))?;
    stream.play().map_err(|_| "無法開始錄音")?;
    Ok((Capture::new(stream, control), drain))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::b2::source::{DrainError, SourceFailure, Step};

    fn round(s: &[i16]) -> (Capture<Feed>, Drain) {
        let (mut feed, drain, control) = native_handoff(16_000, 1).unwrap();
        forward(&mut feed, s);
        (Capture::new(feed, control), drain)
    }

    #[test]
    fn stopping_owned_stream_delivers_last_native_frames_once() {
        let (capture, mut drain) = round(&[16384; 37]);
        capture.stop();
        let mut pcm = Vec::new();
        let mut sink = |p: &[u8]| {
            pcm.extend_from_slice(p);
            Ok::<(), ()>(())
        };
        assert_eq!(drain.step(&mut sink), Ok(Step::Consumed(37)));
        assert_eq!(drain.step(&mut sink), Ok(Step::Finished));
        assert_eq!(drain.step(sink), Ok(Step::Closed));
        assert_eq!(pcm, [16383i16.to_le_bytes(); 37].concat());
    }

    #[test]
    fn switching_inputs_drops_old_round_without_delivering_its_tail() {
        let (old, mut discarded) = round(&[123; 319]);
        drop(old);
        let (new, mut fresh) = round(&[12345; 7]);
        new.stop();
        assert_eq!(
            discarded.step::<()>(|_| panic!("late old audio")),
            Err(DrainError::Source(SourceFailure::Cancelled))
        );
        assert_eq!(fresh.step(|_| Ok::<(), ()>(())), Ok(Step::Consumed(7)));
        let mut size = 0;
        assert_eq!(
            fresh.step(|p| {
                size += p.len();
                Ok::<(), ()>(())
            }),
            Ok(Step::Finished)
        );
        assert_eq!(size, 14);
    }

    #[test]
    fn hardware_disconnect_before_stop_never_promotes_partial_pcm() {
        let (capture, mut drain) = round(&[16384; 250]);
        capture.control.device_lost();
        capture.stop();
        assert_eq!(
            drain.step::<()>(|_| panic!("partial after device loss")),
            Err(DrainError::Source(SourceFailure::DeviceLost))
        );
    }

    #[test]
    fn driver_i32_and_f64_have_matching_normalized_pcm() {
        fn capture<T: cpal::SizedSample>(samples: &[T]) -> Vec<u8>
        where
            f32: cpal::FromSample<T>,
        {
            let (mut feed, mut drain, control) = native_handoff(16_000, 1).unwrap();
            forward(&mut feed, samples);
            Capture::new(feed, control).stop();
            let mut output = Vec::new();
            while drain
                .step(|p| {
                    output.extend_from_slice(p);
                    Ok::<(), ()>(())
                })
                .unwrap()
                != Step::Finished
            {}
            output
        }
        let expected = [-32767i16, -16383, 0, 16383].map(i16::to_le_bytes).concat();
        assert_eq!(capture(&[i32::MIN, -(1 << 30), 0, 1 << 30]), expected);
        assert_eq!(capture(&[-1.0f64, -0.5, 0.0, 0.5]), expected);
        assert_eq!(capture(&[0u16, 16384, 32768, 49152]), expected);
    }

    #[test]
    fn selection_requires_one_exact_device_and_never_substitutes() {
        let devices = [("desk", 1), ("USB", 2), ("USB", 3)];
        assert_eq!(
            one_named(devices.into_iter(), "desk", |d| Some(d.0.to_owned()))
                .unwrap()
                .1,
            1
        );
        assert!(one_named(devices.into_iter(), "usb", |d| Some(d.0.to_owned())).is_err());
        let mut seen = Vec::new();
        let duplicate = one_named(devices.into_iter(), "USB", |d| {
            seen.push(d.1);
            Some(d.0.to_owned())
        });
        assert!(duplicate.unwrap_err().contains("同名"));
        assert_eq!(seen, vec![1, 2, 3]);
    }

    #[test]
    fn drained_audio_reports_one_loudest_frame_for_the_recording_pill() {
        let (capture, mut drain) = round(&[0, 16_384, -8_192]);
        capture.stop();
        assert_eq!(drain.step::<()>(|_| Ok(())), Ok(Step::Consumed(3)));
        // 16_384 full-scale i16 is 0.5, the same range the other engines report to the pill.
        assert!((drain.take_level() - 0.5).abs() < 0.001);
        assert_eq!(drain.take_level(), 0.0);
    }

    /// Opt-in, no microphone: one minute of stereo signed native samples across
    /// the same normalization / ring / resampler / packet path used by CPAL.
    #[test]
    #[ignore = "deterministic 60-second audio workload for opt-in resource measurement"]
    fn one_minute_native_stereo_keeps_every_frame_and_final_partial_packet() {
        let (mut feed, mut drain, control) = native_handoff(48_000, 2).unwrap();
        let block: Vec<_> = (0..480)
            .flat_map(|i| {
                let s = ((i * 17 % 255 - 127) as i32) << 21;
                [s, s]
            })
            .collect();
        let mut frames = 0;
        let mut packets = 0;
        let mut bytes = 0;
        let mut tail = 0;
        let mut sink = |packet: &[u8]| {
            packets += 1;
            bytes += packet.len();
            tail = packet.len();
            Ok::<(), ()>(())
        };
        for _ in 0..6000 {
            forward(&mut feed, &block);
            assert_eq!(drain.step(&mut sink), Ok(Step::Consumed(480)));
            frames += 480;
        }
        forward(&mut feed, &block[..24]);
        Capture::new(feed, control).stop();
        assert_eq!(drain.step(&mut sink), Ok(Step::Consumed(12)));
        assert_eq!(drain.step(&mut sink), Ok(Step::Finished));
        assert_eq!(drain.step(sink), Ok(Step::Closed));
        assert_eq!(
            (frames + 12, packets, bytes, tail),
            (2_880_012, 3001, 1_920_008, 8)
        );
    }
}
