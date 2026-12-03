//! Rust port of the `voice_stream` connection. It began as Claudio's cloud helper
//! (`helper/claudio-voice.ts` at `e89fde0`) and its request now follows the same module inside
//! Claude Code 2.1.332, which is the client whose login this app is given.
//!
//! The original runs a Node child process: Swift writes framed PCM and control messages to its
//! stdin, the helper owns the `voice_stream` WebSocket and writes JSON events to stdout. Here the
//! opener thread performs the TLS WebSocket upgrade and a dedicated I/O thread takes the helper's
//! place; bounded channels replace stdin and stdout. Frame decoding, the heartbeat and the stop
//! timers are the existing [`claude_wire`](super::claude_wire) state machine, not a second copy.
//!
//! This module never reads a credential. The caller supplies the bearer for one connection.
//! No provider is registered with it; see `claude.rs`.
#![allow(
    dead_code,
    reason = "No authorized production service is registered for this transport yet."
)]

use super::{
    adapter::Transport,
    claude_wire::{
        CloudRound, Control, DecodeError, Frame, HistoricalStop, Message as Wire, StopReason,
    },
    session::{Event, Failure, RecoveredDraft, RecoveryReason, MAX_SEGMENTS, MAX_TEXT},
};
use std::{
    collections::VecDeque,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    num::NonZeroU64,
    sync::{
        atomic::{AtomicU8, Ordering::SeqCst},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError},
        Arc, Mutex,
    },
    task::Poll,
    time::{Duration, Instant},
};
use tungstenite::{
    client::IntoClientRequest,
    handshake::{client::Response, HandshakeError},
    http::{header, HeaderValue},
    protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
    Error as WsError, Message, WebSocket,
};

/// The endpoint Claude Code 2.1.332 dials: the path below `BASE_API_URL`. Not a documented or
/// supported public API. Claudio's helper used the same path on `claude.ai`, which is the host a
/// signed-in browser of claude.ai uses; the CLI login this app reads goes to this one.
pub(super) const VOICE_STREAM_URL: &str = "wss://api.anthropic.com/api/ws/speech_to_text/voice_stream";
/// `N = 1024` in Claude Code's voice module: the most the joined `x-config-keyterms` value holds.
const KEYTERMS_LIMIT: usize = 1024;
/// The service's own count of terms it will look at, which the original helper read from its
/// `GLOBAL_KEYTERMS.slice(0, 50)`. Tingzi has no built-in vocabulary, so all of it is the user's.
pub(super) const MAX_KEYTERMS: usize = 50;

// Bounds of this port, not of the original helper (Node's queue is unbounded).
// A segment can own one queued mutable preview plus its immutable event. Add
// Ready, a remaining interim and two reserved slots for Final+Completed or recovery/error.
// The same session budgets are enforced *before* any report enters this channel.
const DOWNLINK_REPORTS: usize = 2 * MAX_SEGMENTS + 4;
/// About five seconds of 20 ms packets. A stalled uplink fails instead of growing memory.
const UPLINK_PACKETS: usize = 256;
/// How often the I/O thread looks at the uplink, timers and cancellation while reading.
const TICK: Duration = Duration::from_millis(10);
const WRITE_LIMIT: Duration = Duration::from_secs(2);
/// After completion, how long to wait for the peer's Close before releasing the socket.
const CLOSE_WAIT: Duration = Duration::from_millis(450);

/// Query parameters of Claude Code's `Mpr()`, in the same order. An empty language is the
/// client's own default of `en`. Vocabulary does not belong here: it travels as a header.
pub(super) fn voice_stream_url(base: &str, language: &str) -> Option<String> {
    let mut url = url::Url::parse(base).ok()?;
    if !matches!(url.scheme(), "wss" | "ws") || url.host_str().is_none() {
        return None;
    }
    let mut query = url.query_pairs_mut();
    query
        .append_pair("encoding", "linear16")
        .append_pair("sample_rate", "16000")
        .append_pair("channels", "1")
        .append_pair("endpointing_ms", "300")
        .append_pair("utterance_end_ms", "1000")
        .append_pair(
            "language",
            if language.is_empty() { "en" } else { language },
        )
        .append_pair("use_conversation_engine", "true");
    drop(query);
    Some(url.into())
}

