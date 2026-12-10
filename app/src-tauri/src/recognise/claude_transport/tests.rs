//! Local two-endpoint checks of the ported connection. The peer below is a plain
//! `ws://127.0.0.1` listener scripted with the original helper's frames; it is not a
//! recognizer and proves nothing about the real service.
use super::*;
use crate::recognise::{adapter::Adapter, session::Output};
use std::net::TcpListener;
use std::thread::JoinHandle;
use tungstenite::handshake::server::{Request, Response as ServerResponse};

fn id(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

const AGENT: &str = "tingzi-test";

struct Peer {
    url: String,
    thread: JoinHandle<Vec<String>>,
}

/// One connection with no vocabulary. `script` gets the socket after checking the upgrade headers
/// and the initial KeepAlive, and returns a log of what it read.
fn spawn_peer(
    script: impl FnOnce(&mut WebSocket<TcpStream>, &mut Vec<String>) + Send + 'static,
) -> Peer {
    spawn_peer_terms(&[], script)
}

/// The same, with `terms` as the client's vocabulary: the peer checks that what arrives on the
/// wire is exactly what the filter in `config_keyterms` says should.
fn spawn_peer_terms(
    terms: &[String],
    script: impl FnOnce(&mut WebSocket<TcpStream>, &mut Vec<String>) + Send + 'static,
) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!(
        "ws://{}/api/ws/speech_to_text/voice_stream",
        listener.local_addr().unwrap()
    );
    let url = voice_stream_url(&base, "en").unwrap();
    let expected = config_keyterms(terms);
    let thread = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut log = Vec::new();
        let mut socket = tungstenite::accept_hdr(tcp, |req: &Request, res: ServerResponse| {
            let h = req.headers();
            assert_eq!(h["authorization"], "Bearer secret-token");
            assert_eq!(h["x-app"], "cli");
            assert_eq!(h["anthropic-client-platform"], "claude_code_cli");
            assert_eq!(h["user-agent"], AGENT);
            assert_eq!(
                h.get("x-config-keyterms")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
                expected,
                "the vocabulary is one header, and no header when nothing survives the filter"
            );
            assert!(req.uri().query().unwrap().contains("encoding=linear16"));
            Ok(res)
        })
        .unwrap();
        let first = socket.read().unwrap();
        assert_eq!(first.to_text().unwrap(), r#"{"type":"KeepAlive"}"#);
        script(&mut socket, &mut log);
        log
    });
    Peer { url, thread }
}

fn connect(url: &str, run: NonZeroU64) -> Result<ClaudeStream, DialError> {
    connect_terms(url, run, &[])
}

fn connect_terms(url: &str, run: NonZeroU64, terms: &[String]) -> Result<ClaudeStream, DialError> {
    dial(
        run,
        &Dial {
            url,
            bearer: "secret-token",
            user_agent: AGENT,
            keyterms: terms,
        },
        Instant::now() + Duration::from_secs(5),
        &|| false,
    )
}

fn text(socket: &mut WebSocket<TcpStream>, body: &str) {
    socket.send(Message::text(body)).unwrap();
}

/// Read until the next data frame, logging audio sizes and control text.
fn next(socket: &mut WebSocket<TcpStream>, log: &mut Vec<String>) -> String {
    loop {
        let entry = match socket.read() {
            Ok(Message::Binary(b)) => format!("pcm:{}", b.len()),
            Ok(Message::Text(t)) => t.to_string(),
            Ok(Message::Close(_)) => "close".into(),
            Ok(_) => continue,
            Err(_) => "eof".into(),
        };
        log.push(entry.clone());
        return entry;
    }
}

/// Poll the adapter until something other than Pending happens or the time is up.
fn notice(adapter: &mut Adapter<ClaudeStream>, within: Duration) -> Option<Output> {
    let end = Instant::now() + within;
    while Instant::now() < end {
        match adapter.poll() {
            Ok(Poll::Ready(Some(n))) => return Some(n.output),
            Ok(Poll::Ready(None)) | Ok(Poll::Pending) => {
                let _ = adapter.transport().wait();
            }
            Err(why) => return Some(Output::Error(why)),
        }
    }
    None
}

const SECOND: Duration = Duration::from_secs(3);

