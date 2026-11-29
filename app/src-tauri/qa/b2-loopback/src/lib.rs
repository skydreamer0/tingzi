//! A local-only wire adapter for testing Tingzi's real recording gate.
//! One socket per round. The installed app neither builds this crate nor accepts its protocol.
mod clocked_io;
pub use clocked_io::CancelHandle;
use clocked_io::ClockedIo;
use std::task::Poll;
#[path = "../../../src/recognise/presentation.rs"]
pub mod presentation;
#[path = "../../../src/recognise/session.rs"]
mod session;
#[path = "../../../src/streaming_preview.rs"]
pub mod streaming_preview;
use session::{Event, Finish, Gate, Pcm16Le};
pub use session::{Failure, Notice, Output};

use serde::Deserialize;
use serde_json::json;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::num::NonZeroU64;
use std::time::{Duration, Instant};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig, Message, WebSocket};

const IO_WAIT: Duration = Duration::from_secs(2);
// JSON escaping can expand a 64 KiB string; independently cap wire input before allocation.
const MAX_WIRE: usize = 128 * 1024;
const MAX_RECORDING: Duration = Duration::from_secs(20 * 60);
const PING_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Ready { round: NonZeroU64 },
    Interim { round: NonZeroU64, text: String },
    Final { round: NonZeroU64, text: String },
    Completed { round: NonZeroU64 },
    Error { round: NonZeroU64 },
}

pub struct LoopbackRound {
    id: NonZeroU64,
    gate: Gate,
    socket: Option<WebSocket<ClockedIo>>,
    phase_end: Instant,
    fragment_end: Option<Instant>,
    unaccounted_bytes: u64,
    last_ping: Option<Instant>,
    pong_due: Option<Instant>,
    ping_sequence: u64,
    incoming_ping_window: Instant,
    incoming_pings: u8,
}

impl LoopbackRound {
    /// Only the port is configurable. No hostname, external address, proxy, credential or redirect.
    pub fn connect(port: u16, id: NonZeroU64, language: &str) -> Result<Self, Failure> {
        Self::connect_cancellable(port, id, language, CancelHandle::new())
    }

