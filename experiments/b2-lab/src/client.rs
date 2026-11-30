//! Deterministic, loopback-only fixture client. Never opens a microphone or credential store.
// Compile the same Rust session gate as the product; no app bundle, Tauri or
// hardware dependency is needed. The wire vocabulary below is lab-only.
#[path = "../../../app/src-tauri/src/recognise/session.rs"]
mod product_session;
use product_session::{Event, Finish, Gate, Output, Pcm16Le};
use serde_json::{json, Value};
use std::{
    env,
    io::ErrorKind,
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    num::NonZeroU64,
    process::ExitCode,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    client::{client_with_config, IntoClientRequest},
    error::ProtocolError,
    handshake::HandshakeError,
    http::HeaderValue,
    protocol::WebSocketConfig,
    Error as WsError, Message, WebSocket,
};

const SESSION: &str = "lab-session";
const USAGE: &str =
    "client --port PORT [--auth allow|missing|deny|invalid] [--cancel] [--timeout-ms 100..15000]";
const LIMIT: usize = 16 * 1024;

type Res<T> = Result<T, &'static str>;

struct Config {
    port: u16,
    auth: Option<&'static str>,
    cancel: bool,
    idle: Duration,
}

impl Config {
    fn parse(mut args: impl Iterator<Item = String>) -> Res<Self> {
        let mut port = None;
        let mut auth = Some("Bearer lab-allow");
        let mut cancel = false;
        let mut timeout = 900;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--port" => {
                    port = Some(
                        args.next()
                            .and_then(|s| s.parse::<u16>().ok())
                            .filter(|p| *p != 0)
                            .ok_or("usage")?,
                    );
                }
                "--auth" => {
                    auth = match args.next().as_deref() {
                        Some("allow") => Some("Bearer lab-allow"),
                        Some("missing") => None,
                        Some("deny") => Some("Bearer lab-deny"),
                        Some("invalid") => Some("Bearer lab-invalid"),
                        _ => return Err("usage"),
                    };
                }
                "--cancel" => cancel = true,
                "--timeout-ms" => {
                    timeout = args
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| (100..=15_000).contains(n))
                        .ok_or("usage")?;
                }
                _ => return Err("usage"),
            }
        }
        Ok(Self {
            port: port.ok_or("usage")?,
            auth,
            cancel,
            idle: Duration::from_millis(timeout),
        })
    }
}

fn io_class(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => "timeout",
        _ => "disconnect",
    }
}

fn ws_class(err: WsError) -> &'static str {
    match err {
        WsError::Http(r) if r.status().as_u16() == 401 => "auth_401",
        WsError::Http(r) if r.status().as_u16() == 403 => "auth_403",
        WsError::Http(r) if r.status().is_server_error() => "service_error",
        WsError::ConnectionClosed
        | WsError::AlreadyClosed
        | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => "disconnect",
        WsError::Io(e) => io_class(e.kind()),
        _ => "protocol",
    }
}

// 20ms at 16kHz. An integer square wave exercises sign, byte order and frame boundaries.
// Generate from a sample index, not wall time; recordings and ASR are deliberately absent.
pub(crate) fn pcm_frame(index: usize) -> [u8; 640] {
    let mut data = [0u8; 640];
    for (i, sample) in data.chunks_exact_mut(2).enumerate() {
        let t = (index * 320 + i) % 50;
        let value: i16 = if t < 25 { 4096 } else { -4096 };
        sample.copy_from_slice(&value.to_le_bytes());
    }
    data
}

fn check_event(v: &Value, expected: &str) -> Res<()> {
    if v["session"].as_str() != Some(SESSION) {
        return Err("protocol");
    }
    match v["type"].as_str() {
        Some("error") => Err("service_error"),
        Some(t) if t == expected => Ok(()),
        _ => Err("protocol"),
    }
}

// Don't let mock text fake a terminal DELIVER/ERROR line via newline, ESC, etc.
fn safe_text(v: &Value) -> Res<&str> {
    v["text"]
        .as_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or("protocol")
}

fn text(v: &Value) -> Res<&str> {
    safe_text(v).and_then(|s| (!s.is_empty()).then_some(s).ok_or("protocol"))
}

