//! Callback-shape tests using the same normalization as production's CPAL input.
//! No microphone is opened: these callbacks carry deterministic local frames.

#[path = "../../../src/audio/b2.rs"]
mod b2;
#[allow(dead_code)]
#[path = "../../../src/audio/pcm.rs"]
mod pcm;

use b2::source::{handoff, native_handoff, DrainError, SourceFailure, Step};

#[test]
fn closes_only_after_the_source_drops_then_flushes_one_tail() {
    let (mut feed, mut drain, control) = handoff(16_000, 2).unwrap();
    let mut packets = Vec::new();
    let mut emit = |pcm: &[u8]| {
        packets.push(pcm.to_vec());
        Ok::<(), ()>(())
    };
    let signed: Vec<i16> = (0..643).flat_map(|_| [0, 16384]).collect();
    let unsigned: Vec<u16> = signed
        .iter()
        .map(|&s| (i32::from(s) + 32768) as u16)
        .collect();
    feed.callback(&signed[..1000], pcm::normalized_i16);
    feed.callback(&unsigned[1000..], pcm::normalized_u16);
    control.request_stop();
    feed.callback(&[32767, 32767], pcm::normalized_i16);
    assert_eq!(drain.step(&mut emit), Ok(Step::Consumed(512)));
    assert_eq!(drain.step(&mut emit), Ok(Step::Consumed(131)));
    assert_eq!(drain.step(&mut emit), Ok(Step::Waiting));
    drop(feed);
    assert_eq!(drain.step(&mut emit), Ok(Step::Finished));
    assert_eq!(drain.step(emit), Ok(Step::Closed));
    assert_eq!(
        packets.iter().map(Vec::len).collect::<Vec<_>>(),
        [640, 640, 6]
    );
    assert!(packets
        .concat()
        .chunks_exact(2)
        .all(|bytes| bytes == [255, 31]));
}

#[test]
fn full_queue_poison_discards_queued_audio_without_emitting_a_tail() {
    let (mut feed, mut drain, control) = handoff(16_000, 1).unwrap();
    for _ in 0..9 {
        feed.callback(&[0.3; 512], |x| x);
    }
    control.request_stop();
    drop(feed);
    let never = |_: &[u8]| -> Result<(), ()> { panic!("poisoned source emitted PCM") };
    assert_eq!(
        drain.step(never),
        Err(DrainError::Source(SourceFailure::Backpressure))
    );
    assert_eq!(drain.step(never), Ok(Step::Closed));
}

#[test]
fn interrupted_sources_never_masquerade_as_a_normal_end() {
    for reason in [
        SourceFailure::DeviceLost,
        SourceFailure::Cancelled,
        SourceFailure::MissingStop,
        SourceFailure::Format,
    ] {
        let (mut feed, mut drain, control) = handoff(16_000, 2).unwrap();
        let never = |_: &[u8]| -> Result<(), ()> { panic!("interrupted source emitted PCM") };
        feed.callback(&[0.3; 638], |x| x);
        assert_eq!(drain.step(never), Ok(Step::Consumed(319)));
        match reason {
            SourceFailure::DeviceLost => {
                control.request_stop();
                control.device_lost();
            }
            SourceFailure::Cancelled => control.cancel(),
            SourceFailure::MissingStop => {}
            SourceFailure::Format => feed.callback(&[0.3; 5], |x| x),
            _ => unreachable!(),
        }
        drop(feed);
        assert_eq!(drain.step(never), Err(DrainError::Source(reason)));
        assert_eq!(drain.step(never), Ok(Step::Closed));
    }
}

#[test]
fn failed_sink_closes_the_handoff_without_retrying_or_reporting_completion() {
    let (mut feed, mut drain, control) = handoff(16_000, 1).unwrap();
    let mut count = 0;
    let mut refuse = |_: &[u8]| {
        count += 1;
        Err("writer busy")
    };
    feed.callback(&[0.3; 512], |x| x);
    assert_eq!(
        drain.step(&mut refuse),
        Err(DrainError::Sink("writer busy"))
    );
    control.request_stop();
    drop(feed);
    assert_eq!(drain.step(refuse), Ok(Step::Closed));
    assert_eq!(count, 1);
}

#[test]
fn a_late_stop_cannot_relabel_an_already_gone_source() {
    let (mut feed, mut drain, control) = handoff(16_000, 1).unwrap();
    feed.callback(&[0.3; 319], |x| x);
    drop(feed);
    control.request_stop();
    let no_pcm = |_: &[u8]| -> Result<(), ()> { panic!("a lost source emitted a tail") };
    assert_eq!(
        drain.step(no_pcm),
        Err(DrainError::Source(SourceFailure::MissingStop))
    );
    assert_eq!(drain.step(no_pcm), Ok(Step::Closed));
}