/// The `x-config-keyterms` value, cleaned the way Claude Code's `H()` cleans it: a comma becomes a
/// space, everything outside printable ASCII goes, runs of spaces collapse, the term is trimmed,
/// repeats are dropped, and a term that would push the joined list past 1024 bytes is not sent.
///
/// Terms written in Chinese lose every character to that filter and disappear, so a vocabulary of
/// only Chinese words sends no header at all. Whether the service would have used them is not
/// known; this is what Claude Code itself sends. `None` when nothing is left, and then no header.
pub(super) fn config_keyterms(terms: &[String]) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0;
    for term in terms {
        let cleaned: String = term
            .chars()
            .map(|ch| if ch == ',' { ' ' } else { ch })
            .filter(|ch| (' '..='~').contains(ch))
            .collect();
        let term = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if term.is_empty() || kept.contains(&term) {
            continue;
        }
        let joined = term.len() + usize::from(!kept.is_empty());
        if used + joined > KEYTERMS_LIMIT {
            break;
        }
        used += joined;
        kept.push(term);
    }
    (!kept.is_empty()).then(|| kept.join(","))
}

/// What one connection needs. The bearer is borrowed for the upgrade request only.
pub(super) struct Dial<'a> {
    pub url: &'a str,
    pub bearer: &'a str,
    pub user_agent: &'a str,
    pub keyterms: &'a [String],
}

/// Why the upgrade failed. The Gate only sees `Failure::Transport`; the provider maps a
/// rejected status to the authentication module's re-login prompt.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum DialError {
    Cancelled,
    Address,
    Network,
    Tls,
    /// The service answered the upgrade with this HTTP status instead of 101.
    Refused(u16),
    Protocol,
}

impl From<DialError> for Failure {
    fn from(_: DialError) -> Self {
        Failure::Transport
    }
}

/// Plain TCP for `ws://`, rustls with the Mozilla roots for `wss://`.
enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => &tls.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, DialError> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| DialError::Tls)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Arc::new(config))
}

fn timed_out(err: &io::Error) -> bool {
    matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn remaining(deadline: Instant) -> Result<Duration, DialError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(DialError::Network)
    } else {
        Ok(left)
    }
}