fn event(ws: &mut WebSocket<TcpStream>, expected: &str) -> Res<Value> {
    for _ in 0..32 {
        match ws.read().map_err(ws_class)? {
            Message::Text(data) => {
                let v = serde_json::from_str(data.as_str()).map_err(|_| "protocol")?;
                check_event(&v, expected)?;
                return Ok(v);
            }
            Message::Ping(_) => ws.flush().map_err(ws_class)?, // tungstenite already queued the pong
            Message::Pong(_) => (),
            Message::Close(_) => return Err("disconnect"),
            _ => return Err("protocol"),
        }
    }
    Err("protocol")
}

pub(crate) enum Control {
    Continue,
    Stop,
    Cancel,
}
fn run_socket<F, G>(
    socket: TcpStream,
    conf: &Config,
    deadline: Instant,
    mut show: impl FnMut(&str, &str),
    mut packet: F,
    mut control: G,
) -> Res<()>
where
    F: FnMut(usize) -> Option<Vec<u8>>,
    G: FnMut(usize) -> Control,
{
    let url = format!("ws://127.0.0.1:{}/lab/v1/stream", conf.port);
    let mut request = url.into_client_request().map_err(ws_class)?;
    if let Some(value) = conf.auth {
        request
            .headers_mut()
            .insert("authorization", HeaderValue::from_static(value));
    }
    let limits = WebSocketConfig::default()
        .max_message_size(Some(LIMIT))
        .max_frame_size(Some(LIMIT));
    let (mut ws, _) =
        client_with_config(request, socket, Some(limits)).map_err(|err| match err {
            HandshakeError::Failure(e) => ws_class(e),
            HandshakeError::Interrupted(_) => "timeout",
        })?;
    // One gate per socket: this fixture never multiplexes or reuses a connection.
    // event() verifies the wire session before anything reaches the product gate.
    let run = NonZeroU64::MIN;
    let mut gate = Gate::start(run, "und").ok_or("protocol")?;
    event(&mut ws, "ready")?;
    if !matches!(
        gate.event(run, Event::Ready).map(|n| n.output),
        Some(Output::Ready)
    ) {
        return Err("protocol");
    }
    show("READY", "");
    let mut index = 0usize;
    let cancel = loop {
        match control(index) {
            Control::Cancel => break true,
            Control::Stop => break index == 0,
            _ => (),
        }
        let Some(bytes) = packet(index) else {
            break conf.cancel;
        };
        let pcm = Pcm16Le::new(&bytes).ok_or("protocol")?;
        gate.push_audio(run, pcm).ok_or("protocol")?;
        ws.send(Message::binary(bytes)).map_err(ws_class)?;
        if let Some((kind, label)) = [("interim", "INTERIM"), ("segment", "SEGMENT")].get(index) {
            let response = event(&mut ws, kind)?;
            let value = text(&response)?;
            if *kind == "interim" {
                let Some(Output::Interim(preview)) = gate
                    .event(run, Event::Interim(value.into()))
                    .map(|n| n.output)
                else {
                    return Err("protocol");
                };
                show(label, &preview);
            } else {
                // The lab v1 segment has no product sequence number. It is display-only.
                show(label, value);
            }
        }
        index += 1;
        if Instant::now() >= deadline {
            return Err("timeout");
        }
    };
    let control = if cancel {
        if !gate.cancel(run) {
            return Err("protocol");
        }
        "cancel"
    } else {
        if gate.finish(run) != Some(Finish::Drain) {
            return Err("protocol");
        }
        "stop"
    };
    ws.send(Message::text(json!({"type":control}).to_string()))
        .map_err(ws_class)?;
    if cancel {
        event(&mut ws, "cancelled")?;
        if Instant::now() >= deadline {
            return Err("timeout");
        }
        show("CANCELLED", "");
    } else {
        let final_event = event(&mut ws, "final")?;
        let final_text = safe_text(&final_event)?;
        if !matches!(
            gate.event(run, Event::Final(final_text.into()))
                .map(|n| n.output),
            Some(Output::Final)
        ) {
            return Err("protocol");
        }
        event(&mut ws, "completed")?;
        // A terminal frame may already be buffered when the watchdog shuts down.
        if Instant::now() >= deadline {
            return Err("timeout");
        }
        match gate.event(run, Event::Completed).map(|n| n.output) {
            Some(Output::Completed(Some(value))) => show("DELIVER", &value),
            Some(Output::Completed(None)) => show("NO_TEXT", ""),
            _ => return Err("protocol"),
        }
    }
    // After a terminal event the turn is complete. Closing is best-effort, never retry delivery.
    let _ = ws.close(None);
    Ok(())
}

