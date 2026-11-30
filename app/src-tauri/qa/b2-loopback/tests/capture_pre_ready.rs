//! Exercise release/deadline/backpressure during the existing real local WebSocket upgrade.
//! These tests do not record a microphone or make external service requests.

use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, TcpListener},
    num::NonZeroU64,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tingzi_b2_loopback::{Failure, LocalOpenSlot, LoopbackRound, Output};
use tungstenite::{accept, Message};

#[test]
fn opening_backpressure_aborts_and_cannot_activate_next_round() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (accepted, tcp_open) = mpsc::sync_channel(1);
    let peer = thread::spawn(move || {
        use std::io::Read;
        let (mut tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        read_upgrade(&mut tcp);
        accepted.send(()).unwrap();
        let mut extra = Vec::new();
        tcp.read_to_end(&mut extra).unwrap();
        assert!(extra.is_empty(), "no PCM or Stop before the upgrade");
    });
    let slot = LocalOpenSlot::default();
    let mut first = LoopbackRound::begin_connect(
        port,
        NonZeroU64::MIN,
        "en",
        slot.clone(),
        Instant::now() + Duration::from_secs(2),
    )
    .unwrap();
    tcp_open.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(LoopbackRound::begin_connect(
        port,
        NonZeroU64::new(2).unwrap(),
        "en",
        slot.clone(),
        Instant::now() + Duration::from_secs(2)
    )
    .is_err());
    first.audio(&[0; 32_000]).unwrap();
    assert_eq!(first.audio(&[0, 0]), Err(Failure::Transport));
    assert!(first.poll().is_err());
    peer.join().unwrap();

    // Once the cancelled real opener exits, the slot may be reused. No old audio
    // or prior successful upgrade transfers to the new round.
    let next_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let next_port = next_listener.local_addr().unwrap().port();
    let next = thread::spawn(move || {
        let (tcp, _) = next_listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut ws = accept(tcp).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(ws.read().unwrap().to_text().unwrap()).unwrap(),
            json!({"kind":"open","round":2,"language":"en"})
        );
        ws.send(Message::text(json!({"kind":"ready","round":2}).to_string()))
            .unwrap();
        assert!(!matches!(
            ws.read(),
            Ok(Message::Binary(_) | Message::Text(_))
        ));
    });
    let start = Instant::now();
    let mut resumed = loop {
        if let Ok(round) = LoopbackRound::begin_connect(
            next_port,
            NonZeroU64::new(2).unwrap(),
            "en",
            slot.clone(),
            Instant::now() + Duration::from_secs(2),
        ) {
            break round;
        }
        assert!(start.elapsed() < Duration::from_secs(1));
        thread::yield_now();
    };
    assert_eq!(resumed.receive().unwrap().unwrap().output, Output::Ready);
    resumed.cancel();
    next.join().unwrap();
}

fn read_upgrade(tcp: &mut std::net::TcpStream) {
    use std::io::Read;
    let mut headers = Vec::new();
    let mut byte = [0];
    while !headers.ends_with(b"\r\n\r\n") {
        assert!(headers.len() < 4096);
        tcp.read_exact(&mut byte).unwrap();
        headers.push(byte[0]);
    }
    assert!(headers.starts_with(b"GET "));
}

#[test]
fn pending_handshake_cleans_up_at_cancellation_or_absolute_deadline() {
    use std::io::Read;
    for cancel in [true, false] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (accepted, tcp_open) = mpsc::sync_channel(1);
        let peer = thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            read_upgrade(&mut tcp);
            accepted.send(()).unwrap();
            assert_eq!(tcp.read(&mut [0]).unwrap(), 0);
        });
        let timeout = if cancel {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(500)
        };
        let slot = LocalOpenSlot::default();
        let id = NonZeroU64::MIN;
        let mut round =
            LoopbackRound::begin_connect(port, id, "en", slot, Instant::now() + timeout).unwrap();
        tcp_open.recv_timeout(Duration::from_secs(2)).unwrap();
        round.audio(&[0; 640]).unwrap();
        if cancel {
            round.cancel();
        }
        assert_eq!(round.receive(), Err(Failure::Transport));
        peer.join().unwrap();
    }
}

#[test]
fn cancelling_unpublished_upgrade_result_closes_that_wire_without_reading_ready() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (upgraded, local_open) = mpsc::sync_channel(1);
    let peer = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut wire = accept(tcp).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(wire.read().unwrap().to_text().unwrap()).unwrap(),
            json!({"kind":"open","round":1,"language":"en"})
        );
        wire.send(Message::text(json!({"kind":"ready","round":1}).to_string()))
            .unwrap();
        upgraded.send(()).unwrap();
        assert!(!matches!(
            wire.read(),
            Ok(Message::Binary(_) | Message::Text(_))
        ));
    });
    let mut round = LoopbackRound::begin_connect(
        port,
        NonZeroU64::MIN,
        "en",
        LocalOpenSlot::default(),
        Instant::now() + Duration::from_secs(2),
    )
    .unwrap();
    round.audio(&[0; 640]).unwrap();
    local_open.recv_timeout(Duration::from_secs(2)).unwrap();
    // The handshake finished, but the capture owner hasn't taken the helper's result.
    // Both orderings of queue send vs. cancel must close the old socket.
    round.cancel();
    assert_eq!(round.receive(), Err(Failure::Transport));
    peer.join().unwrap();
}