/// `new WebSocket(url, { headers })` followed by the `open` handler, on the opener thread.
/// Every blocking step is bounded by `deadline`; `cancelled` is checked between steps.
pub(super) fn dial(
    run: NonZeroU64,
    dial: &Dial<'_>,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<ClaudeStream, DialError> {
    let check = || {
        if cancelled() {
            Err(DialError::Cancelled)
        } else {
            remaining(deadline)
        }
    };
    let url = url::Url::parse(dial.url).map_err(|_| DialError::Address)?;
    let secure = match url.scheme() {
        "wss" => true,
        "ws" => false,
        _ => return Err(DialError::Address),
    };
    let host = url.host_str().ok_or(DialError::Address)?.to_owned();
    let port = url.port_or_known_default().ok_or(DialError::Address)?;
    let mut request = dial
        .url
        .into_client_request()
        .map_err(|_| DialError::Address)?;
    let headers = request.headers_mut();
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", dial.bearer))
        .map_err(|_| DialError::Protocol)?;
    bearer.set_sensitive(true);
    headers.insert(header::AUTHORIZATION, bearer);
    headers.insert("x-app", HeaderValue::from_static("cli"));
    // Claude Code picks this from CLAUDE_CODE_ENTRYPOINT and answers claude_code_cli for the
    // command line it was launched from, which is the client whose login the bearer comes from.
    headers.insert(
        "anthropic-client-platform",
        HeaderValue::from_static("claude_code_cli"),
    );
    if let Some(terms) = config_keyterms(dial.keyterms) {
        let mut value = HeaderValue::from_str(&terms).map_err(|_| DialError::Protocol)?;
        // The user's own vocabulary; it stays out of anything the app writes down.
        value.set_sensitive(true);
        headers.insert("x-config-keyterms", value);
    }
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_str(dial.user_agent).map_err(|_| DialError::Protocol)?,
    );

    check()?;
    let addrs: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|_| DialError::Network)?
        .collect();
    let mut tcp = None;
    for addr in addrs {
        let wait = check()?;
        if let Ok(stream) = TcpStream::connect_timeout(&addr, wait) {
            tcp = Some(stream);
            break;
        }
    }
    let tcp = tcp.ok_or(DialError::Network)?;
    tcp.set_nodelay(true).map_err(|_| DialError::Network)?;
    let wait = check()?;
    // The answer to the upgrade arrives a round trip after the request, which over a real network
    // is far longer than one streaming tick, so the handshake waits for the rest of the dial budget
    // instead of timing out on its own read. The short tick goes back below for the stream loop.
    tcp.set_read_timeout(Some(wait))
        .and_then(|()| tcp.set_write_timeout(Some(wait.min(WRITE_LIMIT))))
        .map_err(|_| DialError::Network)?;
    let stream = if secure {
        let name = rustls::pki_types::ServerName::try_from(host).map_err(|_| DialError::Address)?;
        let conn =
            rustls::ClientConnection::new(tls_config()?, name).map_err(|_| DialError::Tls)?;
        let mut tls = rustls::StreamOwned::new(conn, tcp);
        while tls.conn.is_handshaking() {
            check()?;
            match tls.conn.complete_io(&mut tls.sock) {
                Ok(_) => {}
                Err(err) if timed_out(&err) => {}
                Err(_) => return Err(DialError::Tls),
            }
        }
        Stream::Tls(Box::new(tls))
    } else {
        Stream::Plain(tcp)
    };

    let config = WebSocketConfig::default()
        .max_frame_size(Some(super::claude_wire::MAX_FRAME))
        .max_message_size(Some(super::claude_wire::MAX_FRAME));
    let mut attempt = tungstenite::client::client_with_config(request, stream, Some(config));
    let mut socket = loop {
        match attempt {
            Ok((socket, response)) => break upgraded(socket, &response)?,
            Err(HandshakeError::Interrupted(mid)) => {
                check()?;
                attempt = mid.handshake();
            }
            Err(HandshakeError::Failure(WsError::Http(response))) => {
                return Err(DialError::Refused(response.status().as_u16()))
            }
            Err(HandshakeError::Failure(WsError::Io(err))) if timed_out(&err) => {
                return Err(DialError::Network)
            }
            Err(HandshakeError::Failure(WsError::Io(_))) => return Err(DialError::Network),
            Err(HandshakeError::Failure(WsError::Tls(_))) => return Err(DialError::Tls),
            Err(HandshakeError::Failure(_)) => return Err(DialError::Protocol),
        }
    };
    if cancelled() {
        return Err(DialError::Cancelled);
    }
    // Streaming is different: the loop wakes often to look at timers, the uplink and cancellation,
    // so a read that finds nothing has to give up quickly.
    let _ = socket.get_mut().tcp().set_read_timeout(Some(TICK * 10));
    ClaudeStream::spawn(run, socket).map_err(|_| DialError::Network)
}

fn upgraded(
    socket: WebSocket<Stream>,
    response: &Response,
) -> Result<WebSocket<Stream>, DialError> {
    if response.status().as_u16() != 101 {
        return Err(DialError::Refused(response.status().as_u16()));
    }
    let tcp = socket.get_ref().tcp();
    tcp.set_read_timeout(Some(TICK))
        .and_then(|()| tcp.set_write_timeout(Some(WRITE_LIMIT)))
        .map_err(|_| DialError::Network)?;
    Ok(socket)
}