#[test]
fn builds_the_cli_request_with_its_seven_query_parameters() {
    let url = voice_stream_url(VOICE_STREAM_URL, "").unwrap();
    let parsed = url::Url::parse(&url).unwrap();
    let joined: Vec<String> = parsed
        .query_pairs()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    assert_eq!(
        joined,
        [
            "encoding=linear16",
            "sample_rate=16000",
            "channels=1",
            "endpointing_ms=300",
            "utterance_end_ms=1000",
            "language=en",
            "use_conversation_engine=true",
        ]
    );
    assert!(url.starts_with("wss://api.anthropic.com/api/ws/speech_to_text/voice_stream?"));
    // Vocabulary rides on a header, and this client names no recognition engine in the query.
    assert!(!url.contains("keyterms"), "{url}");
    assert!(!url.contains("stt_provider"), "{url}");

    let zh = voice_stream_url(VOICE_STREAM_URL, "zh-TW").unwrap();
    assert!(zh.contains("language=zh-TW"), "{zh}");
    assert_eq!(voice_stream_url("https://api.anthropic.com/x", "en"), None);
}

#[test]
fn the_vocabulary_header_keeps_printable_ascii_up_to_1024_bytes() {
    let terms = |values: &[&str]| config_keyterms(&values.iter().map(|v| v.to_string()).collect::<Vec<_>>());
    assert_eq!(terms(&[]), None);
    // A comma separates terms on the wire, so one inside a term becomes a space.
    assert_eq!(terms(&["ECG,  monitor"]).as_deref(), Some("ECG monitor"));
    assert_eq!(terms(&["  台大醫院  "]).as_deref(), None, "only Chinese leaves nothing");
    // Repeats go, but only in the case the service itself would not have matched.
    assert_eq!(terms(&["ECG", "ecg", "ECG"]).as_deref(), Some("ECG,ecg"));
    // The limit is the whole header, separator included: a term that fills it to 1024 bytes
    // is kept, and the next one that would pass 1024 is not.
    let fills = "a".repeat(1022);
    assert_eq!(
        terms(&[fills.as_str(), "b"]).as_deref(),
        Some(format!("{fills},b").as_str())
    );
    let long = "a".repeat(1023);
    assert_eq!(terms(&[long.as_str(), "b"]).as_deref(), Some(long.as_str()));
    assert_eq!(
        terms(&["🧪", "MCP"]).as_deref(),
        Some("MCP"),
        "a term with nothing left is skipped, not counted against the limit"
    );
}

#[test]
fn the_peer_sees_the_vocabulary_as_one_header() {
    let terms = vec!["台大醫院".into(), "ECG,  monitor".into(), "ECG".into()];
    let peer = spawn_peer_terms(&terms, |socket, log| {
        let ended = next(socket, log);
        assert!(ended == "eof" || ended == "close", "{ended}");
    });
    // What arrives is the point, and the upgrade callback checks it; this lets the socket go.
    drop(connect_terms(&peer.url, id(7), &terms).unwrap());
    peer.thread.join().unwrap();
}

#[test]
fn chinese_only_terms_never_reach_a_header_or_the_address() {
    let terms: Vec<String> = vec!["台大醫院".into(), "  阿斯匹靈 ".into(), "糖化血色素".into()];
    assert_eq!(config_keyterms(&terms), None);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("ws://{}/api/ws/speech_to_text/voice_stream", listener.local_addr().unwrap());
    let url = voice_stream_url(&base, "zh-TW").unwrap();
    let words = terms.clone();
    let thread = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut socket = tungstenite::accept_hdr(tcp, |req: &Request, res: ServerResponse| {
            assert!(req.headers().get("x-config-keyterms").is_none(), "no vocabulary header at all");
            let uri = url::form_urlencoded::parse(req.uri().to_string().as_bytes())
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            let mut seen = vec![uri, req.uri().to_string()];
            for value in req.headers().values() {
                seen.push(String::from_utf8_lossy(value.as_bytes()).into_owned());
            }
            for word in &words {
                let word = word.trim();
                assert!(seen.iter().all(|part| !part.contains(word)), "{word} was sent in {seen:?}");
            }
            assert!(seen.iter().all(|part| part.is_ascii()), "only ASCII leaves the computer: {seen:?}");
            Ok(res)
        })
        .unwrap();
        let first = socket.read().unwrap();
        assert_eq!(first.to_text().unwrap(), r#"{"type":"KeepAlive"}"#);
    });
    drop(connect_terms(&url, id(8), &terms).unwrap());
    thread.join().unwrap();
}

