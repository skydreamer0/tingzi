//! Valid local traffic under ordinary fragmentation, slow peers, cancellation and backpressure.
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::num::NonZeroU64;
use std::sync::mpsc;
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};
use tingzi_b2_loopback::{CancelHandle, Failure, LoopbackRound, Output};
use tungstenite::{
    accept,
    protocol::frame::{
        coding::{Data, OpCode},
        Frame,
    },
    Message, WebSocket,
};

const ID: u64 = 17;
fn id() -> NonZeroU64 {
    NonZeroU64::new(ID).unwrap()
}
fn listen() -> (TcpListener, u16) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}
fn host(l: TcpListener) -> WebSocket<TcpStream> {
    let (s, _) = l.accept().unwrap();
    s.set_nodelay(true).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut ws = accept(s).unwrap();
    let open: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(open["kind"], "open");
    ws
}
fn event(ws: &mut WebSocket<TcpStream>, val: Value) {
    ws.send(Message::text(val.to_string())).unwrap();
}
fn ready(ws: &mut WebSocket<TcpStream>) {
    event(ws, json!({"kind":"ready","round":ID}));
}
fn setup(l: u16) -> LoopbackRound {
    LoopbackRound::connect(l, id(), "zh-TW").unwrap()
}

#[test]
fn slow_but_valid_upgrade_has_one_total_deadline() {
    struct Slow(TcpStream);
    impl Read for Slow {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Slow {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_millis(130));
            self.0.write(&b[..b.len().min(6)])
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    let (l, p) = listen();
    let peer = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let _ = accept(Slow(s));
    });
    let started = Instant::now();
    assert!(LoopbackRound::connect(p, id(), "zh-TW").is_err());
    assert!(started.elapsed() < Duration::from_millis(3400));
    peer.join().unwrap();
}

#[test]
fn cancellation_wakes_handshake_and_pending_recording_read_without_reusing_a_handle() {
    for during_upgrade in [true, false] {
        let (l, p) = listen();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let stale = CancelHandle::new();
        let signal = stale.clone();
        let peer = thread::spawn(move || {
            if during_upgrade {
                let (s, _) = l.accept().unwrap();
                ready_tx.send(()).unwrap();
                let _ = done_rx.recv_timeout(Duration::from_secs(3));
                drop(s);
            } else {
                let mut ws = host(l);
                ready(&mut ws);
                ready_tx.send(()).unwrap();
                let _ = done_rx.recv_timeout(Duration::from_secs(3));
            }
        });
        let owner = thread::spawn(move || {
            let mut round = LoopbackRound::connect_cancellable(p, id(), "en", signal)?;
            let _ = round.receive()?;
            round.receive().map(|_| ())
        });
        ready_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        thread::sleep(Duration::from_millis(30));
        let start = Instant::now();
        stale.cancel();
        assert_eq!(owner.join().unwrap(), Err(Failure::Transport));
        assert!(start.elapsed() < Duration::from_millis(850));
        assert!(LoopbackRound::connect_cancellable(p, id(), "en", stale.clone()).is_err());
        done_tx.send(()).unwrap();
        peer.join().unwrap();
    }
}

#[test]
fn slow_fragmented_partial_is_bounded_across_repeated_nonblocking_polls() {
    let (l, p) = listen();
    let peer = thread::spawn(move || {
        let mut ws = host(l);
        ready(&mut ws);
        let text = json!({"kind":"interim","round":ID,"text":"仍在處理"}).to_string();
        for (i, part) in text.as_bytes().chunks(2).enumerate() {
            let op = if i == 0 { Data::Text } else { Data::Continue };
            if ws
                .send(Message::Frame(Frame::message(
                    part.to_vec(),
                    OpCode::Data(op),
                    (i + 1) * 2 >= text.len(),
                )))
                .is_err()
            {
                break;
            }
            if i % 3 == 0 && ws.send(Message::Ping(vec![42].into())).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(145));
        }
    });
    let mut r = setup(p);
    assert_eq!(r.receive().unwrap().unwrap().output, Output::Ready);
    let start = Instant::now();
    loop {
        match r.poll() {
            Ok(Poll::Pending) | Ok(Poll::Ready(None)) => thread::sleep(Duration::from_millis(3)),
            Err(Failure::Transport) => break,
            result => panic!("unexpected: {result:?}"),
        }
        assert!(start.elapsed() < Duration::from_millis(3450));
    }
    assert!(r.poll().is_err());
    peer.join().unwrap();
}

#[test]
fn unanswered_ping_cannot_be_renewed_and_nonreader_exerts_backpressure() {
    for hold_reads in [false, true] {
        let (l, p) = listen();
        let (done_tx, done_rx) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut ws = host(l);
            ready(&mut ws);
            let _ = done_rx.recv_timeout(Duration::from_secs(8));
        });
        let mut r = setup(p);
        assert_eq!(r.receive().unwrap().unwrap().output, Output::Ready);
        let start = Instant::now();
        if hold_reads {
            let chunk = vec![0u8; 64000];
            let mut failed = false;
            for _ in 0..1024 {
                if r.audio(&chunk) == Err(Failure::Transport) {
                    failed = true;
                    break;
                }
            }
            assert!(failed, "a nonreader accepted 64MB indefinitely");
        } else {
            assert!(r.heartbeat().unwrap());
            assert!(!r.heartbeat().unwrap());
            loop {
                thread::sleep(Duration::from_millis(65));
                match r.heartbeat() {
                    Ok(false) => {}
                    Err(Failure::Transport) => break,
                    otherwise => panic!("{otherwise:?}"),
                }
                assert!(start.elapsed() < Duration::from_secs(4));
            }
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        done_tx.send(()).unwrap();
        peer.join().unwrap();
    }
}