/// The helper's stdin. Audio and the stop request share one ordered queue, so every packet
/// accepted before `end_audio` is written before CloseStream (the original's `setImmediate`).
enum Uplink {
    Audio(Vec<u8>),
    EndAudio,
}

const LIVE: u8 = 0;
/// Business completion delivered: close normally and wait briefly for the peer's Close.
const CLOSING: u8 = 1;
/// Cancelled or abandoned: send Close without waiting and release the socket.
const ABORTED: u8 = 2;

/// Service-reported, non-fatal problems (`TranscriptError`, `error`). The original shows a
/// warning icon and keeps recording; the desktop can read the latest one for its status line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServiceNotice {
    pub code: Option<String>,
    pub description: Option<String>,
}

struct Shared {
    state: AtomicU8,
    notice: Mutex<Option<ServiceNotice>>,
}

/// The latest notice of any round, numbered, so the recording thread can show each one once
/// without reaching through the boxed transport. Keyed by the round it belongs to.
static LATEST: Mutex<Option<(NonZeroU64, u64, ServiceNotice)>> = Mutex::new(None);

/// The newest notice of `run` with its sequence number, if one arrived.
pub(crate) fn latest_notice(run: NonZeroU64) -> Option<(u64, ServiceNotice)> {
    let slot = LATEST.lock().ok()?;
    let (owner, seq, notice) = slot.as_ref()?;
    (*owner == run).then(|| (*seq, notice.clone()))
}

/// What the I/O thread reports. `PeerEnded` is the helper exiting while the user still
/// records: wait for capture to stop, then present a draft, never a confirmed final.
enum Out {
    /// Only this provisional tail is replaceable. A following segment/terminal
    /// detaches this slot, so a newer tail never jumps across that boundary.
    Interim(Arc<Mutex<Option<String>>>),
    Event(Event),
    PeerEnded(String),
}

/// Rounds whose service closed while recording, for the recording thread to stop capture
/// just as Claudio ends the round when its helper exits. Taken once.
static PEER_ENDED: Mutex<Option<NonZeroU64>> = Mutex::new(None);

pub(crate) fn take_peer_ended(run: NonZeroU64) -> bool {
    let Ok(mut slot) = PEER_ENDED.lock() else {
        return false;
    };
    if *slot == Some(run) {
        *slot = None;
        return true;
    }
    false
}

/// A handshake probe reports only what this round's I/O worker observed. It never
/// reads payloads into a report or touches the recording thread's peer-ended slot.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Observation {
    PeerEnded,
    WorkerFailed,
    NoTerminalObserved,
}

/// The owner side of one connection: what the Swift parent held of its helper process.
pub(super) struct ClaudeStream {
    run: NonZeroU64,
    uplink: SyncSender<Uplink>,
    events: Receiver<Out>,
    queue: VecDeque<Event>,
    /// Last available text on mid-recording EOF (not a service-confirmed final).
    peer_ended: Option<String>,
    shared: Arc<Shared>,
    ended: bool,
    finished: bool,
}

impl ClaudeStream {
    fn spawn(run: NonZeroU64, socket: WebSocket<Stream>) -> io::Result<Self> {
        let (uplink, audio) = mpsc::sync_channel(UPLINK_PACKETS);
        let (emit, events) = mpsc::sync_channel(DOWNLINK_REPORTS);
        let shared = Arc::new(Shared {
            state: AtomicU8::new(LIVE),
            notice: Mutex::new(None),
        });
        let worker = Helper {
            run,
            socket,
            audio,
            emit,
            shared: shared.clone(),
            round: CloudRound::default(),
            epoch: Instant::now(),
            committed: String::new(),
            pending_interim: None,
            end_sent: false,
        };
        std::thread::Builder::new()
            .name("tingzi-claude-voice".into())
            .spawn(move || worker.run())?;
        Ok(Self {
            run,
            uplink,
            events,
            queue: VecDeque::new(),
            peer_ended: None,
            shared,
            ended: false,
            finished: false,
        })
    }