#[test]
fn full_connection_window_flushes_byte_exact_audio_in_legal_frames() {
    let seconds = crate::recognise::claude::CONNECT_SECONDS;
    let expected: Vec<_> = (0..usize::from(seconds) * 32_000)
        .map(|n| (n % 251) as u8)
        .collect();
    let captured = expected.clone();
    let peer = spawn_peer(move |socket, _log| {
        let mut bytes = Vec::new();
        while bytes.len() < expected.len() {
            let Message::Binary(packet) = socket.read().unwrap() else {
                panic!("expected complete pre-roll before stop");
            };
            assert!(crate::recognise::claude_wire::audio(&packet).is_some());
            bytes.extend_from_slice(&packet);
        }
        assert_eq!(bytes, expected);
        assert_eq!(socket.read().unwrap().to_text().unwrap(), r#"{"type":"CloseStream"}"#);
        text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        assert!(matches!(socket.read(), Ok(Message::Close(_))));
    });
    let wire = connect(&peer.url, id(31)).unwrap();
    let mut adapter = Adapter::with_preroll(id(31), "en", wire, seconds).unwrap();
    for block in captured.chunks(640) {
        adapter.audio(block).unwrap();
    }
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    adapter.stop_after_tail().unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Final));
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Completed(None)));
    adapter.finish_close();
    peer.thread.join().unwrap();
}

#[test]
fn streams_pcm_then_close_stream_and_delivers_one_whole_round_after_the_endpoint() {
    let peer = spawn_peer(|socket, log| {
        for _ in 0..3 {
            assert_eq!(next(socket, log), "pcm:640");
        }
        text(socket, r#"{"type":"TranscriptText","data":"你好"}"#);
        text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        text(socket, r#"{"type":"TranscriptText","data":"世"}"#);
        // The stop request queued behind two more packets: CloseStream must follow them.
        assert_eq!(next(socket, log), "pcm:640");
        assert_eq!(next(socket, log), "pcm:640");
        assert_eq!(next(socket, log), r#"{"type":"CloseStream"}"#);
        text(socket, r#"{"type":"TranscriptText","data":"世界"}"#);
        text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        assert_eq!(next(socket, log), "close");
    });
    let mut adapter = Adapter::new(id(7), "zh-TW", connect(&peer.url, id(7)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    for _ in 0..3 {
        adapter.audio(&[0; 640]).unwrap();
    }
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("你好".into()))
    );
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Segment {
            sequence: 1,
            text: "你好".into()
        })
    );
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("世".into()))
    );
    adapter.audio(&[0; 640]).unwrap();
    adapter.audio(&[0; 640]).unwrap();
    adapter.stop_after_tail().unwrap();
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("世界".into()))
    );
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Segment {
            sequence: 2,
            text: "世界".into()
        })
    );
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Final));
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Completed(Some(crate::live_diff::join(
            "你好", "世界"
        ))))
    );
    adapter.finish_close();
    let log = peer.thread.join().unwrap();
    assert_eq!(log.iter().filter(|e| *e == "pcm:640").count(), 5);
}

#[test]
fn no_data_recovers_the_interim_without_confirming_or_replaying_it() {
    let peer = spawn_peer(|socket, log| {
        text(socket, r#"{"type":"TranscriptText","data":"hold"}"#);
        assert_eq!(next(socket, log), r#"{"type":"CloseStream"}"#);
        // Say nothing: the 1.5 s no-data timer resolves the round.
        assert_eq!(next(socket, log), "close");
    });
    let mut adapter = Adapter::new(id(3), "en", connect(&peer.url, id(3)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("hold".into()))
    );
    let stopped = Instant::now();
    adapter.stop_after_tail().unwrap();
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Recovered(RecoveredDraft {
            reason: RecoveryReason::NoData,
            text: "hold".into(),
        }))
    );
    let waited = stopped.elapsed();
    assert!(
        waited >= Duration::from_millis(1_450) && waited < Duration::from_millis(2_500),
        "{waited:?}"
    );
    adapter.finish_close();
    peer.thread.join().unwrap();
}

