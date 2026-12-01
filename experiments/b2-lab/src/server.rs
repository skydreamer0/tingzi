//! Local scripted peer for the B2 Lab contract, not an ASR model or a Claude client.
use serde_json::{json, Value};
use std::{
    env,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::ExitCode,
    time::{Duration, Instant},
};
use tungstenite::{
    accept_hdr_with_config,
    handshake::server::{ErrorResponse, Request, Response},
    http::{header, HeaderValue, StatusCode},
    protocol::WebSocketConfig,
    Error as WsError, Message, WebSocket,
};

const ROUTE: &str = "/lab/v1/stream";
const SESSION: &str = "lab-session";
const FRAME_BYTES: usize = 640;
const MAX_PACKETS: usize = 6000; // 120 seconds of PCM at 20 ms per packet.
const MAX_MESSAGES: usize = MAX_PACKETS + 128; // includes ping/pong and controls
const MAX_WS_PAYLOAD: usize = 4096;
const IDLE: Duration = Duration::from_secs(5);
const LIFETIME: Duration = Duration::from_secs(135);
const FINAL: &str = "測試一二三，B2 Lab。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Normal,
    Timeout,
    Disconnect,
    Error,
}
struct Options {
    port: u16,
    scenario: Scenario,
    once: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, &'static str> {
    let mut args = args.into_iter();
    let mut opts = Options {
        port: 0,
        scenario: Scenario::Normal,
        once: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => opts.once = true,
            "--port" => {
                opts.port = args
                    .next()
                    .ok_or("missing port")?
                    .parse()
                    .map_err(|_| "invalid port")?
            }
            "--scenario" => {
                opts.scenario = match args.next().as_deref() {
                    Some("normal") => Scenario::Normal,
                    Some("timeout") => Scenario::Timeout,
                    Some("disconnect") => Scenario::Disconnect,
                    Some("error") => Scenario::Error,
                    _ => return Err("invalid scenario"),
                }
            }
            _ => return Err("unknown option"),
        }
    }
    Ok(opts)
}

// A per-call timeout alone does not bound a trickling handshake or a fragmented frame.
struct LocalIo {
    sock: TcpStream,
    deadline: Instant,
}
impl LocalIo {
    fn budget(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.min(IDLE))
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "session deadline"))
    }
}
impl Read for LocalIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.sock.set_read_timeout(Some(self.budget()?))?;
        self.sock.read(buf)
    }
}
impl Write for LocalIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sock.set_write_timeout(Some(self.budget()?))?;
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.set_write_timeout(Some(self.budget()?))?;
        self.sock.flush()
    }
}

fn reject(status: StatusCode, message: &'static str) -> ErrorResponse {
    let mut r = ErrorResponse::new(Some(message.to_owned()));
    *r.status_mut() = status;
    if status == StatusCode::UNAUTHORIZED {
        r.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"b2-local-lab\""),
        );
    }
    r
}