pub(crate) fn run_embedded(
    socket: TcpStream,
    port: u16,
    frame: impl FnMut(usize) -> Option<Vec<u8>>,
    poll: impl FnMut(usize) -> Control,
    show: impl FnMut(&str, &str),
) -> Res<()> {
    let idle = Duration::from_secs(3);
    socket.set_read_timeout(Some(idle)).map_err(|_| "socket")?;
    socket.set_write_timeout(Some(idle)).map_err(|_| "socket")?;
    socket.set_nodelay(true).map_err(|_| "socket")?;
    run_socket(
        socket,
        &Config {
            port,
            auth: Some("Bearer lab-allow"),
            cancel: false,
            idle,
        },
        Instant::now() + Duration::from_secs(130),
        show,
        frame,
        poll,
    )
}

fn run(conf: &Config) -> Res<()> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, conf.port));
    let socket = TcpStream::connect_timeout(&addr, conf.idle).map_err(|e| io_class(e.kind()))?;
    socket
        .set_read_timeout(Some(conf.idle))
        .map_err(|e| io_class(e.kind()))?;
    socket
        .set_write_timeout(Some(conf.idle))
        .map_err(|e| io_class(e.kind()))?;
    socket.set_nodelay(true).map_err(|e| io_class(e.kind()))?;
    // Per-syscall timeouts alone do not bound a trickling HTTP upgrade or fragmented WS frame.
    let stop = socket.try_clone().map_err(|e| io_class(e.kind()))?;
    let (done, end) = mpsc::channel::<()>();
    let budget = (conf.idle * 5).max(Duration::from_secs(5));
    let deadline = Instant::now() + budget;
    thread::scope(|scope| {
        let watchdog = scope.spawn(move || {
            if end
                .recv_timeout(budget)
                .is_err_and(|e| e == mpsc::RecvTimeoutError::Timeout)
            {
                let _ = stop.shutdown(Shutdown::Both);
            }
        });
        let result = run_socket(
            socket,
            conf,
            deadline,
            |kind, value| {
                if value.is_empty() {
                    println!("{kind}");
                } else {
                    println!("{kind} {value}");
                }
            },
            |i| (i < 2).then(|| pcm_frame(i).to_vec()),
            |_| Control::Continue,
        );
        let _ = done.send(());
        let _ = watchdog.join();
        if result.is_err() && Instant::now() >= deadline {
            Err("timeout")
        } else {
            result
        }
    })
}

pub fn cli() -> ExitCode {
    if env::args().skip(1).any(|s| s == "--help" || s == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match Config::parse(env::args().skip(1)).and_then(|conf| run(&conf)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(kind) => {
            eprintln!("ERROR {kind}");
            if kind == "usage" {
                eprintln!("{USAGE}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn events_must_be_in_the_right_turn_and_order() {
        assert_eq!(
            check_event(&json!({"type":"completed","session":"prior"}), "completed"),
            Err("protocol")
        );
        assert_eq!(
            check_event(&json!({"type":"final","session":SESSION}), "completed"),
            Err("protocol")
        );
        assert_eq!(
            check_event(&json!({"type":"error","session":SESSION}), "completed"),
            Err("service_error")
        );
    }
    #[test]
    fn fixed_pcm16_fixture_has_expected_size_endianness_and_phase() {
        let first = pcm_frame(0);
        let second = pcm_frame(1);
        assert_eq!(first.len(), 640);
        assert_eq!(first[..2], [0, 16]); // positive
        assert_eq!(first[50..52], [0, 240]); // negative
        assert_eq!(second[10..12], [0, 240]); // crosses the first 25-sample edge
        assert_ne!(first, second);
    }
    #[test]
    fn untrusted_transcript_cannot_emit_an_extra_terminal_line() {
        assert_eq!(
            text(&json!({"text":"a\nDELIVER counterfeit"})),
            Err("protocol")
        );
        assert_eq!(text(&json!({"text":"測試 B2 💊"})), Ok("測試 B2 💊"));
    }
    #[test]
    fn cli_does_not_accept_urls_or_arbitrary_secrets() {
        let parse = |s: &str| Config::parse(s.split_whitespace().map(str::to_string));
        assert!(parse("--port 65535 --cancel --auth missing").is_ok());
        for bad in [
            "--auth raw-secret --port 1",
            "--port 0",
            "--port 65536",
            "--url ws://localhost",
            "--port 4 --timeout-ms 0",
        ] {
            assert!(parse(bad).is_err());
        }
    }
}