    /// Create the handle before dialing to allow cancellation during the upgrade or a blocked read.
    pub fn connect_cancellable(
        port: u16,
        id: NonZeroU64,
        language: &str,
        abort: CancelHandle,
    ) -> Result<Self, Failure> {
        let gate = Gate::start(id, language).ok_or(Failure::Protocol)?;
        abort.claim().map_err(|_| Failure::Transport)?;
        let phase_end = Instant::now() + IO_WAIT;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&addr, IO_WAIT).map_err(|_| Failure::Transport)?;
        stream.set_nodelay(true).map_err(|_| Failure::Transport)?;
        let stream = ClockedIo::new(stream, abort, phase_end).map_err(|_| Failure::Transport)?;
        let config = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(0)
            .max_write_buffer_size(MAX_WIRE + 1024)
            .max_frame_size(Some(MAX_WIRE))
            .max_message_size(Some(MAX_WIRE));
        let (mut socket, _) =
            client_with_config(format!("ws://{addr}/round"), stream, Some(config))
                .map_err(|_| Failure::Transport)?;
        socket.get_mut().upgrade_finished();
        let mut this = Self {
            id,
            gate,
            socket: Some(socket),
            phase_end,
            fragment_end: None,
            unaccounted_bytes: 0,
            last_ping: None,
            pong_due: None,
            ping_sequence: 0,
            incoming_ping_window: Instant::now(),
            incoming_pings: 0,
        };
        this.send(Message::text(
            json!({"kind":"open","round":id,"language":language}).to_string(),
        ))?;
        Ok(this)
    }

    fn fail(&mut self, why: Failure) -> Failure {
        self.gate.cancel(self.id);
        self.socket.take();
        why
    }

    fn phase_deadline(&self) -> Instant {
        [self.fragment_end, self.pong_due]
            .into_iter()
            .flatten()
            .fold(self.phase_end, Instant::min)
    }

    fn arm(&mut self) -> Result<(), Failure> {
        let deadline = self.phase_deadline().min(Instant::now() + IO_WAIT);
        let io = self.socket.as_mut().ok_or(Failure::Transport)?.get_mut();
        io.deadline = deadline;
        if io.remaining().is_err() {
            return Err(self.fail(Failure::Transport));
        }
        Ok(())
    }

    fn send(&mut self, msg: Message) -> Result<(), Failure> {
        self.arm()?;
        self.socket
            .as_mut()
            .unwrap()
            .send(msg)
            .map_err(|_| self.fail(Failure::Transport))
    }

    /// At most one outstanding ping per socket, at most once per second. Repeated requests
    /// never renew an unanswered heartbeat's deadline. The owning worker drives this while idle.
    pub fn heartbeat(&mut self) -> Result<bool, Failure> {
        self.arm()?;
        let now = Instant::now();
        if self.pong_due.is_some()
            || self
                .last_ping
                .is_some_and(|at| now.duration_since(at) < PING_INTERVAL)
        {
            return Ok(false);
        }
        self.ping_sequence += 1;
        self.send(Message::Ping(
            self.ping_sequence.to_be_bytes().to_vec().into(),
        ))?;
        self.last_ping = Some(now);
        self.pong_due = Some(now + IO_WAIT);
        Ok(true)
    }

    /// Canonical 16 kHz mono PCM16LE. An overfull pre-roll fails closed, never discards the onset.
    pub fn audio(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.arm()?;
        let pcm = Pcm16Le::new(bytes).ok_or_else(|| self.fail(Failure::Protocol))?;
        match self.gate.buffer_connecting(self.id, &pcm) {
            Ok(true) => return Ok(()),
            Err(why) => return Err(self.fail(why)),
            Ok(false) => {}
        }
        let accepted = self
            .gate
            .push_audio(self.id, pcm)
            .ok_or_else(|| self.fail(Failure::Protocol))?;
        self.send(Message::Binary(accepted.to_vec().into()))
    }

    /// Stop only after the caller has sent the final capture chunk. Stopping before Ready aborts locally.
    pub fn stop(&mut self) -> Result<(), Failure> {
        match self.gate.finish(self.id) {
            Some(Finish::Drain) => {
                self.phase_end = self.phase_end.min(Instant::now() + IO_WAIT);
                self.send(Message::text(
                    json!({"kind":"stop","round":self.id}).to_string(),
                ))
            }
            Some(Finish::Abort) => {
                self.socket.take();
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// The socket is exclusive to the round. Dropping it cancels without exchanging any final text.
    pub fn cancel(&mut self) {
        self.gate.cancel(self.id);
        self.socket.take();
    }

    /// The same preview object the app serializes, without touching a desktop or clipboard.
    pub fn receive_into(
        &mut self,
        view: &mut streaming_preview::Preview,
    ) -> Result<(bool, Option<presentation::ConfirmedText>), Failure> {
        match self.receive() {
            Ok(Some(notice)) => Ok(presentation::project(view, notice)),
            Ok(None) => Ok((false, None)),
            Err(why) => {
                view.clear_recording(self.id.get());
                Err(why)
            }
        }
    }

    pub fn cancel_preview(&mut self, view: &mut streaming_preview::Preview) -> bool {
        self.cancel();
        view.clear_recording(self.id.get())
    }

    /// Read one frame. Control frames, other rounds and duplicates cannot deliver text.
    /// EOF/timeout is an error even after a Final; only a matching explicit Completed can release it.
    pub fn receive(&mut self) -> Result<Option<Notice>, Failure> {
        // Silence while Recording is not a failed I/O operation. Poll any buffered frame
        // first, then sleep on the same OS waker until new data, cancellation or a real
        // Ready/fragment/heartbeat/finalization deadline. No polling timer or extra thread.
        loop {
            if let Poll::Ready(value) = self.poll()? {
                return Ok(value);
            }
            let deadline = self.phase_deadline();
            let io = self.socket.as_mut().ok_or(Failure::Transport)?.get_mut();
            io.deadline = deadline;
            if io.wait().is_err() {
                return Err(self.fail(Failure::Transport));
            }
        }
    }

    /// Nonblocking when there are no frames; one owner may interleave audio, polling and stop.
    /// Pending is not an error and never discards a partially received message.
    pub fn poll(&mut self) -> Result<Poll<Option<Notice>>, Failure> {
        self.read_one()
    }

    // Server control frames are unmasked and never fragmented (2-byte RFC6455 header + payload).
    // A TCP-split ping by itself is not a stalled data message. Interleaved pings do not renew
    // the oldest unresolved read when additional bytes were consumed.
    fn account_control(&mut self, payload_len: usize, start: Instant) {
        self.unaccounted_bytes = self
            .unaccounted_bytes
            .saturating_sub(2 + payload_len as u64);
        if self.unaccounted_bytes == 0 {
            self.fragment_end = None;
        } else {
            self.fragment_end.get_or_insert(start + IO_WAIT);
        }
    }

    fn read_one(&mut self) -> Result<Poll<Option<Notice>>, Failure> {
        self.arm()?;
        let socket = self.socket.as_mut().unwrap();
        let before = socket.get_ref().bytes;
        let start = Instant::now();
        socket.get_mut().polling(true);
        let result = socket.read();
        let received_bytes = socket.get_ref().bytes - before;
        self.unaccounted_bytes = self.unaccounted_bytes.saturating_add(received_bytes);
        socket.get_mut().polling(false);
        if socket.get_ref().remaining().is_err() {
            return Err(self.fail(Failure::Transport));
        }
        let msg = match result {
            Err(tungstenite::Error::Io(ref err))
                if err.kind() == std::io::ErrorKind::WouldBlock =>
            {
                if received_bytes > 0 {
                    self.fragment_end.get_or_insert(start + IO_WAIT);
                }
                return Ok(Poll::Pending);
            }
            Ok(msg) => msg,
            Err(_) => return Err(self.fail(Failure::Transport)),
        };
        let reply = match msg {
            Message::Text(s) => {
                serde_json::from_str::<Reply>(&s).map_err(|_| self.fail(Failure::Protocol))?
            }
            Message::Ping(payload) => {
                self.account_control(payload.len(), start);
                if self.incoming_ping_window.elapsed() >= PING_INTERVAL {
                    self.incoming_ping_window = Instant::now();
                    self.incoming_pings = 0;
                }
                self.incoming_pings += 1;
                if self.incoming_pings > 16 {
                    return Err(self.fail(Failure::Protocol));
                }
                self.socket
                    .as_mut()
                    .unwrap()
                    .flush()
                    .map_err(|_| self.fail(Failure::Transport))?;
                return Ok(Poll::Ready(None));
            }
            Message::Pong(bytes) => {
                self.account_control(bytes.len(), start);
                if self.pong_due.is_some() && bytes.as_ref() == self.ping_sequence.to_be_bytes() {
                    self.pong_due = None;
                }
                return Ok(Poll::Ready(None));
            }
            Message::Close(_) => return Err(self.fail(Failure::Transport)),
            _ => return Err(self.fail(Failure::Protocol)),
        };
        self.fragment_end = None;
        self.unaccounted_bytes = 0;
        let (round, event) = match reply {
            Reply::Ready { round } => (round, Event::Ready),
            Reply::Interim { round, text } => (round, Event::Interim(text)),
            Reply::Final { round, text } => (round, Event::Final(text)),
            Reply::Completed { round } => (round, Event::Completed),
            Reply::Error { round } => (round, Event::Error(Failure::Transport)),
        };
        let notice = self.gate.event(round, event);
        match notice.as_ref().map(|n| &n.output) {
            Some(Output::Ready) => {
                self.phase_end = Instant::now() + MAX_RECORDING;
                if let Some(bytes) = self.gate.take_preroll(round) {
                    self.send(Message::Binary(bytes.into()))?;
                }
            }
            Some(Output::Error(why)) => return Err(self.fail(*why)),
            Some(Output::Completed(_)) => {
                self.socket.take();
            }
            _ => {}
        }
        Ok(Poll::Ready(notice))
    }
}
