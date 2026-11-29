//! A local-only wire adapter for testing Tingzi's real recording gate.
//! One socket per round. The installed app neither builds this crate nor accepts its protocol.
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
    socket: Option<WebSocket<TcpStream>>,
    drain_deadline: Option<Instant>,
}

impl LoopbackRound {
    /// Only the port is configurable. No hostname, external address, proxy, credential or redirect.
    pub fn connect(port: u16, id: NonZeroU64, language: &str) -> Result<Self, Failure> {
        let gate = Gate::start(id, language).ok_or(Failure::Protocol)?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&addr, IO_WAIT).map_err(|_| Failure::Transport)?;
        stream
            .set_read_timeout(Some(IO_WAIT))
            .map_err(|_| Failure::Transport)?;
        stream
            .set_write_timeout(Some(IO_WAIT))
            .map_err(|_| Failure::Transport)?;
        let config = WebSocketConfig::default()
            .max_frame_size(Some(MAX_WIRE))
            .max_message_size(Some(MAX_WIRE));
        let (socket, _) = client_with_config(format!("ws://{addr}/round"), stream, Some(config))
            .map_err(|_| Failure::Transport)?;
        let mut this = Self {
            id,
            gate,
            socket: Some(socket),
            drain_deadline: None,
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

    fn send(&mut self, msg: Message) -> Result<(), Failure> {
        self.socket
            .as_mut()
            .ok_or(Failure::Transport)?
            .send(msg)
            .map_err(|_| self.fail(Failure::Transport))
    }

    /// Canonical 16 kHz mono PCM16LE. An overfull pre-roll fails closed, never discards the onset.
    pub fn audio(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        if self.socket.is_none() {
            return Err(Failure::Transport);
        }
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
                self.drain_deadline = Some(Instant::now() + IO_WAIT);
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
        if self.socket.is_none() {
            return Err(Failure::Transport);
        }
        if let Some(deadline) = self.drain_deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(self.fail(Failure::Transport));
            }
            if self
                .socket
                .as_ref()
                .unwrap()
                .get_ref()
                .set_read_timeout(Some(remaining))
                .is_err()
            {
                return Err(self.fail(Failure::Transport));
            }
        }
        let msg = self
            .socket
            .as_mut()
            .unwrap()
            .read()
            .map_err(|_| self.fail(Failure::Transport))?;
        if self.drain_deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(self.fail(Failure::Transport));
        }
        let reply = match msg {
            Message::Text(s) => {
                serde_json::from_str::<Reply>(&s).map_err(|_| self.fail(Failure::Protocol))?
            }
            Message::Ping(_) => {
                self.socket
                    .as_mut()
                    .unwrap()
                    .flush()
                    .map_err(|_| self.fail(Failure::Transport))?;
                return Ok(None);
            }
            Message::Pong(_) => return Ok(None),
            Message::Close(_) => return Err(self.fail(Failure::Transport)),
            _ => return Err(self.fail(Failure::Protocol)),
        };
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
        Ok(notice)
    }
}
