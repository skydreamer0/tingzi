//! Local product check. A test driver sends keyboard edges on stdin, not system-wide keystrokes.
//! Its stdout is the isolated target. No microphone, system clipboard or external URL is accepted.
use serde_json::json;
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;
use tingzi_b2_loopback::{CloseEvidence, Failure, LoopbackRound};

use tingzi_b2_loopback::{presentation, streaming_preview};
mod session {
    pub use tingzi_b2_loopback::{Failure, Notice, Output, RecoveredDraft};
    #[cfg(test)]
    pub use tingzi_b2_loopback::RecoveryReason;
}
#[path = "../../../src/recognise/controls.rs"]
mod controls;
#[path = "../../../src/record_gesture.rs"]
mod record_gesture;
use controls::Status;
#[path = "../../../src/recognise/coordinator.rs"]
mod coordinator;
mod audio {
    pub(crate) use crate::b2;
}
use coordinator::{Capture, Coordinator, Provider, ProviderRound, StartError};
use session::Notice;
use std::{num::NonZeroU64, task::Poll};
#[path = "../../../src/audio/b2.rs"]
mod b2;
#[path = "../../../src/audio/pcm.rs"]
mod pcm;
use b2::source::{handoff, Control, Feed, Step};

const DEVICE_RATE: u32 = 48_000;
const DEVICE_FRAMES: usize = 999; // 333 output samples: one 320-sample packet and a 13-sample tail.

fn pulse() -> [f32; DEVICE_FRAMES * 2] {
    // Generated stereo samples, not a recording or a pre-encoded packet.
    std::array::from_fn(|i| ((i % 487) as f32 - 240.0) / 512.0)
}

// The harness supplies a fixed local transport and generated frames. The worker,
// focus/round binding, tail order, cancellation and delivery are the product coordinator.
struct LocalProvider(u16);
impl Provider for LocalProvider {
    type Round = LoopbackRound;
    fn preflight(&self, language: &str) -> Result<(), Failure> {
        if self.0 != 0 && matches!(language, "zh-TW" | "en") {
            Ok(())
        } else {
            Err(Failure::Protocol)
        }
    }
    fn start_round(&self, id: NonZeroU64, language: &str) -> Result<Self::Round, Failure> {
        LoopbackRound::connect(self.0, id, language)
    }
}

impl ProviderRound for LoopbackRound {
    fn audio(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.audio(bytes)
    }
    fn stop_after_tail(&mut self) -> Result<(), Failure> {
        self.stop()
    }
    fn next(&mut self, wait: bool) -> Result<Poll<Option<Notice>>, Failure> {
        if wait {
            self.receive().map(Poll::Ready)
        } else {
            self.poll()
        }
    }
    fn cancel(&mut self) {
        self.cancel()
    }
}

struct GeneratedInput(Feed, Control);
impl Capture for GeneratedInput {
    fn stop(self) {
        self.1.request_stop()
    }
    fn cancel(self) {
        self.1.cancel()
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let Some(port) = args
        .first()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|p| *p != 0 && args.len() == 1)
    else {
        eprintln!("usage: controls LOOPBACK_PORT");
        std::process::exit(2)
    };
    if run(io::stdin().lock(), io::stdout().lock(), port).is_err() {
        std::process::exit(1);
    }
}