#[test]
fn one_owner_interleaves_poll_and_pcm_across_repeated_connections() {
    for _ in 0..16 {
        let (l, p) = listen();
        let peer = thread::spawn(move || {
            let mut ws = host(l);
            ready(&mut ws);
            for seq in 0u16..96 {
                let msg = ws.read().unwrap();
                assert!(msg.is_binary());
                assert_eq!(msg.into_data().as_ref(), seq.to_le_bytes());
                if seq == 47 {
                    event(
                        &mut ws,
                        json!({"kind":"interim","round":ID,"text":"進行中"}),
                    );
                }
            }
            assert!(ws.read().unwrap().to_text().unwrap().contains("stop"));
            event(&mut ws, json!({"kind":"final","round":ID,"text":"完成。"}));
            event(&mut ws, json!({"kind":"completed","round":ID}));
        });
        let mut r = setup(p);
        assert_eq!(r.receive().unwrap().unwrap().output, Output::Ready);
        let mut previews = 0;
        for seq in 0u16..96 {
            r.audio(&seq.to_le_bytes()).unwrap();
            if let Poll::Ready(Some(n)) = r.poll().unwrap() {
                assert!(matches!(n.output, Output::Interim(_)));
                previews += 1;
            }
        }
        r.stop().unwrap();
        let mut finals = 0;
        loop {
            match r.receive().unwrap().unwrap().output {
                Output::Interim(_) => previews += 1,
                Output::Final => finals += 1,
                Output::Completed(Some(ref s)) if s == "完成。" => break,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!((previews, finals), (1, 1));
        peer.join().unwrap();
    }
}

#[test]
fn a_tcp_split_control_alone_does_not_end_an_idle_recording() {
    let (l, p) = listen();
    let (tx, rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut ws = host(l);
        ready(&mut ws);
        rx.recv_timeout(Duration::from_secs(4)).unwrap();
        // A valid empty, unmasked Ping from a server. Split exactly at its 2-byte header.
        ws.get_mut().write_all(&[0x89]).unwrap();
        thread::sleep(Duration::from_millis(70));
        ws.get_mut().write_all(&[0]).unwrap();
        thread::sleep(Duration::from_millis(2250));
        event(
            &mut ws,
            json!({"kind":"interim","round":ID,"text":"仍在收音"}),
        );
        // Keep the peer alive until the last text has been read: closing a TCP socket with
        // its inbound Pong unread may reset the socket and discard the queued text on Windows.
        seen_rx.recv_timeout(Duration::from_secs(4)).unwrap();
    });
    let mut r = setup(p);
    assert_eq!(r.receive().unwrap().unwrap().output, Output::Ready);
    tx.send(()).unwrap();
    let start = Instant::now();
    loop {
        match r.poll().unwrap() {
            Poll::Ready(Some(n)) => {
                assert_eq!(n.output, Output::Interim("仍在收音".into()));
                seen_tx.send(()).unwrap();
                break;
            }
            _ => thread::sleep(Duration::from_millis(3)),
        };
        assert!(start.elapsed() < Duration::from_secs(4));
    }
    peer.join().unwrap();
}

#[test]
fn coalesced_ready_then_incomplete_text_does_not_inherit_the_recording_lifetime() {
    let (l, p) = listen();
    let (done_tx, done_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut ws = host(l);
        let first = json!({"kind":"ready","round":ID}).to_string();
        assert!(first.len() < 126);
        // A completed Ready, then part of a normal upcoming interim, in one TCP write.
        let mut coalesced = vec![0x81, first.len() as u8];
        coalesced.extend_from_slice(first.as_bytes());
        coalesced.extend_from_slice(&[0x01, 1, b'{', 0x89, 0]);
        ws.get_mut().write_all(&coalesced).unwrap();
        let _ = done_rx.recv_timeout(Duration::from_secs(4));
    });
    let mut r = setup(p);
    assert_eq!(r.receive().unwrap().unwrap().output, Output::Ready);
    let start = Instant::now();
    loop {
        match r.poll() {
            Ok(Poll::Ready(Some(n))) => panic!("unexpected {n:?}"),
            Ok(_) => thread::sleep(Duration::from_millis(4)),
            Err(Failure::Transport) => break,
            Err(other) => panic!("{other:?}"),
        }
        assert!(
            start.elapsed() < Duration::from_millis(3000),
            "unfinished interim did not time out"
        );
    }
    assert!(start.elapsed() >= Duration::from_millis(1750));
    let _ = done_tx.send(());
    r.cancel();
    peer.join().unwrap();
}

#[test]
fn waiting_for_the_first_word_does_not_drop_an_already_ready_recording() {
    let (l, p) = listen();
    let (seen_tx, seen_rx) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut ws = host(l);
        ready(&mut ws);
        // A user can wait before speaking. No fragment, pending heartbeat or stop is outstanding.
        thread::sleep(Duration::from_millis(2250));
        event(&mut ws, json!({"kind":"interim","round":ID,"text":"hello"}));
        let _ = seen_rx.recv_timeout(Duration::from_secs(4));
    });
    let mut round = setup(p);
    assert_eq!(round.receive().unwrap().unwrap().output, Output::Ready);
    let next = round.receive();
    let _ = seen_tx.send(());
    peer.join().unwrap();
    assert_eq!(
        next.unwrap().unwrap().output,
        Output::Interim("hello".into())
    );
}