    pub(super) fn observe_handshake(&mut self, window: Duration) -> Observation {
        let end = Instant::now() + window;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.events.recv_timeout(left) {
                Ok(Out::PeerEnded(_)) => return Observation::PeerEnded,
                Ok(Out::Event(Event::Error(_))) | Err(RecvTimeoutError::Disconnected) => {
                    return Observation::WorkerFailed;
                }
                Ok(Out::Event(_) | Out::Interim(_)) => {}
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        Observation::NoTerminalObserved
    }

    /// The most recent non-fatal service error of this round, if any.
    pub(crate) fn notice(&self) -> Option<ServiceNotice> {
        self.shared.notice.lock().ok()?.clone()
    }

    fn stopping(&self) -> bool {
        self.shared.state.load(SeqCst) != LIVE
    }

    fn accept(&mut self, out: Out) {
        match out {
            Out::Interim(slot) => {
                if let Some(text) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    self.queue.push_back(Event::Interim(text));
                }
            }
            Out::Event(event) => self.queue.push_back(event),
            Out::PeerEnded(text) if self.ended => self.queue_closed_draft(text),
            Out::PeerEnded(text) => {
                self.peer_ended = Some(text);
                // Only the owner that actually received this recovery asks capture to stop.
                if let Ok(mut slot) = PEER_ENDED.lock() {
                    *slot = Some(self.run);
                }
            }
        }
    }

    fn queue_closed_draft(&mut self, text: String) {
        self.queue.push_back(recovery_event(RecoveryReason::PeerClosed, text));
    }

    /// Move everything the I/O thread already reported into the local queue.
    fn drain(&mut self) {
        while let Ok(out) = self.events.try_recv() {
            self.accept(out);
        }
    }

    /// The I/O thread is gone. Only a finished round or a service close during recording
    /// (which still owes its whole-round result) is not a failure.
    fn gone_ok(&self) -> bool {
        self.finished || self.peer_ended.is_some()
    }
}

impl Transport for ClaudeStream {
    fn check(&mut self) -> Result<(), Failure> {
        if self.stopping() && !self.finished {
            return Err(Failure::Transport);
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                if matches!(event, Event::Completed | Event::Recovered(_)) {
                    self.finished = true;
                }
                return Ok(Poll::Ready(Some((self.run, event))));
            }
            match self.events.try_recv() {
                Ok(out) => self.accept(out),
                Err(TryRecvError::Empty) => return Ok(Poll::Pending),
                Err(TryRecvError::Disconnected) if self.finished => return Ok(Poll::Ready(None)),
                Err(TryRecvError::Disconnected) if self.gone_ok() => return Ok(Poll::Pending),
                Err(TryRecvError::Disconnected) => return Err(Failure::Transport),
            }
        }
    }

    fn wait(&mut self) -> Result<(), Failure> {
        if !self.queue.is_empty() {
            return Ok(());
        }
        match self.events.recv_timeout(TICK * 5) {
            Ok(out) => {
                self.accept(out);
                Ok(())
            }
            Err(RecvTimeoutError::Timeout) => Ok(()),
            Err(RecvTimeoutError::Disconnected) if self.gone_ok() => {
                std::thread::sleep(TICK);
                Ok(())
            }
            Err(RecvTimeoutError::Disconnected) => Err(Failure::Transport),
        }
    }

    fn ready(&mut self) {}

    fn send_pcm(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        if self.peer_ended.is_some() {
            // Like audio written to an exited helper: the round is ending, nothing to send.
            return Ok(());
        }
        if self.ended || self.stopping() {
            return Err(Failure::Transport);
        }
        match self.uplink.try_send(Uplink::Audio(bytes.to_vec())) {
            Ok(()) => Ok(()),
            Err(TrySendError::Disconnected(_)) => {
                self.drain();
                self.peer_ended
                    .as_ref()
                    .map(|_| ())
                    .ok_or(Failure::Transport)
            }
            Err(TrySendError::Full(_)) => Err(Failure::Transport),
        }
    }

    fn end_audio(&mut self) -> Result<(), Failure> {
        if self.ended {
            return Ok(());
        }
        if self.peer_ended.is_none() {
            // Blocking is bounded: the I/O thread drains at least one packet per tick or exits.
            if self.uplink.send(Uplink::EndAudio).is_ok() {
                self.ended = true;
                return Ok(());
            }
            self.drain();
        }
        // The socket may close between the user's Stop and the helper receiving EndAudio.
        // Either way, EOF preserves the text without granting a confirmed result.
        let text = self.peer_ended.take().ok_or(Failure::Transport)?;
        self.ended = true;
        self.queue_closed_draft(text);
        Ok(())
    }

    fn completed(&mut self) {
        self.finished = true;
        let _ = self
            .shared
            .state
            .compare_exchange(LIVE, CLOSING, SeqCst, SeqCst);
    }

    fn close(&mut self) {
        if self.finished {
            // Completion already armed a normal close; leave its bounded handshake running.
            return;
        }
        // The I/O thread sees this within one read tick, sends Close without waiting for the
        // peer and releases the socket. Nothing here touches the network or blocks.
        self.shared.state.store(ABORTED, SeqCst);
    }
}