fn run(
    mut input: impl BufRead,
    mut out: impl Write,
    port: u16,
) -> io::Result<Option<CloseEvidence>> {
    let mut worker = Coordinator::<_, GeneratedInput, LoopbackRound>::default();
    let provider = LocalProvider(port);
    let mut last_close = None;
    // Fixed-size commands only: this is not an audio-file path or a text/transcript input.
    loop {
        let mut line = Vec::new();
        if (&mut input).take(32).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.len() == 32 || !line.ends_with(b"\n") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let command = std::str::from_utf8(&line)
            .map_err(|_| io::ErrorKind::InvalidData)?
            .trim_end();
        if command == "quit" {
            break;
        }
        let mut delivery = None;
        let mut closing = None;
        let active = worker.controls().active();
        let result = match (command, active) {
            ("down", None) => worker
                .begin(
                    Some(&provider),
                    "stdout",
                    Some(Instant::now()),
                    "zh-TW",
                    || {
                        let (feed, drain, control) =
                            handoff(DEVICE_RATE, 2).ok_or(Failure::Protocol)?;
                        Ok((GeneratedInput(feed, control), drain))
                    },
                )
                .map(|_| ())
                .map_err(|e| match e {
                    StartError::Failed(why) => why,
                    _ => Failure::Protocol,
                }),
            ("down", Some(id)) => {
                worker.stop(id);
                Ok(())
            }
            ("up", Some(id)) if worker.release_stops(id, Instant::now()) => {
                worker.stop(id);
                Ok(())
            }
            ("up", _) => Ok(()),
            ("cancel", Some(id)) => {
                worker.cancel(id);
                Ok(())
            }
            ("pulse", Some(id)) => {
                worker
                    .capture_mut(id)
                    .ok_or(io::ErrorKind::InvalidInput)?
                    .0
                    .callback(&pulse(), |v| v);
                Ok(())
            }
            ("next" | "poll", Some(id)) => worker.read(id, command == "next").map(|done| {
                if let Some(done) = done {
                    delivery = done.result.into_delivery();
                    closing = Some(done.round);
                }
            }),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        // Generated input is clocked by commands. A real worker interleaves bounded pump and
        // nonblocking read, rather than waiting for a network event while capture is live.
        if result.is_ok() {
            if let Some(id) = worker.controls().active() {
                while let Ok(Step::Consumed(_)) = worker.pump(id) {}
            }
        }
        let ui = worker.controls();
        let status = match ui.status {
            Status::Idle => "idle",
            Status::Connecting => "connecting",
            Status::Recording => "recording",
            Status::Finalizing => "finalizing",
            Status::Finished => "finished",
            Status::Cancelled => "cancelled",
            Status::Failed(Failure::Transport) => "transport_error",
            Status::Failed(Failure::Protocol) => "protocol_error",
            Status::Failed(Failure::MissingFinal) => "missing_final",
            Status::Failed(Failure::CaptureTimeout) => "capture_timeout",
        };
        let delivered = delivery
            .map(|(target, value)| json!({"target":target,"round":value.round,"text":value.text}));
        writeln!(
            out,
            "{}",
            json!({"source":"local_qa","state":status,"voice-preview":ui.preview,"delivery":delivered})
        )?;
        out.flush()?;
        // Business completion is externally visible before the independent close wait.
        if let Some(mut round) = closing {
            last_close = round.finish_close();
        }
    }
    Ok(last_close)
}

#[cfg(test)]
mod checks {
    use super::*;
    use serde_json::Value;
    use std::{io::Cursor, net::TcpListener, thread};
    use tungstenite::{accept, Message};

    #[test]
    fn delayed_ready_keeps_the_entire_onset_and_a_short_release_tail() {
        delayed_ready_keeps_audio(false);
    }

    #[test]
    fn release_during_handshake_flushes_the_same_round_before_finalizing() {
        delayed_ready_keeps_audio(true);
    }

    fn delayed_ready_keeps_audio(release_before_ready: bool) {
        use std::{net::Ipv4Addr, sync::mpsc, time::Duration};
        use tingzi_b2_loopback::LocalOpenSlot;
        struct Deferred(u16);
        impl Provider for Deferred {
            type Round = LoopbackRound;
            fn preflight(&self, _: &str) -> Result<(), Failure> {
                Ok(())
            }
            fn start_round(
                &self,
                id: NonZeroU64,
                language: &str,
            ) -> Result<LoopbackRound, Failure> {
                LoopbackRound::begin_connect(
                    self.0,
                    id,
                    language,
                    LocalOpenSlot::default(),
                    Instant::now() + Duration::from_secs(2),
                )
            }
        }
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
            .iter().copied()
            .flat_map(pcm::s16le)
            .collect();
        assert_eq!(expected.len(), 24_066);
        assert!(expected[..2_000].iter().all(|&b| b == 0));

        let listening = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listening.local_addr().unwrap().port();
        let (connected, tcp_open) = mpsc::sync_channel(1);
        let (allow_upgrade, may_upgrade) = mpsc::sync_channel(1);
        let peer = thread::spawn(move || {
            let (tcp, _) = listening.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            connected.send(()).unwrap();
            may_upgrade.recv_timeout(Duration::from_secs(3)).unwrap();
            let mut ws = accept(tcp).unwrap();
            let open: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(open, json!({"kind":"open","round":1,"language":"zh-TW"}));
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
            if !release_before_ready {
                assert_eq!(sizes.last(), Some(&386), "final short PCM packet");
            }
            for msg in [
                json!({"kind":"final","round":1,"text":"測試定稿。"}),
                json!({"kind":"completed","round":1}),
            ] {
                ws.send(Message::text(msg.to_string())).unwrap();
            }
            assert!(matches!(ws.read(), Ok(Message::Close(_))));
            let _ = ws.flush();
        });

        let mut owner = Coordinator::default();
        let id = owner
            .begin(
                Some(&Deferred(port)),
                "initial fixture target",
                None,
                "zh-TW",
                || {
                    let (feed, drain, control) = handoff(RATE, 2).unwrap();
                    Ok((GeneratedInput(feed, control), drain))
                },
            )
            .unwrap();
        tcp_open.recv_timeout(Duration::from_secs(2)).unwrap();
        for block in source[..PRE_READY * 2].chunks_exact(BLOCK * 2) {
            owner.capture_mut(id).unwrap().0.callback(block, |x| x);
            let result = owner.tick(id).unwrap();
            assert_eq!(result.0, Step::Consumed(BLOCK));
            assert!(result.1.is_none());
            assert_eq!(owner.controls().status, controls::Status::Connecting);
        }
        if !release_before_ready {
            allow_upgrade.send(()).unwrap();
            assert!(owner.read(id, true).unwrap().is_none());
            assert_eq!(owner.controls().status, controls::Status::Recording);
        }
        owner
            .capture_mut(id)
            .unwrap()
            .0
            .callback(&source[PRE_READY * 2..], |x| x);
        owner.stop_preserving_preroll(id);
        assert_eq!(owner.pump(id), Ok(Step::Consumed(TAIL)));
        assert_eq!(owner.pump(id), Ok(Step::Finished));
        if release_before_ready {
            assert_eq!(owner.controls().status, controls::Status::Connecting);
            assert!(owner.capture_mut(id).is_none(), "mic released before upgrade");
            allow_upgrade.send(()).unwrap();
            assert!(owner.read(id, true).unwrap().is_none());
        }
        assert_eq!(owner.controls().status, controls::Status::Finalizing);
        assert!(owner.read(id, true).unwrap().is_none()); // Final is held.
        let mut result = owner.read(id, true).unwrap().unwrap();
        assert_eq!(
            result
                .result
                .into_delivery()
                .map(|(target, final_text)| (target, final_text.text)),
            Some(("initial fixture target", "測試定稿。".into()))
        );
        assert_eq!(
            result.round.finish_close().unwrap().outcome,
            tingzi_b2_loopback::CloseOutcome::Peer { code: Some(1000) }
        );
        assert!(owner.read(id, true).unwrap().is_none());
        peer.join().unwrap();
    }

    #[test]
    fn absent_or_ineligible_provider_never_opens_capture() {
        let mut worker = Coordinator::<_, GeneratedInput, LoopbackRound>::default();
        assert_eq!(
            worker.begin(None::<&LocalProvider>, (), None, "zh-TW", || panic!(
                "capture"
            )),
            Err(StartError::Unavailable)
        );
        assert_eq!(worker.controls().status, Status::Idle);
        assert_eq!(
            worker.begin(Some(&LocalProvider(0)), (), None, "zh-TW", || panic!(
                "capture"
            )),
            Err(StartError::Failed(Failure::Protocol))
        );
        assert!(worker.controls().active().is_none());
    }

    #[test]
    fn failed_dial_releases_capture_and_discards_queued_onset() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = thread::spawn(move || {
            // TCP opens, but upgrade fails before Ready.
            drop(listener.accept().unwrap());
        });
        let mut worker = Coordinator::<_, GeneratedInput, LoopbackRound>::default();
        let mut original_control = None;
        assert!(matches!(
            worker.begin(Some(&LocalProvider(port)), (), None, "en", || {
                let (mut feed, drain, control) = handoff(DEVICE_RATE, 2).unwrap();
                feed.callback(&pulse(), |v| v);
                original_control = Some(control.clone());
                Ok((GeneratedInput(feed, control), drain))
            }),
            Err(StartError::Failed(_))
        ));
        assert!(original_control.is_some());
        assert!(worker.controls().active().is_none());
        assert!(!worker.controls().preview.visible());
        peer.join().unwrap();
    }

    #[test]
    fn old_release_and_audio_cannot_stop_or_replace_a_new_source() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let provider = LocalProvider(listener.local_addr().unwrap().port());
        let peer = thread::spawn(move || {
            for _ in 0..2 {
                let mut ws = accept(listener.accept().unwrap().0).unwrap();
                let _open = ws.read().unwrap();
                // The client ends both rounds before Ready, with no Stop or binary frame.
                assert!(!matches!(
                    ws.read(),
                    Ok(Message::Text(_) | Message::Binary(_))
                ));
            }
        });
        let mut worker = Coordinator::<_, GeneratedInput, LoopbackRound>::default();
        let source = || {
            let (feed, drain, ctrl) = handoff(DEVICE_RATE, 2).unwrap();
            Ok((GeneratedInput(feed, ctrl), drain))
        };
        let old = worker
            .begin(Some(&provider), 1, None, "en", source)
            .unwrap();
        worker.stop(old);
        assert_eq!(worker.controls().status, Status::Cancelled);
        let new = worker
            .begin(Some(&provider), 2, None, "en", source)
            .unwrap();
        assert_ne!(old, new);
        worker.stop(old);
        worker.cancel(old);
        assert!(worker.read(old, true).unwrap().is_none());
        assert_eq!(worker.pump(old), Ok(Step::Closed));
        assert!(worker.capture_mut(old).is_none());
        assert!(worker.capture_mut(new).is_some());
        assert_eq!(worker.controls().active(), Some(new));
        drop(worker);
        peer.join().unwrap();
    }

    #[test]
    fn retained_device_callback_after_stop_times_out_without_sending_end_or_text() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let provider = LocalProvider(listener.local_addr().unwrap().port());
        let peer = thread::spawn(move || {
            let mut ws = accept(listener.accept().unwrap().0).unwrap();
            let _open = ws.read().unwrap();
            ws.send(Message::text(json!({"kind":"ready","round":1}).to_string()))
                .unwrap();
            assert!(!matches!(
                ws.read(),
                Ok(Message::Text(_) | Message::Binary(_))
            ));
        });
        // An OS backend can retain the callback/Feed even after Capture::stop returns.
        struct OwnedStream(Control);
        impl Capture for OwnedStream {
            fn stop(self) {
                self.0.request_stop()
            }
            fn cancel(self) {
                self.0.cancel()
            }
        }
        let mut worker = Coordinator::default();
        let mut retained_feed = None;
        let id = worker
            .begin(Some(&provider), (), None, "en", || {
                let (feed, drain, control) = handoff(16_000, 1).unwrap();
                retained_feed = Some(feed);
                Ok((OwnedStream(control), drain))
            })
            .unwrap();
        worker.read(id, true).unwrap();
        worker.stop(id);
        assert_eq!(worker.tick(id).unwrap().0, Step::Waiting);
        assert_eq!(
            worker.pump_at(id, Instant::now() + coordinator::SOURCE_CLOSE_WAIT),
            Err(Failure::CaptureTimeout)
        );
        assert_eq!(
            worker.controls().status,
            Status::Failed(Failure::CaptureTimeout)
        );
        assert!(worker.controls().active().is_none() && !worker.controls().preview.visible());
        drop(retained_feed);
        peer.join().unwrap();
    }

    #[test]
    fn local_shortcut_to_streaming_preview_and_bound_stdout_delivers_once() {
        let s = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = s.local_addr().unwrap().port();
        // The peer deliberately withholds the close receipt until a final is *published*.
        // A client that waits for the receipt before flushing will time out deterministically.
        let (published, wait_for_delivery) = std::sync::mpsc::sync_channel(1);
        struct ObservedOutput<'a>(&'a mut Vec<u8>, Option<std::sync::mpsc::SyncSender<()>>);
        impl Write for ObservedOutput<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                let line = self
                    .0
                    .split(|&b| b == b'\n')
                    .rfind(|l| !l.is_empty())
                    .unwrap();
                if !serde_json::from_slice::<Value>(line).unwrap()["delivery"].is_null() {
                    self.1.take().unwrap().send(()).unwrap();
                }
                Ok(())
            }
        }
        let worker = thread::spawn(move || {
            let mut ws = accept(s.accept().unwrap().0).unwrap();
            let open: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(open["kind"], "open");
            // No vocabulary, keys, tokens or caller-provided host leave this process.
            assert!(open.as_object().unwrap().len() < 8);
            for e in [
                json!({"kind":"ready","round":1}),
                json!({"kind":"interim","round":1,"text":"模擬 ECG"}),
            ] {
                ws.send(Message::text(e.to_string())).unwrap();
            }
            // Compare A's real interleaved-input adapter against the existing offline PCM math. The
            // wire must receive all 333 samples in order, including the 13-sample tail before Stop.
            let mono: Vec<_> = pulse()
                .chunks_exact(2)
                .map(|lr| (lr[0] + lr[1]) / 2.0)
                .collect();
            let expected: Vec<_> = pcm::resample_span(&mono, DEVICE_RATE, 0, 0..mono.len())
                .iter().copied()
                .flat_map(pcm::s16le)
                .collect();
            let full = ws.read().unwrap();
            let tail = ws.read().unwrap();
            assert!(full.is_binary() && tail.is_binary());
            let (mut full, tail) = (full.into_data().to_vec(), tail.into_data());
            assert_eq!((full.len(), tail.len()), (640, 26));
            full.extend_from_slice(&tail);
            assert_eq!(full, expected);
            assert_eq!(
                serde_json::from_str::<Value>(ws.read().unwrap().to_text().unwrap()).unwrap()
                    ["kind"],
                "stop"
            );
            for e in [
                json!({"kind":"final","round":1,"text":"模擬 ECG。"}),
                json!({"kind":"completed","round":1}),
            ] {
                ws.send(Message::text(e.to_string())).unwrap();
            }
            wait_for_delivery
                .recv_timeout(std::time::Duration::from_secs(4))
                .unwrap();
            assert!(matches!(ws.read().unwrap(), Message::Close(_)));
            let _ = ws.flush();
        });
        let mut out = Vec::new();
        // Short release latches; the next press stops the same recording.
        let evidence = run(
            Cursor::new(b"down\nup\nnext\npulse\nnext\ndown\nnext\nnext\nquit\n"),
            ObservedOutput(&mut out, Some(published)),
            port,
        )
        .unwrap();
        worker.join().unwrap();
        assert_eq!(
            evidence,
            Some(CloseEvidence {
                sent: true,
                outcome: tingzi_b2_loopback::CloseOutcome::Peer { code: Some(1000) }
            })
        );
        let frames: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(frames[4]["voice-preview"]["sentences"], json!(["模擬 ECG"]));
        assert_eq!(frames[5]["state"], "finalizing");
        assert_eq!(
            frames.iter().filter(|f| !f["delivery"].is_null()).count(),
            1
        );
        assert_eq!(
            frames[7]["delivery"],
            json!({"target":"stdout","round":1,"text":"模擬 ECG。"})
        );
    }
}
