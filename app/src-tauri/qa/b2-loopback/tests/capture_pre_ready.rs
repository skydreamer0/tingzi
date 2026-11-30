//! Join the real callback handoff and PCM worker to the existing local socket
//! before Ready. The schedule is measured in generated frames, not wall time.
//! No microphone, external service, or speech detection is exercised.

#[path = "../../../src/audio/b2.rs"]
mod b2;
#[allow(dead_code)]
#[path = "../../../src/audio/pcm.rs"]
mod pcm;

use b2::source::{handoff, Step};
use serde_json::{json, Value};
use std::net::{Ipv4Addr, TcpListener};
use std::num::NonZeroU64;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use tingzi_b2_loopback::{LoopbackRound, Output};
use tungstenite::{accept, Message};

#[test]
fn delayed_ready_keeps_the_entire_onset_and_a_short_release_tail() {
    const RATE: u32 = 48_000;
    const BLOCK: usize = 480;
    const PRE_READY: usize = 75 * BLOCK; // 750 ms; more than the raw ring, less than the PCM gate.
    const TAIL: usize = 99;
    let source: Vec<_> = (0..PRE_READY + TAIL)
        .flat_map(|i| {
            // Keep both quiet and energetic sections. Neither is an endpoint.
            let sample = if i < 15 * BLOCK {
                0.0
            } else if i < 55 * BLOCK {
                ((i % 197) as f32 - 98.0) / 256.0
            } else {
                ((i % 37) as f32 - 18.0) / 8192.0
            };
            [sample, sample * 0.5]
        })
        .collect();
    let mono: Vec<_> = pcm::mono_frames(source.iter().copied(), 2).collect();
    let expected: Vec<_> = pcm::resample_span(&mono, RATE, 0, 0..mono.len())
        .into_iter()
        .flat_map(pcm::s16le)
        .collect();
    assert_eq!(expected.len(), 24_066);
    assert!(expected[..2_000].iter().all(|&b| b == 0));

    let listening = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listening.local_addr().unwrap().port();
    let (allow_ready, pre_ready_done) = mpsc::sync_channel(1);
    let peer = thread::spawn(move || {
        let (tcp, _) = listening.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut ws = accept(tcp).unwrap();
        let open: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(open, json!({"kind":"open","round":1,"language":"zh-TW"}));
        pre_ready_done.recv_timeout(Duration::from_secs(3)).unwrap();
        ws.send(Message::text(json!({"kind":"ready","round":1}).to_string()))
            .unwrap();
        let mut received = Vec::with_capacity(expected.len());
        let mut sizes = Vec::new();
        loop {
            match ws.read().unwrap() {
                Message::Binary(pcm) => {
                    sizes.push(pcm.len());
                    received.extend_from_slice(&pcm);
                    assert!(received.len() <= expected.len());
                }
                Message::Text(control) => {
                    let stop: Value = serde_json::from_str(&control).unwrap();
                    assert_eq!(stop, json!({"kind":"stop","round":1}));
                    break;
                }
                other => panic!("unexpected frame: {other:?}"),
            }
        }
        assert_eq!(received, expected);
        assert_eq!(sizes.last(), Some(&386), "final short PCM packet");
    });

    let mut round = LoopbackRound::connect(port, NonZeroU64::MIN, "zh-TW").unwrap();
    let (mut feed, mut drain, control) = handoff(RATE, 2).unwrap();
    for block in source[..PRE_READY * 2].chunks_exact(BLOCK * 2) {
        feed.callback(block, |x| x);
        assert_eq!(
            drain.step(|pcm| round.audio(pcm)),
            Ok(Step::Consumed(BLOCK))
        );
    }
    allow_ready.send(()).unwrap();
    assert_eq!(round.receive().unwrap().unwrap().output, Output::Ready);
    feed.callback(&source[PRE_READY * 2..], |x| x);
    control.request_stop();
    assert_eq!(drain.step(|pcm| round.audio(pcm)), Ok(Step::Consumed(TAIL)));
    assert_eq!(drain.step(|pcm| round.audio(pcm)), Ok(Step::Waiting));
    drop(feed);
    assert_eq!(drain.step(|pcm| round.audio(pcm)), Ok(Step::Finished));
    round.stop().unwrap();
    peer.join().unwrap();
}