impl Drop for ClaudeStream {
    fn drop(&mut self) {
        Transport::close(self);
    }
}

/// The helper process's body: one thread per connection.
struct Helper {
    run: NonZeroU64,
    socket: WebSocket<Stream>,
    audio: Receiver<Uplink>,
    emit: SyncSender<Out>,
    shared: Arc<Shared>,
    round: CloudRound,
    epoch: Instant,
    /// The original Swift `accumulatedFinal`, kept here so the whole-round text can be built.
    committed: String,
    pending_interim: Option<Arc<Mutex<Option<String>>>>,
    end_sent: bool,
}

enum Next {
    Continue,
    Exit,
}

impl Helper {
    fn out(&mut self, event: Event) -> Result<(), ()> {
        let out = if let Event::Interim(text) = event {
            if let Some(last) = &self.pending_interim {
                let mut pending = last.lock().unwrap_or_else(|e| e.into_inner());
                if pending.is_some() {
                    *pending = Some(text);
                    return Ok(());
                }
            }
            let slot = Arc::new(Mutex::new(Some(text)));
            self.pending_interim = Some(slot.clone());
            Out::Interim(slot)
        } else {
            self.pending_interim = None;
            Out::Event(event)
        };
        // Never wait for the UI on the socket owner. For a valid round (see
        // read's byte/count limits) even a completely paused consumer fits.
        self.emit.try_send(out).map_err(|_| ())
    }

    fn now(&self) -> Duration {
        self.epoch.elapsed()
    }

    fn send(&mut self, message: Message) -> Result<(), WsError> {
        self.socket.send(message)
    }

    fn control(&mut self, control: Control) -> Result<(), WsError> {
        self.send(Message::text(control.text()))
    }

    fn run(mut self) {
        // ws.on('open'): initial KeepAlive, then the 8 s interval, then {"type":"ready"}.
        let Some(first) = self.round.opened(self.now()) else {
            return;
        };
        if self.control(first).is_err() {
            let _ = self.out(Event::Error(Failure::Transport));
            return;
        }
        if self.out(Event::Ready).is_err() {
            return self.abort();
        }
        loop {
            match self.shared.state.load(SeqCst) {
                CLOSING => return self.close_normally(),
                ABORTED => return self.abort(),
                _ => {}
            }
            if let Next::Exit = self.tick() {
                return;
            }
        }
    }

