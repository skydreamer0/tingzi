//! Separate business completion from the actual RFC 6455 Close exchange.
use serde_json::{json, Value};
use std::io::Write;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::num::NonZeroU64;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tingzi_b2_loopback::{
    CancelHandle, CloseEvidence, CloseOutcome, Failure, LoopbackRound, Output,
};
use tungstenite::{accept, protocol::frame::coding::CloseCode, Message, WebSocket};

type Peer = WebSocket<TcpStream>;
const ID: u64 = 71;

fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn json_in(peer: &mut Peer) -> Value {
    serde_json::from_str(peer.read().unwrap().to_text().unwrap()).unwrap()
}

fn json_out(peer: &mut Peer, value: Value) {
    peer.send(Message::text(value.to_string())).unwrap();
}

fn open(listener: &TcpListener, id: u64) -> Peer {
    let (tcp, _) = listener.accept().unwrap();
    tcp.set_nodelay(true).unwrap();
    let wait = Some(Duration::from_secs(3));
    tcp.set_read_timeout(wait).unwrap();
    tcp.set_write_timeout(wait).unwrap();
    let mut peer = accept(tcp).unwrap();
    assert_eq!(
        json_in(&mut peer),
        json!({"kind":"open","round":id,"language":"zh-TW"})
    );
    json_out(&mut peer, json!({"kind":"ready","round":id}));
    peer
}

fn final_event(peer: &mut Peer, id: u64) {
    assert_eq!(json_in(peer), json!({"kind":"stop","round":id}));
    json_out(peer, json!({"kind":"final","round":id,"text":"本輪定稿"}));
}

fn completed(peer: &mut Peer, id: u64) {
    final_event(peer, id);
    json_out(peer, json!({"kind":"completed","round":id}));
}

fn local(port: u16, id: u64, cancel: CancelHandle) -> LoopbackRound {
    LoopbackRound::connect_cancellable(port, NonZeroU64::new(id).unwrap(), "zh-TW", cancel).unwrap()
}

fn run(peer: impl FnOnce(Peer) + Send + 'static) -> (LoopbackRound, JoinHandle<()>) {
    let (listener, port) = listen();
    let worker = thread::spawn(move || peer(open(&listener, ID)));
    (local(port, ID, CancelHandle::new()), worker)
}

fn out(round: &mut LoopbackRound) -> Output {
    round.receive().unwrap().unwrap().output
}

fn app_done(round: &mut LoopbackRound) {
    assert_eq!(out(round), Output::Ready);
    assert_eq!(round.finish_close(), None); // no side effects before business completion
    round.stop().unwrap();
    assert_eq!(out(round), Output::Final);
    assert_eq!(out(round), Output::Completed(Some("本輪定稿".into())));
    assert_eq!(round.close_evidence(), None);
    assert_eq!(round.receive(), Err(Failure::Transport)); // no second text or aborted handshake
}

fn saw_normal_close(peer: &mut Peer) {
    let msg = peer.read().unwrap();
    assert!(matches!(msg, Message::Close(Some(frame)) if frame.code == CloseCode::Normal));
}

fn evidence(round: &mut LoopbackRound, sent: bool, outcome: CloseOutcome) {
    let expected = Some(CloseEvidence { sent, outcome });
    assert_eq!(round.finish_close(), expected);
    assert_eq!(round.close_evidence(), expected);
    assert_eq!(round.finish_close(), expected); // no second socket action
    assert_eq!(round.receive(), Err(Failure::Transport));
}

#[test]
fn peer_close_is_observed_after_single_completed_and_remains_cached() {
    let (mut round, peer) = run(|mut peer| {
        completed(&mut peer, ID);
        saw_normal_close(&mut peer);
        let _ = peer.flush(); // Tungstenite queues the echo on reading our Close.
    });
    app_done(&mut round);
    evidence(&mut round, true, CloseOutcome::Peer { code: Some(1000) });
    peer.join().unwrap();
}