#[test]
fn post_stop_text_with_no_endpoint_recovers_the_tail_at_the_final_deadline() {
    let peer = spawn_peer(|socket, log| {
        assert_eq!(next(socket, log), r#"{"type":"CloseStream"}"#);
        text(socket, r#"{"type":"TranscriptInterim","data":"last draft"}"#);
        assert_eq!(next(socket, log), "close");
    });
    let mut adapter = Adapter::new(id(12), "en", connect(&peer.url, id(12)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    adapter.stop_after_tail().unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Interim("last draft".into())));
    assert_eq!(
        notice(&mut adapter, Duration::from_secs(7)),
        Some(Output::Recovered(RecoveredDraft {
            reason: RecoveryReason::Deadline,
            text: "last draft".into(),
        }))
    );
    adapter.finish_close();
    peer.thread.join().unwrap();
}

#[test]
fn peer_close_resolves_the_round_after_stop_and_during_recording() {
    let peer = spawn_peer(|socket, log| {
        text(socket, r#"{"type":"TranscriptText","data":"tail"}"#);
        assert_eq!(next(socket, log), r#"{"type":"CloseStream"}"#);
        socket.close(None).unwrap();
        let _ = socket.flush();
    });
    let mut adapter = Adapter::new(id(4), "en", connect(&peer.url, id(4)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("tail".into()))
    );
    adapter.stop_after_tail().unwrap();
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Recovered(RecoveredDraft {
            reason: RecoveryReason::PeerClosed,
            text: "tail".into(),
        }))
    );
    peer.thread.join().unwrap();

    // A peer close during recording keeps segment + tail as a single unconfirmed draft.
    let peer = spawn_peer(|socket, _| {
        text(socket, r#"{"type":"TranscriptText","data":"第一句"}"#);
        text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        text(socket, r#"{"type":"TranscriptText","data":"第二"}"#);
        socket.close(None).unwrap();
        let _ = socket.flush();
    });
    let mut adapter = Adapter::new(id(5), "zh-TW", connect(&peer.url, id(5)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("第一句".into()))
    );
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Segment {
            sequence: 1,
            text: "第一句".into()
        })
    );
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("第二".into()))
    );
    // Nothing else is reported, and the recording thread is told to stop capture once.
    assert_eq!(notice(&mut adapter, Duration::from_millis(200)), None);
    assert!(take_peer_ended(id(5)));
    assert!(!take_peer_ended(id(5)));
    // The capture tail still drains into the ended round without failing it.
    adapter.audio(&[0; 640]).unwrap();
    adapter.stop_after_tail().unwrap();
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Recovered(RecoveredDraft {
            reason: RecoveryReason::PeerClosed,
            text: crate::live_diff::join("第一句", "第二"),
        }))
    );
    peer.thread.join().unwrap();

    // Before the first KeepAlive is even read the peer may vanish; the dial still succeeds
    // and the round ends without text once stopped.
    let peer = spawn_peer(|socket, _| {
        socket.close(None).unwrap();
        let _ = socket.flush();
    });
    let mut adapter = Adapter::new(id(11), "en", connect(&peer.url, id(11)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    assert_eq!(notice(&mut adapter, Duration::from_millis(200)), None);
    assert!(take_peer_ended(id(11)));
    adapter.stop_after_tail().unwrap();
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Error(Failure::MissingFinal))
    );
    peer.thread.join().unwrap();
}