    fn tick(&mut self) -> Next {
        if let Err(err) = self.drain_uplink() {
            return self.wire_error(err);
        }
        let now = self.now();
        if let Some(keep_alive) = self.round.keep_alive(now) {
            if let Err(err) = self.control(keep_alive) {
                return self.wire_error(err);
            }
        }
        if let Some(stop) = self.round.deadline(now) {
            return self.stopped(stop);
        }
        self.read()
    }

    /// stdin `0x01` audio frames and the `finalize` control, in arrival order.
    fn drain_uplink(&mut self) -> Result<(), WsError> {
        loop {
            match self.audio.try_recv() {
                Ok(Uplink::Audio(pcm)) => {
                    // `ws.readyState === OPEN && !finalized`; the round also checks PCM shape.
                    if let Some(bytes) = self.round.audio(&pcm) {
                        let message = Message::binary(bytes.to_vec());
                        self.send(message)?;
                    }
                }
                Ok(Uplink::EndAudio) => {
                    if let Some(end) = self.round.end_after_flush(self.now()) {
                        self.control(end)?;
                        self.end_sent = true;
                    }
                }
                Err(TryRecvError::Empty) => return Ok(()),
                // The owner dropped without close(); behave like stdin 'end'.
                Err(TryRecvError::Disconnected) => {
                    self.shared.state.store(ABORTED, SeqCst);
                    return Ok(());
                }
            }
        }
    }

    fn read(&mut self) -> Next {
        let message = match self.socket.read() {
            Ok(message) => message,
            Err(WsError::Io(err)) if timed_out(&err) => return Next::Continue,
            // ws.on('close') and ws.on('error') after open: the peer is gone.
            Err(err) => return self.wire_error(err),
        };
        let bytes = match message {
            Message::Text(text) => text.as_bytes().to_vec(),
            // The original stringifies any data frame before JSON.parse.
            Message::Binary(bytes) => bytes.to_vec(),
            Message::Close(_) => return self.peer_closed(),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                // Tungstenite queued the Pong; flush it with the next write or now.
                return match self.socket.flush() {
                    Ok(()) => Next::Continue,
                    Err(WsError::Io(err)) if timed_out(&err) => Next::Continue,
                    Err(err) => self.wire_error(err),
                };
            }
        };
        let frame = match Frame::decode(&bytes) {
            Ok(frame) => frame,
            // `try { JSON.parse } catch { return }`
            Err(DecodeError::InvalidJson) => return Next::Continue,
            Err(DecodeError::Oversized) => return self.fail_with(Failure::Protocol),
        };
        match frame.message() {
            Wire::TranscriptError { description, code } => {
                self.note(
                    code.map(|c| c.to_string().trim_matches('"').to_owned()),
                    description,
                );
            }
            Wire::Error(message) => self.note(None, message),
            _ => {}
        }
        let (preview, stop) = self.round.received(self.now(), &frame);
        if let Some(event) = preview {
            match &event {
                Event::Interim(text) if text.len() > MAX_TEXT - self.committed.len() => {
                    return self.fail_with(Failure::Protocol);
                }
                Event::Segment { sequence, text } => {
                    if *sequence > MAX_SEGMENTS || text.trim().is_empty()
                        || text.len() > MAX_TEXT - self.committed.len()
                    {
                        return self.fail_with(Failure::Protocol);
                    }
                    crate::live_diff::append_joined(&mut self.committed, text);
                    if self.committed.len() > MAX_TEXT {
                        return self.fail_with(Failure::Protocol);
                    }
                }
                _ => {}
            }
            if self.out(event).is_err() {
                self.abort();
                return Next::Exit;
            }
        }
        match stop {
            Some(stop) => self.stopped(stop),
            None => Next::Continue,
        }
    }

    fn note(&self, code: Option<String>, description: Option<&str>) {
        let notice = ServiceNotice {
            code,
            description: description.map(str::to_owned),
        };
        if let Ok(mut slot) = self.shared.notice.lock() {
            *slot = Some(notice.clone());
        }
        if let Ok(mut latest) = LATEST.lock() {
            let seq = latest.as_ref().map_or(0, |(_, seq, _)| *seq) + 1;
            *latest = Some((self.run, seq, notice));
        }
    }

    fn peer_closed(&mut self) -> Next {
        match self.round.peer_closed() {
            Some(stop) => self.stopped(stop),
            None => {
                if !self.end_sent {
                    let _ = self.out(Event::Error(Failure::Transport));
                }
                Next::Exit
            }
        }
    }
}

