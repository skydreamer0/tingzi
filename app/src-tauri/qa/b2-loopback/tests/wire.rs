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
        send(&mut peer, json!({"kind":"completed","round":ID-1}));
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
    assert_eq!(local.receive(), Ok(None)); // duplicate Final
    assert_eq!(local.receive(), Ok(None)); // other round's Completed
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

#[test]
fn socket_updates_the_product_preview_in_place_then_releases_one_generation_bound_final() {
    use tingzi_b2_loopback::streaming_preview::Preview;
    let (mut r, peer) = setup(|mut peer| {
        ready(&mut peer);
        for s in ["初稿", "修正 draft。", "修正 draft。"] {
            send(&mut peer, json!({"kind":"interim","round":ID,"text":s}));
        }
        finish(&mut peer);
        send(
            &mut peer,
            json!({"kind":"final","round":ID,"text":"最後的 draft。"}),
        );
        send(&mut peer, json!({"kind":"completed","round":ID}));
    });
    let mut view = Preview::default();
    view.begin(ID);
    for (changed, expected) in [
        (false, None),
        (true, Some("初稿")),
        (true, Some("修正 draft。")),
        (false, Some("修正 draft。")),
    ] {
        let (dirty, text) = r.receive_into(&mut view).unwrap();
        assert_eq!(dirty, changed);
        assert!(text.is_none());
        assert_eq!(
            view.sentences
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>()
        );
    }
    r.stop().unwrap();
    assert!(r.receive_into(&mut view).unwrap().1.is_none());
    let (changed, confirmed) = r.receive_into(&mut view).unwrap();
    assert!(changed);
    assert!(!view.visible());
    let confirmed = confirmed.unwrap();
    assert_eq!(
        (confirmed.round.get(), confirmed.text.as_str()),
        (ID, "最後的 draft。")
    );
    peer.join().unwrap();
}

#[test]
fn an_old_socket_cannot_clear_or_deliver_to_a_new_recording_preview() {
    use tingzi_b2_loopback::streaming_preview::Preview;
    let (mut r, peer) = setup(|mut peer| {
        ready(&mut peer);
        send(
            &mut peer,
            json!({"kind":"interim","round":ID,"text":"上輪"}),
        );
        finish(&mut peer);
        send(
            &mut peer,
            json!({"kind":"final","round":ID,"text":"舊定稿"}),
        );
        send(&mut peer, json!({"kind":"completed","round":ID}));
    });
    let mut view = Preview::default();
    view.begin(ID);
    assert!(!r.receive_into(&mut view).unwrap().0);
    assert!(r.receive_into(&mut view).unwrap().0);
    r.stop().unwrap();
    view.begin(ID + 1);
    view.update(ID + 1, |p| {
        p.sentences.push("新一輪".into());
        true
    });
    for _ in 0..2 {
        let (changed, text) = r.receive_into(&mut view).unwrap();
        assert!(!changed && text.is_none());
    }
    assert!(!r.cancel_preview(&mut view));
    assert!(r.receive_into(&mut view).is_err());
    assert_eq!(view.sentences, vec!["新一輪".to_string()]);
    peer.join().unwrap();
}

#[test]
fn committed_preview_survives_tail_revisions_and_is_never_a_delivery() {
    use tingzi_b2_loopback::streaming_preview::Preview;
    let (mut round, peer) = setup(|mut peer| {
        ready(&mut peer);
        for event in [
            json!({"kind":"interim","round":ID,"text":"明天"}),
            json!({"kind":"interim","round":ID,"text":"明天開會"}),
            json!({"kind":"segment","round":ID,"sequence":1,"text":"明天開會。"}),
            json!({"kind":"segment","round":ID,"sequence":1,"text":"不能改寫首段"}),
            json!({"kind":"segment","round":ID - 1,"sequence":2,"text":"上一輪段落"}),
            json!({"kind":"segment","round":ID,"sequence":3,"text":"不能跳號"}),
            json!({"kind":"interim","round":ID,"text":"看 ECG"}),
            json!({"kind":"interim","round":ID,"text":"看 ECG 與 MRI"}),
            json!({"kind":"interim","round":ID,"text":""}),
            json!({"kind":"segment","round":ID,"sequence":2,"text":"準備報告。"}),
        ] {
            send(&mut peer, event);
        }
        finish(&mut peer);
        send(
            &mut peer,
            json!({"kind":"final","round":ID,"text":"明天開會，請準備報告。"}),
        );
        // Once the definitive text arrives, later preview messages cannot revise anything.
        send(
            &mut peer,
            json!({"kind":"segment","round":ID,"sequence":3,"text":"晚到的段落"}),
        );
        send(&mut peer, json!({"kind":"completed","round":ID}));
    });
    let mut preview = Preview::default();
    preview.begin(ID);
    for (dirty, version, stable, lines) in [
        (false, 1, 0, vec![]),
        (true, 2, 0, vec!["明天"]),
        (true, 3, 0, vec!["明天開會"]),
        (true, 4, 1, vec!["明天開會。"]),
        (false, 4, 1, vec!["明天開會。"]),
        (false, 4, 1, vec!["明天開會。"]),
        (false, 4, 1, vec!["明天開會。"]),
        (true, 5, 1, vec!["明天開會。", "看 ECG"]),
        (true, 6, 1, vec!["明天開會。", "看 ECG 與 MRI"]),
        (true, 7, 1, vec!["明天開會。"]),
        (true, 8, 2, vec!["明天開會。", "準備報告。"]),
    ] {
        let (changed, delivery) = round.receive_into(&mut preview).unwrap();
        assert_eq!(changed, dirty);
        assert!(delivery.is_none());
        assert_eq!(
            serde_json::to_value(&preview).unwrap(),
            json!({
                "recording_id":ID, "version":version, "segments":stable, "sentences":lines,
                "pending":0, "fallback":false,
            })
        );
    }
    round.stop().unwrap();
    for _ in 0..2 {
        let (changed, delivery) = round.receive_into(&mut preview).unwrap();
        assert!(!changed && delivery.is_none());
    }
    let (changed, delivery) = round.receive_into(&mut preview).unwrap();
    assert!(changed && !preview.visible());
    let delivery = delivery.unwrap();
    assert_eq!(delivery.round.get(), ID);
    assert_eq!(delivery.text, "明天開會，請準備報告。");
    assert!(round.receive_into(&mut preview).is_err());
    peer.join().unwrap();
}

#[test]
fn cancelling_after_a_stable_segment_clears_only_that_round() {
    use tingzi_b2_loopback::streaming_preview::Preview;
    let (mut round, peer) = setup(|mut peer| {
        ready(&mut peer);
        send(
            &mut peer,
            json!({"kind":"segment","round":ID,"sequence":1,"text":"不可貼上"}),
        );
        assert!(peer.read().is_err());
    });
    let mut preview = Preview::default();
    preview.begin(ID);
    assert!(round.receive_into(&mut preview).unwrap().1.is_none());
    assert!(round.receive_into(&mut preview).unwrap().1.is_none());
    assert_eq!(preview.sentences, ["不可貼上"]);
    assert!(round.cancel_preview(&mut preview));
    assert!(!preview.visible());
    preview.begin(ID + 1);
    assert!(round.receive_into(&mut preview).is_err());
    assert_eq!(
        serde_json::to_value(&preview).unwrap()["recording_id"],
        ID + 1
    );
    peer.join().unwrap();
}
