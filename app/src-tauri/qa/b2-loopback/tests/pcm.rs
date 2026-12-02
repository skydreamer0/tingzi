//! Synthetic PCM only: this compiles the actual application conversion code, without a mic.

#[path = "../../../src/audio/b2.rs"]
mod b2;
#[path = "../../../src/audio/pcm.rs"]
#[allow(dead_code)]
mod pcm;

use b2::{B2Audio, Error};
use std::convert::Infallible;

const PACKET_BYTES: usize = 640;

fn signal(index: usize, channel: usize) -> f32 {
    let value = (index.wrapping_mul(29).wrapping_add(channel * 79) % 509) as i32 - 254;
    value as f32 / 512.0
}

fn golden(samples: &[f32], rate: u32) -> Vec<u8> {
    pcm::resample_span(samples, rate, 0, 0..samples.len())
        .iter().copied()
        .flat_map(pcm::s16le)
        .collect()
}

#[test]
fn capture_rate_clock_and_filters_match_with_irregular_cpal_blocks() {
    for rate in [
        8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000, 192_000,
    ] {
        let input: Vec<_> = (0..rate as usize / 11 + 137)
            .map(|i| signal(i, 0))
            .collect();
        let expected = golden(&input, rate);
        for size in [1, 17, 317, 4096] {
            let mut adapter = B2Audio::new(rate).unwrap();
            let mut packets = Vec::new();
            let mut emit = |packet: &[u8]| {
                packets.push(packet.to_vec());
                Ok::<(), Infallible>(())
            };
            for block in input.chunks(size) {
                adapter.push_mono(block, &mut emit).unwrap();
            }
            adapter.finish(&mut emit).unwrap();
            assert_eq!(
                packets.concat(),
                expected,
                "{rate} Hz, {size} input frames per callback"
            );
            let (tail, full) = packets.split_last().unwrap();
            assert!(full.iter().all(|p| p.len() == PACKET_BYTES));
            assert!(!tail.is_empty() && tail.len() <= PACKET_BYTES && tail.len() % 2 == 0);
        }
    }
}

#[test]
fn interleaved_cpal_frames_receive_the_existing_mono_mix() {
    for channels in [1, 2, 4, 6, 8] {
        let input: Vec<_> = (0..1111)
            .flat_map(|i| (0..channels).map(move |c| signal(i, c)))
            .collect();
        let mono: Vec<_> = pcm::mono_frames(input.iter().copied(), channels).collect();
        assert_eq!(mono.len(), 1111);
        assert_eq!(
            mono[91],
            (0..channels).map(|c| signal(91, c)).sum::<f32>() / channels as f32
        );
        let mut adapter = B2Audio::new(48_000).unwrap();
        let mut bytes = Vec::new();
        let mut emit = |packet: &[u8]| {
            bytes.extend_from_slice(packet);
            Ok::<(), Infallible>(())
        };
        for frames in input.chunks(channels * 13) {
            adapter
                .push_interleaved(frames, channels as u16, &mut emit)
                .unwrap();
        }
        adapter.finish(&mut emit).unwrap();
        assert_eq!(bytes, golden(&mono, 48_000), "{channels} channels");
    }
}

#[test]
fn exact_pcm_shape_packet_onset_and_non_padded_tail() {
    let mut adapter = B2Audio::new(16_000).unwrap();
    let mut packet_bytes = Vec::new();
    let mut lengths = Vec::new();
    let mut input = vec![0.5; 643];
    input[0] = -1.0;
    input[1] = 2.0;
    input[2] = f32::NAN;
    input[642] = -0.25;
    let mut emit = |pcm: &[u8]| {
        lengths.push(pcm.len());
        packet_bytes.extend_from_slice(pcm);
        Ok::<(), ()>(())
    };
    adapter.push_mono(&input[..47], &mut emit).unwrap();
    adapter.push_mono(&input[47..], &mut emit).unwrap();
    adapter.finish(&mut emit).unwrap();
    assert_eq!(adapter.finish(emit), Err(Error::Closed));
    assert_eq!(lengths, [640, 640, 6]);
    for (frame, expected) in [(0, -32767), (1, 32767), (2, 0), (3, 16383), (642, -8191)] {
        let offset = frame * 2;
        assert_eq!(
            &packet_bytes[offset..offset + 2],
            &i16::to_le_bytes(expected)
        );
    }
}