impl Drop for Helper {
    /// Like the helper process exiting: whatever path ends the thread ends the connection.
    fn drop(&mut self) {
        let _ = self.socket.get_ref().tcp().shutdown(Shutdown::Both);
    }
}

fn recovery_event(reason: RecoveryReason, text: String) -> Event {
    if text.trim().is_empty() {
        return Event::Error(Failure::MissingFinal);
    }
    Event::Recovered(RecoveredDraft { reason, text })
}

impl Helper {
    /// After CloseStream, only a service endpoint confirms this round. Claudio also
    /// preserves an unfinished tail on timeout/EOF: keep that text, not its authority.
    fn stopped(&mut self, stop: HistoricalStop) -> Next {
        let HistoricalStop { reason, unconfirmed_tail } = stop;
        let mut text = std::mem::take(&mut self.committed);
        if !unconfirmed_tail.trim().is_empty() {
            crate::live_diff::append_joined(&mut text, &unconfirmed_tail);
            if text.len() > MAX_TEXT {
                return self.fail_with(Failure::Protocol);
            }
        }
        if !self.end_sent {
            debug_assert_eq!(reason, StopReason::Recovery(RecoveryReason::PeerClosed));
            let _ = self.emit.try_send(Out::PeerEnded(text));
            return Next::Exit;
        }
        match reason {
            StopReason::Endpoint => {
                let _ = self.out(Event::Final(text));
                let _ = self.out(Event::Completed);
            }
            StopReason::Recovery(reason) => {
                let _ = self.out(recovery_event(reason, text));
                if reason == RecoveryReason::PeerClosed {
                    return Next::Exit;
                }
            }
        }
        // Wait for the owner's completion (normal close) or cancellation; keep answering pings.
        Next::Continue
    }

    /// A post-Ready socket loss means the same thing on read, audio write,
    /// CloseStream write or heartbeat. A malformed frame is not an ordinary EOF.
    fn wire_error(&mut self, error: WsError) -> Next {
        if self.shared.state.load(SeqCst) == ABORTED {
            self.abort();
            return Next::Exit;
        }
        match error {
            WsError::Io(_) | WsError::ConnectionClosed
            | WsError::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake) => {
                self.peer_closed()
            }
            _ => self.fail_with(Failure::Protocol),
        }
    }

    fn fail_with(&mut self, why: Failure) -> Next {
        let _ = self.out(Event::Error(why));
        self.abort();
        Next::Exit
    }

    fn abort(&mut self) {
        self.round.cancel();
        let tcp = self.socket.get_ref().tcp();
        let _ = tcp.set_write_timeout(Some(TICK * 5));
        let _ = self.socket.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        }));
        let _ = self.socket.flush();
        let _ = self.socket.get_ref().tcp().shutdown(Shutdown::Both);
    }

    fn close_normally(&mut self) {
        let deadline = Instant::now() + CLOSE_WAIT;
        if self
            .socket
            .close(Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "".into(),
            }))
            .is_ok()
        {
            while Instant::now() < deadline && self.shared.state.load(SeqCst) == CLOSING {
                match self.socket.read() {
                    Ok(_) => {}
                    Err(WsError::Io(err)) if timed_out(&err) => {}
                    Err(_) => break,
                }
            }
        }
        let _ = self.socket.get_ref().tcp().shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests;
