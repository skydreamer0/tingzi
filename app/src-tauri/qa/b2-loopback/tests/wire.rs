//! A real loopback WebSocket peer with scripted *events*, not recognition.
use serde_json::{json, Value};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::num::NonZeroU64;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tingzi_b2_loopback::{Failure, LoopbackRound, Output};
use tungstenite::{accept, Message, WebSocket};

type Peer = WebSocket<TcpStream>;
const ID: u64 = 41;

fn text(peer: &mut Peer) -> Value {
    serde_json::from_str(peer.read().unwrap().to_text().unwrap()).unwrap()
}

fn send(peer: &mut Peer, value: Value) {
    peer.send(Message::text(value.to_string())).unwrap();
}

fn setup(f: impl FnOnce(Peer) + Send + 'static) -> (LoopbackRound, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let worker = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut peer = accept(tcp).unwrap();
        assert_eq!(
            text(&mut peer),
            json!({"kind":"open","round":ID,"language":"zh-TW"})
        );
        f(peer)
    });
    (
        LoopbackRound::connect(port, NonZeroU64::new(ID).unwrap(), "zh-TW").unwrap(),
        worker,
    )
}

fn ready(peer: &mut Peer) {
    send(peer, json!({"kind":"ready","round":ID}));
}

fn finish(peer: &mut Peer) {
    assert_eq!(text(peer), json!({"kind":"stop","round":ID}));
}

fn out(local: &mut LoopbackRound) -> Output {
    let n = local.receive().unwrap().unwrap();
    assert_eq!(n.run.get(), ID);
    n.output
}

#[test]
fn buffered_onset_live_preview_tail_and_single_confirmed_delivery() {
    let (mut local, worker) = setup(|mut peer| {
        ready(&mut peer);
        assert_eq!(peer.read().unwrap().into_data().as_ref(), &[2, 0, 3, 0]);
        assert_eq!(peer.read().unwrap().into_data().as_ref(), &[4, 0]);
        send(
            &mut peer,
            json!({"kind":"interim","round":ID,"text":"測 Bluetooth"}),
        );
        assert_eq!(peer.read().unwrap().into_data().as_ref(), &[5, 0]);
        finish(&mut peer);
        send(&mut peer, json!({"kind":"final","round":ID-1,"text":"舊"}));
        for _ in 0..2 {
            send(
                &mut peer,
                json!({"kind":"final","round":ID,"text":"測 Bluetooth。"}),
            );
        }
        send(&mut peer, json!({"kind":"completed","round":ID}));
    });
    local.audio(&[2, 0]).unwrap();
    local.audio(&[3, 0]).unwrap();
    assert_eq!(out(&mut local), Output::Ready);
    local.audio(&[4, 0]).unwrap();
    assert_eq!(out(&mut local), Output::Interim("測 Bluetooth".into()));
    local.audio(&[5, 0]).unwrap();
    local.stop().unwrap();
    local.stop().unwrap();
    assert_eq!(local.receive(), Ok(None));
    assert_eq!(out(&mut local), Output::Final);
    assert_eq!(local.receive(), Ok(None));
    assert_eq!(
        out(&mut local),
        Output::Completed(Some("測 Bluetooth。".into()))
    );
    assert!(local.receive().is_err());
    worker.join().unwrap();
}

#[test]
fn orderly_or_abrupt_close_never_releases_unacknowledged_text() {
    for orderly in [false, true] {
        let (mut local, worker) = setup(move |mut peer| {
            ready(&mut peer);
            finish(&mut peer);
            send(&mut peer, json!({"kind":"final","round":ID,"text":"held"}));
            if orderly {
                peer.close(None).unwrap();
            }
        });
        assert_eq!(out(&mut local), Output::Ready);
        local.stop().unwrap();
        assert_eq!(out(&mut local), Output::Final);
        assert_eq!(local.receive(), Err(Failure::Transport));
        assert!(local.receive().is_err());
        worker.join().unwrap();
    }
}

#[test]
fn completed_without_final_cannot_return_a_preview() {
    let (mut local, worker) = setup(|mut peer| {
        ready(&mut peer);
        send(
            &mut peer,
            json!({"kind":"interim","round":ID,"text":"不完整"}),
        );
        finish(&mut peer);
        send(&mut peer, json!({"kind":"completed","round":ID}));
    });
    assert_eq!(out(&mut local), Output::Ready);
    assert_eq!(out(&mut local), Output::Interim("不完整".into()));
    local.stop().unwrap();
    assert_eq!(local.receive(), Err(Failure::MissingFinal));
    worker.join().unwrap();
}

#[test]
fn cancel_drops_queued_late_ack_without_delivery() {
    let (mut local, worker) = setup(|mut peer| {
        ready(&mut peer);
        finish(&mut peer);
        send(
            &mut peer,
            json!({"kind":"final","round":ID,"text":"withhold"}),
        );
        // Allow a cancellation to race an actual pending acknowledgement.
        let _ = peer.send(Message::text(
            json!({"kind":"completed","round":ID}).to_string(),
        ));
    });
    assert_eq!(out(&mut local), Output::Ready);
    local.stop().unwrap();
    assert_eq!(out(&mut local), Output::Final);
    local.cancel();
    assert!(local.receive().is_err());
    worker.join().unwrap();
}

#[test]
fn pre_ready_overflow_or_stop_closes_without_forwarding_an_onset() {
    for overflow in [false, true] {
        let (mut local, worker) = setup(|mut peer| {
            assert!(peer.read().is_err());
        });
        local.audio(&vec![0; 32000]).unwrap();
        if overflow {
            assert_eq!(local.audio(&[0, 0]), Err(Failure::Transport));
        } else {
            local.stop().unwrap();
        }
        assert!(local.receive().is_err());
        worker.join().unwrap();
    }
}

#[test]
fn late_completion_after_drain_deadline_cannot_deliver() {
    let (mut local, worker) = setup(|mut peer| {
        ready(&mut peer);
        finish(&mut peer);
        send(&mut peer, json!({"kind":"final","round":ID,"text":"held"}));
        thread::sleep(Duration::from_millis(2400));
        let _ = peer.send(Message::text(
            json!({"kind":"completed","round":ID}).to_string(),
        ));
    });
    assert_eq!(out(&mut local), Output::Ready);
    local.stop().unwrap();
    assert_eq!(out(&mut local), Output::Final);
    assert_eq!(local.receive(), Err(Failure::Transport));
    worker.join().unwrap();
}
