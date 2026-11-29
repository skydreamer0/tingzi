//! Local product check. A test driver sends keyboard edges on stdin, not system-wide keystrokes.
//! Its stdout is the isolated target. No microphone, system clipboard or external URL is accepted.
use serde_json::json;
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;
use tingzi_b2_loopback::{Failure, LoopbackRound};

use tingzi_b2_loopback::{presentation, streaming_preview};
mod session {
    pub use tingzi_b2_loopback::{Failure, Notice, Output};
}
#[path = "../../../src/recognise/controls.rs"]
mod controls;
#[path = "../../../src/record_gesture.rs"]
mod record_gesture;
use controls::{Controls, Status};
#[path = "../../../src/audio/b2.rs"]
mod b2;
#[path = "../../../src/audio/pcm.rs"]
mod pcm;
use b2::B2Audio;

const DEVICE_RATE: u32 = 48_000;
const DEVICE_FRAMES: usize = 999; // 333 output samples: one 320-sample packet and a 13-sample tail.

fn pulse() -> [f32; DEVICE_FRAMES * 2] {
    // Generated stereo samples, not a recording or a pre-encoded packet.
    std::array::from_fn(|i| ((i % 487) as f32 - 240.0) / 512.0)
}

fn audio_error(e: b2::Error<Failure>) -> Failure {
    match e {
        b2::Error::Sink(why) => why,
        _ => Failure::Protocol,
    }
}

fn stop(
    ui: &mut Controls<&str>,
    id: std::num::NonZeroU64,
    capture: &mut Option<B2Audio>,
    wire: &mut LoopbackRound,
) -> Result<(), Failure> {
    if let Some(mut capture) = capture.take() {
        if ui.status == Status::Recording {
            capture
                .finish(|tail| wire.audio(tail))
                .map_err(audio_error)?;
        } else {
            capture.cancel();
        }
    }
    ui.stop(id);
    wire.stop()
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

fn run(mut input: impl BufRead, mut out: impl Write, port: u16) -> io::Result<()> {
    let mut ui = Controls::default();
    let mut wire: Option<LoopbackRound> = None;
    let mut capture = None;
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
        let before = ui.active();
        let result: Result<(), Failure> = match (command, before, wire.as_mut()) {
            ("down", None, _) => {
                let id = ui
                    .begin("stdout", Some(Instant::now()))
                    .ok_or(io::ErrorKind::InvalidData)?;
                LoopbackRound::connect(port, id, "zh-TW").map(|round| {
                    capture = B2Audio::new(DEVICE_RATE);
                    wire = Some(round);
                })
            }
            ("down", Some(id), Some(round)) => stop(&mut ui, id, &mut capture, round),
            ("up", Some(id), Some(round)) if ui.release_stops(Instant::now()) => {
                stop(&mut ui, id, &mut capture, round)
            }
            ("up", _, _) => Ok(()),
            ("cancel", Some(id), Some(round)) => {
                ui.cancel(id);
                round.cancel();
                Ok(())
            }
            ("pulse", Some(_), Some(round))
                if matches!(ui.status, Status::Connecting | Status::Recording) =>
            {
                capture.as_mut().ok_or(Failure::Protocol).and_then(|c| {
                    c.push_interleaved(&pulse(), 2, |pcm| round.audio(pcm))
                        .map_err(audio_error)
                })
            }
            ("poll", Some(_), Some(round)) => round.poll().map(|event| {
                if let std::task::Poll::Ready(Some(notice)) = event {
                    delivery = ui.observe(notice);
                }
            }),
            ("next", Some(_), Some(round)) => round.receive().map(|notice| {
                if let Some(notice) = notice {
                    delivery = ui.observe(notice);
                }
            }),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        if let Err(why) = result {
            if let Some(id) = ui.active().or(before) {
                ui.fail(id, why);
            }
        }
        if ui.active().is_none() {
            if let Some(mut ended) = capture.take() {
                ended.cancel();
            }
            wire = None;
        }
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
        };
        let delivered = delivery
            .map(|(target, value)| json!({"target":target,"round":value.round,"text":value.text}));
        writeln!(
            out,
            "{}",
            json!({"source":"local_qa","state":status,"voice-preview":ui.preview,"delivery":delivered})
        )?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod checks {
    use super::*;
    use serde_json::Value;
    use std::{io::Cursor, net::TcpListener, thread};
    use tungstenite::{accept, Message};

    #[test]
    fn local_shortcut_to_streaming_preview_and_bound_stdout_delivers_once() {
        let s = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = s.local_addr().unwrap().port();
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
                .into_iter()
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
        });
        let mut out = Vec::new();
        // Short release latches; the next press stops the same recording.
        run(
            Cursor::new(b"down\nup\nnext\npulse\nnext\ndown\nnext\nnext\nquit\n"),
            &mut out,
            port,
        )
        .unwrap();
        worker.join().unwrap();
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