#[test]
fn cancellation_during_tail_send_cannot_report_completion() {
    let (mut feed, mut drain, control) = handoff(16_000, 1).unwrap();
    feed.callback(&[0.3; 319], |x| x);
    control.request_stop();
    drop(feed);
    let mut attempts = 0;
    let mut cancel_while_sending = |pcm: &[u8]| {
        attempts += 1;
        assert_eq!(pcm.len(), 638);
        control.cancel();
        Ok::<(), ()>(())
    };
    assert_eq!(
        drain.step(&mut cancel_while_sending),
        Ok(Step::Consumed(319))
    );
    assert_eq!(
        drain.step(&mut cancel_while_sending),
        Err(DrainError::Source(SourceFailure::Cancelled))
    );
    assert_eq!(drain.step(cancel_while_sending), Ok(Step::Closed));
    assert_eq!(attempts, 1);
}

#[test]
fn a_short_worker_pause_is_safe_even_with_small_device_callbacks() {
    // Both callback shapes carry exactly 100 ms at 48 kHz; the handoff's
    // 250 ms native-audio budget must not depend on the driver's callback size.
    for callback_len in [32usize, 64, 128, 480, 960] {
        let (mut feed, mut drain, control) = handoff(48_000, 1).unwrap();
        let input: Vec<f32> = (0..4800).map(|i| ((i % 97) as f32 - 48.0) / 64.0).collect();
        for block in input.chunks(callback_len) {
            feed.callback(block, |n| n);
        }
        control.request_stop();
        drop(feed);
        let expected: Vec<_> = pcm::resample_span(&input, 48_000, 0, 0..input.len())
            .iter().copied()
            .flat_map(pcm::s16le)
            .collect();
        let mut bytes = Vec::new();
        let mut native = 0;
        loop {
            match drain.step(|p| {
                bytes.extend_from_slice(p);
                Ok::<_, ()>(())
            }) {
                Ok(Step::Consumed(n)) => native += n,
                Ok(Step::Finished) => break,
                other => panic!("{callback_len}-frame callback: {other:?}"),
            }
        }
        assert_eq!(native, 4800);
        assert_eq!(bytes, expected);
    }
}
#[test]
fn frame_budget_is_exact_and_a_consumed_slot_can_be_reused() {
    for rate in [8_000u32, 16_000, 44_101, 48_000, 192_000] {
        let budget = rate.div_ceil(4) as usize;
        let (mut feed, mut drain, control) = handoff(rate, 1).unwrap();
        let signal: Vec<f32> = (0..budget + 512)
            .map(|i| ((i % 127) as f32 - 63.0) / 64.0)
            .collect();
        for chunk in signal[..budget].chunks(32) {
            feed.callback(chunk, |x| x);
        }
        let mut out = Vec::new();
        let mut emit = |p: &[u8]| {
            out.extend_from_slice(p);
            Ok::<_, ()>(())
        };
        assert_eq!(drain.step(&mut emit), Ok(Step::Consumed(512)));
        feed.callback(&signal[budget..], |x| x);
        control.request_stop();
        drop(feed);
        let mut read = 512;
        loop {
            match drain.step(&mut emit).unwrap() {
                Step::Consumed(n) => read += n,
                Step::Finished => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(read, signal.len());
        let reference: Vec<u8> = pcm::resample_span(&signal, rate, 0, 0..signal.len())
            .iter().copied()
            .flat_map(pcm::s16le)
            .collect();
        assert_eq!(out, reference, "ring wrap changed PCM at {rate}");
    }
}
#[test]
fn one_more_frame_poison_and_cancel_keep_first_failure() {
    let budget = 4000;
    for cancelled_first in [false, true] {
        let (mut feed, mut drain, control) = handoff(16_000, 1).unwrap();
        // No partial block is held on the capture thread, even for one frame.
        feed.callback(&[0.125], |x| x);
        let never = |_: &[u8]| -> Result<(), ()> { panic!("failed source emitted PCM") };
        assert_eq!(drain.step(never), Ok(Step::Consumed(1)));
        assert_eq!(drain.step(never), Ok(Step::Waiting));
        let audio = vec![0.25; budget];
        for chunk in audio.chunks(1) {
            feed.callback(chunk, |x| x);
        }
        if cancelled_first {
            control.cancel();
        }
        feed.callback(&[0.5], |x| x);
        control.cancel();
        control.request_stop();
        drop(feed);
        let why = if cancelled_first {
            SourceFailure::Cancelled
        } else {
            SourceFailure::Backpressure
        };
        assert_eq!(drain.step(never), Err(DrainError::Source(why)));
        assert_eq!(drain.step(never), Ok(Step::Closed));
    }
}

#[test]
fn bad_channels_do_not_silence_healthy_channels_or_overflow_downmix() {
    let (mut feed, mut drain, control) = handoff(16_000, 2).unwrap();
    feed.callback(
        &[f32::NAN, 0.5, f32::INFINITY, -0.5, f32::MAX, f32::MAX],
        |sample| sample,
    );
    control.request_stop();
    drop(feed);
    let mut result: Vec<u8> = Vec::new();
    let mut emit = |pcm: &[u8]| {
        result.extend_from_slice(pcm);
        Ok::<_, ()>(())
    };
    assert_eq!(drain.step(&mut emit), Ok(Step::Consumed(3)));
    assert_eq!(drain.step(&mut emit), Ok(Step::Finished));
    assert_eq!(
        result,
        [8191i16, -8191, 32767].map(i16::to_le_bytes).concat()
    );
}

#[test]
fn native_stop_without_a_representable_sample_is_not_a_normal_finish() {
    for (rate, native) in [(16_000, 0), (192_000, 11)] {
        let (mut feed, mut drain, control) = native_handoff(rate, 1).unwrap();
        feed.callback(&[0.25; 11][..native], |sample| sample);
        control.request_stop();
        drop(feed);
        let never = |_: &[u8]| -> Result<(), ()> { panic!("empty recording emitted PCM") };
        if native > 0 {
            assert_eq!(drain.step(never), Ok(Step::Consumed(native)));
        }
        assert_eq!(
            drain.step(never),
            Err(DrainError::Source(SourceFailure::NoAudio))
        );
        assert_eq!(drain.step(never), Ok(Step::Closed));
    }
    // Accept one output sample, including actual silence, once an audio frame exists.
    let (mut feed, mut drain, control) = native_handoff(192_000, 1).unwrap();
    feed.callback(&[0.0; 12], |sample| sample);
    control.request_stop();
    drop(feed);
    assert_eq!(drain.step(|_| Ok::<_, ()>(())), Ok(Step::Consumed(12)));
    assert_eq!(
        drain.step(|p| {
            assert_eq!(p, [0, 0]);
            Ok::<_, ()>(())
        }),
        Ok(Step::Finished)
    );
}

#[test]
fn stop_and_cancel_handle_a_callback_already_inside_its_publication() {
    use std::{cell::Cell, sync::mpsc, thread, time::Duration};
    // Pause an admitted callback while the worker requests Stop/Cancel.
    // Channels establish ordering without wall-clock sleeps.
    for cancelled in [false, true] {
        let (mut feed, mut drain, control) = native_handoff(16_000, 1).unwrap();
        let (entered, wait_entered) = mpsc::channel();
        let (release, wait_release) = mpsc::channel();
        let callback = thread::spawn(move || {
            let first = Cell::new(true);
            feed.callback(&[0.25; 300], |sample| {
                if first.replace(false) {
                    entered.send(()).unwrap();
                    wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                sample
            });
            // A *new* callback after the command must never be admitted.
            feed.callback(&[0.9; 50], |sample| sample);
            drop(feed);
        });
        wait_entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut packets = Vec::new();
        let mut sink = |p: &[u8]| {
            packets.push(p.to_vec());
            Ok::<_, ()>(())
        };
        if cancelled {
            control.cancel();
            assert_eq!(
                drain.step(&mut sink),
                Err(DrainError::Source(SourceFailure::Cancelled))
            );
        } else {
            control.request_stop();
            assert_eq!(drain.step(&mut sink), Ok(Step::Waiting));
        }
        release.send(()).unwrap();
        callback.join().unwrap();
        if !cancelled {
            assert_eq!(drain.step(&mut sink), Ok(Step::Consumed(300)));
            assert_eq!(drain.step(&mut sink), Ok(Step::Finished));
        }
        assert_eq!(drain.step(&mut sink), Ok(Step::Closed));
        if cancelled {
            assert!(packets.is_empty());
        } else {
            assert_eq!(packets, vec![[8191i16.to_le_bytes(); 300].concat()]);
        }
    }
}