#[test]
fn empty_and_too_short_rounds_have_no_artificial_padding() {
    for rate in [8_000, 16_000, 44_100, 96_000] {
        for n in [0, 1, 2, 17, 319, 320] {
            let input: Vec<_> = (0..n).map(|i| 0.25 + signal(i, 0)).collect();
            let mut adapter = B2Audio::new(rate).unwrap();
            let mut output = Vec::new();
            let mut emit = |pcm: &[u8]| {
                assert!(!pcm.is_empty());
                output.extend_from_slice(pcm);
                Ok::<(), Infallible>(())
            };
            adapter.push_mono(&input, &mut emit).unwrap();
            adapter.finish(&mut emit).unwrap();
            assert_eq!(output, golden(&input, rate), "{rate} Hz, {n} frames");
        }
    }
}

#[test]
fn malformed_frames_cancel_and_never_flush_the_previous_tail() {
    let mut adapter = B2Audio::new(16_000).unwrap();
    let reject = |_: &[u8]| -> Result<(), ()> { panic!("bad audio must not be emitted") };
    adapter.push_mono(&[0.5], reject).unwrap();
    assert_eq!(
        adapter.push_interleaved(&[0.0; 3], 2, reject),
        Err(Error::Format)
    );
    assert_eq!(adapter.finish(reject), Err(Error::Closed));
    assert_eq!(adapter.retained().0, 0);
    assert_eq!(adapter.retained().2, 0);

    for invalid_rate in [0, 7_999, 192_001, u32::MAX] {
        assert!(B2Audio::new(invalid_rate).is_none());
    }
    let mut zero_channels = B2Audio::new(8_000).unwrap();
    assert_eq!(
        zero_channels.push_interleaved(&[], 0, reject),
        Err(Error::Format)
    );
}

#[test]
fn backpressure_and_cancellation_never_resume_or_replay() {
    for size in [160, 320, 1_280] {
        let mut adapter = B2Audio::new(16_000).unwrap();
        let mut attempts = 0;
        let mut full = |_: &[u8]| {
            attempts += 1;
            Err("writer queue full")
        };
        let result = adapter.push_mono(&vec![0.5; size], &mut full);
        let result = if result.is_ok() {
            adapter.finish(&mut full)
        } else {
            result
        };
        assert_eq!(result, Err(Error::Sink("writer queue full")));
        assert_eq!(adapter.finish(full), Err(Error::Closed));
        assert_eq!(attempts, 1);
        assert_eq!(adapter.retained().0, 0);
        assert_eq!(adapter.retained().2, 0);
    }

    let mut cancelled = B2Audio::new(44_100).unwrap();
    let no_emit = |_: &[u8]| -> Result<(), ()> { panic!("cancel may not deliver residual") };
    cancelled.push_mono(&[0.2; 91], no_emit).unwrap();
    cancelled.cancel();
    assert_eq!(
        cancelled.push_mono(&[0.1; 123], no_emit),
        Err(Error::Closed)
    );
    assert_eq!(cancelled.finish(no_emit), Err(Error::Closed));
}