fn check(req: &Request) -> Result<(), StatusCode> {
    if req.uri().path_and_query().map(|p| p.as_str()) != Some(ROUTE) {
        return Err(StatusCode::NOT_FOUND);
    }
    // CLI lab only. A local webpage is not an authorized client; reject Origin.
    if req.headers().contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut values = req.headers().get_all(header::AUTHORIZATION).iter();
    let value = values.next().and_then(|h| h.to_str().ok());
    if values.next().is_some() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let value = value
        .and_then(|v| v.split_once(' '))
        .filter(|(s, _)| s.eq_ignore_ascii_case("Bearer"));
    match value.map(|(_, t)| t) {
        Some("lab-allow") => Ok(()),
        Some("lab-deny") => Err(StatusCode::FORBIDDEN),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

fn upgrade(req: &Request, ok: Response) -> Result<Response, ErrorResponse> {
    check(req).map(|_| ok).map_err(|s| {
        reject(
            s,
            match s {
                StatusCode::UNAUTHORIZED => "lab token absent or invalid",
                StatusCode::FORBIDDEN => "lab access denied",
                _ => "unknown lab route",
            },
        )
    })
}

type Socket = WebSocket<LocalIo>;
fn event(
    ws: &mut Socket,
    kind: &str,
    text: Option<&str>,
    code: Option<&str>,
) -> Result<(), WsError> {
    let mut v = json!({"type":kind,"session":SESSION});
    if let Some(t) = text {
        v["text"] = json!(t);
    }
    if let Some(c) = code {
        v["code"] = json!(c);
    }
    ws.send(Message::Text(v.to_string().into()))
}

fn fail(ws: &mut Socket, code: &str) -> Result<(), WsError> {
    event(ws, "error", None, Some(code))?;
    ws.close(None)
}

fn run_session(ws: &mut Socket, scenario: Scenario) -> Result<(), WsError> {
    event(ws, "ready", None, None)?;
    let mut packets = 0;
    for _ in 0..MAX_MESSAGES {
        match ws.read()? {
            Message::Binary(buf) => {
                if buf.len() != FRAME_BYTES {
                    return fail(ws, "bad_pcm_size");
                }
                packets += 1;
                if packets > MAX_PACKETS {
                    return fail(ws, "audio_limit");
                }
                // Deliberately never retain, inspect, transcribe, or log sample values.
                match scenario {
                    Scenario::Disconnect => return Ok(()), // acoustic session never completed
                    Scenario::Error => return fail(ws, "lab_fault"),
                    Scenario::Timeout => (),
                    Scenario::Normal => match packets {
                        1 => event(ws, "interim", Some("測試一"), None)?,
                        2 => event(ws, "segment", Some("測試一二三"), None)?,
                        _ => (),
                    },
                }
            }
            Message::Text(msg) => {
                let parsed: Option<Value> = serde_json::from_str(msg.as_str()).ok();
                match parsed
                    .as_ref()
                    .and_then(|v| v.get("type"))
                    .and_then(Value::as_str)
                {
                    Some("cancel") => {
                        event(ws, "cancelled", None, None)?;
                        return ws.close(None);
                    }
                    Some("stop") if scenario == Scenario::Timeout => continue,
                    Some("stop") if packets == 0 => return fail(ws, "no_audio"),
                    Some("stop") => {
                        event(ws, "final", Some(FINAL), None)?;
                        event(ws, "completed", None, None)?;
                        return ws.close(None);
                    }
                    _ => return fail(ws, "bad_control"),
                }
            }
            Message::Ping(_) | Message::Close(_) => {
                // tungstenite already queued the mandatory RFC 6455 response on read.
                ws.flush()?;
                if !ws.can_read() {
                    return Ok(());
                }
            }
            Message::Pong(_) => (),
            _ => return fail(ws, "unsupported_message"),
        }
    }
    fail(ws, "message_limit")
}

pub(crate) fn embedded(stream: TcpStream) -> io::Result<()> {
    single(stream, Scenario::Normal)
}

fn single(stream: TcpStream, scenario: Scenario) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let bounded = LocalIo {
        sock: stream,
        deadline: Instant::now() + LIFETIME,
    };
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_PAYLOAD))
        .max_frame_size(Some(MAX_WS_PAYLOAD));
    match accept_hdr_with_config(bounded, upgrade, Some(cfg)) {
        Ok(mut ws) => {
            if run_session(&mut ws, scenario).is_err() {
                // Includes peer EOF, timed-out or oversized frames. Never dump raw request/error data.
                eprintln!("SESSION_END incomplete_or_peer_closed");
            }
        }
        Err(_) => eprintln!("NO_UPGRADE rejected_or_incomplete"),
    }
    Ok(())
}
fn run(opts: Options) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, opts.port))?;
    println!("LISTEN {}", listener.local_addr()?.port());
    io::stdout().flush()?;
    for conn in listener.incoming() {
        let stream = match conn {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        single(stream, opts.scenario)?;
        if opts.once {
            break;
        }
    }
    Ok(())
}
pub fn cli() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg=="--help" || arg=="-h") {
        println!("server [--port 0..65535] [--scenario normal|timeout|disconnect|error] [--once]");
        return ExitCode::SUCCESS;
    }
    match parse(args) {
        Err(e) => {
            eprintln!("server: {e}; see --help");
            ExitCode::from(2)
        }
        Ok(opts) => match run(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("server: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(path: &str, auth: &[&str]) -> Request {
        let mut req = Request::builder().uri(path);
        for v in auth {
            req = req.header(header::AUTHORIZATION, *v);
        }
        req.body(()).unwrap()
    }
    #[test]
    fn test_auth_and_route() {
        assert_eq!(check(&request(ROUTE, &["bEaReR lab-allow"])), Ok(()));
        for vals in [
            vec![],
            vec!["Bearer wrong"],
            vec!["Bearer lab-allow", "Bearer lab-allow"],
        ] {
            assert_eq!(check(&request(ROUTE, &vals)), Err(StatusCode::UNAUTHORIZED));
        }
        assert_eq!(
            check(&request(ROUTE, &["Bearer lab-deny"])),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            check(&request("/lab/v1/stream?x=1", &["Bearer lab-allow"])),
            Err(StatusCode::NOT_FOUND)
        );
    }
    #[test]
    fn test_browser_origin_denied() {
        let mut req = request(ROUTE, &["Bearer lab-allow"]);
        req.headers_mut()
            .insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert_eq!(check(&req), Err(StatusCode::FORBIDDEN));
    }
}