#[test]
fn failed_audio_or_close_write_preserves_observed_text_without_confirming_it() {
    for (run, packet) in [(40, Uplink::Audio(vec![0; 4])), (41, Uplink::EndAudio)] {
        // Shut only this loopback socket's write side: deterministic error before its next read.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let socket = WebSocket::from_raw_socket(Stream::Plain(client), tungstenite::protocol::Role::Client, None);
        let (uplink, audio) = mpsc::sync_channel(1);
        let (emit, events) = mpsc::sync_channel(DOWNLINK_REPORTS);
        let mut round = CloudRound::default();
        round.opened(Duration::ZERO);
        round.received(&Frame::decode(br#"{"type":"TranscriptInterim","data":"keep"}"#).unwrap());
        let mut helper = Helper {
            run: id(run), socket, audio, emit,
            shared: Arc::new(Shared { state: AtomicU8::new(LIVE), notice: Mutex::new(None) }),
            round, epoch: Instant::now(), committed: String::new(), pending_interim: None, end_sent: false,
        };
        uplink.send(packet).unwrap();
        assert!(matches!(helper.tick(), Next::Exit));
        assert!(matches!(events.try_recv(), Ok(Out::PeerEnded(text)) if text == "keep"));
        assert!(events.try_recv().is_err()); // no promoted segment, Final or Completed
        // The owner can get EndAudio into the channel before learning the socket already closed.
        let (tx, _rx) = mpsc::sync_channel(1);
        let (_tx, reports) = mpsc::channel();
        let mut stream = ClaudeStream { run: id(run), uplink: tx, events: reports,
            queue: VecDeque::new(), peer_ended: None, shared: helper.shared.clone(),
            ended: true, finished: false };
        stream.accept(Out::PeerEnded("keep".into()));
        assert!(matches!(stream.poll().unwrap(),
            Poll::Ready(Some((_, Event::Recovered(RecoveredDraft { reason: RecoveryReason::PeerClosed, .. }))))));
    }
}

#[test]
fn service_errors_are_kept_as_notices_without_ending_the_round() {
    let peer = spawn_peer(|socket, log| {
        text(
            socket,
            r#"{"type":"TranscriptError","error_code":"INVALID_AUDIO","description":"bad audio"}"#,
        );
        text(socket, "not json");
        text(socket, r#"{"type":"TranscriptText","data":"still here"}"#);
        let end = next(socket, log);
        assert!(end == "close" || end == "eof", "{end}");
    });
    let mut adapter = Adapter::new(id(6), "en", connect(&peer.url, id(6)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    assert_eq!(
        notice(&mut adapter, SECOND),
        Some(Output::Interim("still here".into()))
    );
    assert_eq!(
        adapter.transport().notice(),
        Some(ServiceNotice {
            code: Some("INVALID_AUDIO".into()),
            description: Some("bad audio".into())
        })
    );
    let (seq, latest) = latest_notice(id(6)).unwrap();
    assert!(seq >= 1);
    assert_eq!(latest.code.as_deref(), Some("INVALID_AUDIO"));
    assert!(latest_notice(id(60)).is_none());
    adapter.cancel();
    peer.thread.join().unwrap();
}

#[test]
fn heartbeat_repeats_every_eight_seconds_while_quiet() {
    let peer = spawn_peer(|socket, log| {
        let started = Instant::now();
        assert_eq!(next(socket, log), r#"{"type":"KeepAlive"}"#);
        let gap = started.elapsed();
        assert!(
            gap >= Duration::from_millis(7_900) && gap < Duration::from_millis(9_000),
            "{gap:?}"
        );
    });
    let mut stream = connect(&peer.url, id(8)).unwrap();
    let _ = stream.poll();
    peer.thread.join().unwrap();
    stream.close();
}

#[test]
fn refused_upgrade_reports_the_status_and_cancel_stops_before_dialing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/v", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let _ = tungstenite::accept_hdr(tcp, |_: &Request, _| {
            let mut res = tungstenite::handshake::server::ErrorResponse::new(None);
            *res.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
            Err(res)
        });
    });
    assert_eq!(connect(&url, id(9)).err(), Some(DialError::Refused(401)));
    server.join().unwrap();

    let result = dial(
        id(9),
        &Dial {
            url: &url,
            bearer: "x",
            user_agent: AGENT,
            keyterms: &[],
        },
        Instant::now() + SECOND,
        &|| true,
    );
    assert_eq!(result.err(), Some(DialError::Cancelled));
    let expired = dial(
        id(9),
        &Dial {
            url: &url,
            bearer: "x",
            user_agent: AGENT,
            keyterms: &[],
        },
        Instant::now(),
        &|| false,
    );
    assert_eq!(expired.err(), Some(DialError::Network));
}

#[test]
fn cancel_releases_the_connection_promptly_and_refuses_more_audio() {
    let peer = spawn_peer(|socket, log| {
        let started = Instant::now();
        // The original `shutdown` control: ws.close(), not a dropped socket.
        assert_eq!(next(socket, log), "close");
        assert!(started.elapsed() < Duration::from_secs(1));
    });
    let mut adapter = Adapter::new(id(10), "en", connect(&peer.url, id(10)).unwrap()).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    adapter.cancel();
    assert!(adapter.transport().send_pcm(&[0; 640]).is_err());
    peer.thread.join().unwrap();
}

#[test]
fn tls_configuration_uses_the_bundled_roots() {
    let config = tls_config().unwrap();
    assert!(config.alpn_protocols.is_empty());
}

#[test]
fn handshake_observation_reports_actual_peer_end_not_the_local_cancel_flag() {
    let peer = spawn_peer(|socket, _| socket.close(None).unwrap());
    let mut stream = connect(&peer.url, id(610)).unwrap();
    assert_eq!(stream.observe_handshake(SECOND), Observation::PeerEnded);
    assert!(!take_peer_ended(id(610))); // probe did not signal production capture
    peer.thread.join().unwrap();
}

#[test]
fn quiet_handshake_is_unknown_not_proof_of_liveness_or_a_close_handshake() {
    let peer = spawn_peer(|socket, log| assert_eq!(next(socket, log), "close"));
    let mut stream = connect(&peer.url, id(611)).unwrap();
    assert_eq!(stream.observe_handshake(TICK * 2), Observation::NoTerminalObserved);
    drop(stream);
    peer.thread.join().unwrap();
}

/// The matching pong is a wire barrier: the worker consumed everything before
/// it, without relying on a scheduler delay or polling away queued reports.
fn wire_barrier(socket: &mut WebSocket<TcpStream>) {
    let nonce = b"barrier".to_vec();
    socket.send(Message::Ping(nonce.clone().into())).unwrap();
    assert!(matches!(socket.read(), Ok(Message::Pong(data)) if data.as_ref() == nonce));
}

#[test]
fn stalled_consumer_keeps_only_latest_tail_and_preserves_all_segments_and_terminal_pair() {
    let (at, barrier) = mpsc::channel();
    let peer = spawn_peer(move |socket, log| {
        socket.get_ref().set_nodelay(true).unwrap();
        let segment = |socket: &mut WebSocket<TcpStream>| {
            text(socket, r#"{"type":"TranscriptInterim","data":"superseded"}"#);
            text(socket, r#"{"type":"TranscriptInterim","data":"x"}"#);
            text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        };
        for _ in 1..MAX_SEGMENTS {
            segment(socket);
        }
        wire_barrier(socket);
        at.send(()).unwrap();
        assert_eq!(next(socket, log), r#"{"type":"CloseStream"}"#);
        segment(socket);
        wire_barrier(socket);
        at.send(()).unwrap();
        assert_eq!(next(socket, log), "close");
    });
    let run = id(612);
    let mut adapter = Adapter::new(run, "en", connect(&peer.url, run).unwrap()).unwrap();
    barrier.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Ready));
    adapter.stop_after_tail().unwrap();
    barrier.recv_timeout(SECOND).unwrap();
    for sequence in 1..=MAX_SEGMENTS {
        assert_eq!(notice(&mut adapter, SECOND), Some(Output::Interim("x".into())));
        assert_eq!(notice(&mut adapter, SECOND), Some(Output::Segment { sequence, text: "x".into() }));
    }
    assert_eq!(notice(&mut adapter, SECOND), Some(Output::Final));
    assert_eq!(notice(&mut adapter, SECOND),
        Some(Output::Completed(Some(vec!["x"; MAX_SEGMENTS].join(" ")))));
    adapter.finish_close();
    peer.thread.join().unwrap();
}

#[test]
fn accumulated_downlink_text_fails_before_slow_owner_reads_it() {
    let first = "x".repeat(MAX_TEXT - 1);
    let body = serde_json::json!({"type":"TranscriptInterim", "data":first}).to_string();
    let peer = spawn_peer(move |socket, log| {
        text(socket, &body);
        text(socket, r#"{"type":"TranscriptEndpoint"}"#);
        text(socket, r#"{"type":"TranscriptInterim","data":"超"}"#);
        assert_eq!(next(socket, log), "close"); // owner has not polled once
    });
    let run = id(613);
    let mut stream = connect(&peer.url, run).unwrap();
    peer.thread.join().unwrap();
    assert!(matches!(stream.poll(), Ok(Poll::Ready(Some((_, Event::Ready))))));
    assert!(matches!(stream.poll(), Ok(Poll::Ready(Some((_, Event::Interim(t))))) if t == first));
    assert!(matches!(stream.poll(), Ok(Poll::Ready(Some((_, Event::Segment { sequence: 1, .. }))))));
    assert!(matches!(stream.poll(), Ok(Poll::Ready(Some((_, Event::Error(Failure::Protocol)))))));
    // The peer has closed, but the stream's own worker may still be ending: until it drops its
    // channel the poll is Pending. Wait for that, then expect a failure, never more text.
    let deadline = Instant::now() + Duration::from_secs(2);
    let last = loop {
        match stream.poll() {
            Ok(Poll::Pending) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => break other,
        }
    };
    assert!(last.is_err()); // no confirmed or recovered text after capacity failure
}