#[test]
fn tcp_fin_without_peer_close_is_not_a_good_close() {
    let (mut round, peer) = run(|mut peer| {
        completed(&mut peer, ID);
        saw_normal_close(&mut peer);
        // Drop tungstenite's queued echo without flushing, but finish TCP normally.
        peer.get_mut().shutdown(Shutdown::Both).unwrap();
    });
    app_done(&mut round);
    evidence(&mut round, true, CloseOutcome::Disconnected);
    peer.join().unwrap();
}

#[test]
fn missing_peer_close_has_a_fixed_bound_and_does_not_undo_completed() {
    use std::io::Read;
    let (mut round, peer) = run(|mut peer| {
        completed(&mut peer, ID);
        saw_normal_close(&mut peer);
        // Continue holding TCP open with no WebSocket echo. Read EOF to verify cleanup.
        let mut byte = [0u8];
        assert_eq!(peer.get_mut().read(&mut byte).unwrap(), 0);
    });
    let start = Instant::now();
    app_done(&mut round);
    evidence(&mut round, true, CloseOutcome::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(2));
    peer.join().unwrap();
}

#[test]
fn premature_normal_peer_close_replies_but_cannot_deliver_held_final() {
    let (mut round, peer) = run(|mut peer| {
        final_event(&mut peer, ID);
        // Empty Close is valid but carries no status code.
        peer.close(None).unwrap();
        assert_eq!(peer.read().unwrap(), Message::Close(None));
    });
    assert_eq!(out(&mut round), Output::Ready);
    round.stop().unwrap();
    assert_eq!(out(&mut round), Output::Final);
    assert_eq!(round.receive(), Err(Failure::Transport));
    evidence(&mut round, true, CloseOutcome::PeerBeforeCompleted);
    peer.join().unwrap();
}

#[test]
fn reserved_close_code_is_protocol_error_not_peer_success() {
    let (mut round, peer) = run(|mut peer| {
        completed(&mut peer, ID);
        saw_normal_close(&mut peer);
        // RFC 6455 reserves 1006 (0x03ee) for "no Close frame"; not legal on wire.
        peer.get_mut().write_all(&[0x88, 0x02, 0x03, 0xee]).unwrap();
    });
    app_done(&mut round);
    evidence(&mut round, true, CloseOutcome::Protocol);
    peer.join().unwrap();
}

#[test]
fn cancel_releases_the_closing_socket_and_fresh_connection_does_not_replay() {
    let (listener, port) = listen();
    let cancel = CancelHandle::new();
    let trigger = cancel.clone();
    let peer = thread::spawn(move || {
        let mut first = open(&listener, ID);
        completed(&mut first, ID);
        saw_normal_close(&mut first);
        trigger.cancel();
        drop(first);

        let mut second = open(&listener, ID + 1);
        assert_eq!(json_in(&mut second), json!({"kind":"stop","round":ID+1}));
        json_out(
            &mut second,
            json!({"kind":"final","round":ID,"text":"上一輪晚到"}),
        );
        json_out(&mut second, json!({"kind":"completed","round":ID}));
        json_out(
            &mut second,
            json!({"kind":"final","round":ID+1,"text":"新一輪"}),
        );
        json_out(&mut second, json!({"kind":"completed","round":ID+1}));
        saw_normal_close(&mut second);
        let _ = second.flush();
    });

    let mut first = local(port, ID, cancel);
    app_done(&mut first);
    evidence(&mut first, true, CloseOutcome::Cancelled);

    let mut second = local(port, ID + 1, CancelHandle::new());
    assert_eq!(out(&mut second), Output::Ready);
    second.stop().unwrap();
    assert_eq!(second.receive(), Ok(None));
    assert_eq!(second.receive(), Ok(None));
    assert_eq!(out(&mut second), Output::Final);
    assert_eq!(out(&mut second), Output::Completed(Some("新一輪".into())));
    evidence(&mut second, true, CloseOutcome::Peer { code: Some(1000) });
    peer.join().unwrap();
}