#[test]
fn bounded_state_and_exact_long_round_clock() {
    let rate = 44_100u32;
    let buf: Vec<_> = (0..4096).map(|i| signal(i, 0)).collect();
    for duration_s in [1, 10, 30, 60, 75] {
        let frames = rate as usize * duration_s + 23;
        let mut adapter = B2Audio::new(rate).unwrap();
        let (_, initial_capacity, _) = adapter.retained();
        let mut retained_high_water = 0;
        let mut sent = 0;
        let mut packets = 0;
        let started = std::time::Instant::now();
        let mut emit = |pcm: &[u8]| {
            // Make the optimized run exercise PCM conversion, not just byte and packet counters.
            let pcm = std::hint::black_box(pcm);
            assert!(!pcm.is_empty() && pcm.len() <= PACKET_BYTES && pcm.len() % 2 == 0);
            sent += pcm.len();
            packets += 1;
            Ok::<(), Infallible>(())
        };
        let mut remaining = frames;
        while remaining != 0 {
            let block = remaining.min(buf.len());
            adapter.push_mono(&buf[..block], &mut emit).unwrap();
            let (native, capacity, pending_bytes) = adapter.retained();
            assert_eq!(
                capacity, initial_capacity,
                "capacity grew for {duration_s}s"
            );
            assert!(native < 100 && pending_bytes < PACKET_BYTES);
            retained_high_water = retained_high_water.max(native);
            remaining -= block;
        }
        adapter.finish(emit).unwrap();
        let expected = frames * 16_000 / rate as usize * 2;
        assert_eq!(sent, expected);
        assert_eq!(packets, sent.div_ceil(PACKET_BYTES));
        println!(
            "44.1 kHz {duration_s}s: {sent} bytes in {packets} packets; max retained {retained_high_water} native frames, reserved {initial_capacity} frames; {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

#[test]
fn maximum_duration_overflow_discards_tail_and_closes() {
    let mut adapter = B2Audio::new(16_000).unwrap();
    let input = [0.2; 4096];
    let mut emitted = 0;
    let mut emit = |pcm: &[u8]| {
        emitted += pcm.len();
        Ok::<(), Infallible>(())
    };
    let mut remaining = 16_000 * 600 - 1;
    while remaining > 0 {
        let block = remaining.min(input.len());
        adapter.push_mono(&input[..block], &mut emit).unwrap();
        remaining -= block;
    }
    assert_eq!(adapter.push_mono(&[0.0; 2], &mut emit), Err(Error::Limit));
    assert_eq!(adapter.finish(emit), Err(Error::Closed));
    assert_eq!(emitted, 16_000 * 600 * 2 - PACKET_BYTES);
}

#[test]
fn same_round_rejects_a_changed_channel_layout_even_when_the_block_is_aligned() {
    let mut adapter = B2Audio::new(16_000).unwrap();
    let mut packets = Vec::new();
    let mut submit = |pcm: &[u8]| {
        packets.push(pcm.to_vec());
        Ok::<(), Infallible>(())
    };
    adapter
        .push_interleaved(&[0.25; 34], 2, &mut submit)
        .unwrap();
    // This next callback is perfectly aligned for six channels, but is not the stream
    // that was opened for this round. It must not join the stereo PCM tail.
    assert_eq!(
        adapter.push_interleaved(&[0.5; 36], 6, &mut submit),
        Err(Error::Format)
    );
    assert_eq!(adapter.finish(submit), Err(Error::Closed));
    assert!(packets.is_empty());
}

#[test]
fn direct_interleaved_uses_the_same_corrupt_channel_policy_as_native_handoff() {
    let mut adapter = B2Audio::new(16_000).unwrap();
    let mut output = Vec::new();
    let mut emit = |pcm: &[u8]| {
        output.extend_from_slice(pcm);
        Ok::<_, ()>(())
    };
    let stereo = [
        0.5,
        f32::NAN,
        f32::NEG_INFINITY,
        -0.5,
        f32::MAX,
        f32::MAX,
    ];
    adapter.push_interleaved(&stereo[..2], 2, &mut emit).unwrap();
    adapter.push_interleaved(&stereo[2..], 2, &mut emit).unwrap();
    adapter.finish(emit).unwrap();
    assert_eq!(output, [8191i16, -8191, 32767].map(i16::to_le_bytes).concat());
}
