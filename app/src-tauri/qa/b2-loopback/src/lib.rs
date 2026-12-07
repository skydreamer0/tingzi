//! A local-only wire adapter for testing Tingzi's real recording gate.
//! One socket per round. The installed app neither builds this crate nor accepts its protocol.
mod clocked_io;
pub use clocked_io::CancelHandle;
use clocked_io::ClockedIo;
use std::task::Poll;
#[path = "../../../src/recognise/adapter.rs"]
mod adapter;
#[cfg(test)]
#[path = "../../../src/recognise/claude_wire.rs"]
mod claude_wire;
#[path = "../../../src/claudio_trigger.rs"]
pub mod claudio_trigger;
#[path = "../../../src/live_diff.rs"]
pub mod live_diff;
#[path = "../../../src/recognise/opening.rs"]
mod opening;
use opening::{OpenSlot, Opening};
#[path = "../../../src/recognise/presentation.rs"]
pub mod presentation;
#[path = "../../../src/recognise/session.rs"]
mod session;
#[path = "../../../src/streaming_preview.rs"]
pub mod streaming_preview;
use adapter::{Adapter, Transport};
use session::Event;
pub use session::{Failure, Notice, Output, RecoveredDraft, RecoveryReason};

use serde::Deserialize;
use serde_json::json;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use std::{num::NonZeroU64, sync::Arc};
use tungstenite::{
    client::client_with_config,
    error::ProtocolError,
    protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
    Error as WsError, Message, WebSocket,
};

const IO_WAIT: Duration = Duration::from_secs(2);
const CLOSE_WAIT: Duration = Duration::from_millis(450);
// JSON escaping can expand a 64 KiB string; independently cap wire input before allocation.
const MAX_WIRE: usize = 128 * 1024;
const MAX_RECORDING: Duration = Duration::from_secs(20 * 60);
const PING_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Ready {
        round: NonZeroU64,
    },
    Interim {
        round: NonZeroU64,
        text: String,
    },
    Segment {
        round: NonZeroU64,
        sequence: usize,
        text: String,
    },
    Final {
        round: NonZeroU64,
        text: String,
    },
    Completed {
        round: NonZeroU64,
    },
    Error {
        round: NonZeroU64,
    },
}

/// RFC 6455 wire evidence, not transcription success. No close reason or user text is recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CloseEvidence {
    /// The local Close was successfully flushed to the socket, not necessarily read by the peer.
    pub sent: bool,
    pub outcome: CloseOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseOutcome {
    /// A valid peer Close was read after application completion. An empty frame has no code.
    /// A non-1000 status is still real peer evidence, not an assertion of normal closure.
    Peer {
        code: Option<u16>,
    },
    /// The peer closed before application completion. Receipt never substitutes for Completed.
    PeerBeforeCompleted,
    TimedOut,
    Disconnected,
    Protocol,
    Cancelled,
    Transport,
}

pub struct LoopbackRound(Adapter<Opening<LoopbackTransport>>);

#[derive(Clone, Default)]
pub struct LocalOpenSlot(Arc<OpenSlot>);

struct PendingClose {
    socket: WebSocket<ClockedIo>,
    deadline: Instant,
}

struct LoopbackTransport {
    id: NonZeroU64,
    socket: Option<WebSocket<ClockedIo>>,
    closing: Option<PendingClose>,
    close_evidence: Option<CloseEvidence>,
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
        let mut adapter = Adapter::new(
            id,
            language,
            Opening::from_connected(LoopbackTransport::new(id)),
        )?;
        adapter.transport().connected().unwrap().connect(
            port,
            language,
            abort,
            Instant::now() + IO_WAIT,
        )?;
        Ok(Self(adapter))
    }

    /// Same loopback protocol; only the blocking upgrade runs off the capture owner.
    /// The release app does not link this crate or inherit its localhost URL.
    pub fn begin_connect(
        port: u16,
        id: NonZeroU64,
        language: &str,
        slot: LocalOpenSlot,
        deadline: Instant,
    ) -> Result<Self, Failure> {
        let requested = language.to_owned();
        let abort = CancelHandle::new();
        let wake = abort.clone();
        let opening = Opening::start(
            slot.0,
            deadline,
            move || wake.cancel(),
            move |signal| {
                if signal.cancelled() || Instant::now() >= signal.deadline() {
                    return Err(Failure::Transport);
                }
                let mut wire = LoopbackTransport::new(id);
                wire.connect(port, &requested, abort, signal.deadline())?;
                Ok(wire)
            },
        )?;
        Ok(Self(Adapter::new(id, language, opening)?))
    }

    fn active(&mut self) -> Result<&mut Adapter<Opening<LoopbackTransport>>, Failure> {
        if self
            .0
            .transport()
            .connected()
            .is_some_and(|wire| wire.closing.is_some())
        {
            // Legacy callers may probe after Completed; never abort the independent close path.
            return Err(Failure::Transport);
        }
        Ok(&mut self.0)
    }

    pub fn heartbeat(&mut self) -> Result<bool, Failure> {
        let Some(wire) = self.active()?.transport().connected() else {
            return Ok(false);
        };
        let result = wire.heartbeat();
        if result.is_err() {
            self.0.cancel();
        }
        result
    }

    pub fn audio(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.active()?.audio(bytes)
    }

    pub fn stop(&mut self) -> Result<(), Failure> {
        self.0.stop_after_tail()
    }

    pub fn cancel(&mut self) {
        if let Some(wire) = self.0.transport().connected() {
            wire.mark_cancelled();
        }
        self.0.cancel();
    }

    /// Drive the bounded closing handshake after emitting the application's Completed notice.
    /// Before completion this does not touch a live socket. If the owner abandons the round,
    /// dropping the round releases its socket without waiting.
    pub fn finish_close(&mut self) -> Option<CloseEvidence> {
        self.0.transport().connected()?.finish_close()
    }

    /// The cached result, including known aborts before completion. No I/O or wait.
    pub fn close_evidence(&mut self) -> Option<CloseEvidence> {
        self.0.transport().connected()?.close_evidence
    }

    pub fn receive(&mut self) -> Result<Option<Notice>, Failure> {
        self.active()?.receive()
    }

    pub fn poll(&mut self) -> Result<Poll<Option<Notice>>, Failure> {
        self.active()?.poll()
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
                view.clear_recording(self.0.id().get());
                Err(why)
            }
        }
    }

    pub fn cancel_preview(&mut self, view: &mut streaming_preview::Preview) -> bool {
        let id = self.0.id().get();
        self.cancel();
        view.clear_recording(id)
    }
}

impl LoopbackTransport {
    fn new(id: NonZeroU64) -> Self {
        Self {
            id,
            socket: None,
            closing: None,
            close_evidence: None,
            phase_end: Instant::now(),
            fragment_end: None,
            unaccounted_bytes: 0,
            last_ping: None,
            pong_due: None,
            ping_sequence: 0,
            incoming_ping_window: Instant::now(),
            incoming_pings: 0,
        }
    }

    fn connect(
        &mut self,
        port: u16,
        language: &str,
        abort: CancelHandle,
        phase_end: Instant,
    ) -> Result<(), Failure> {
        abort.claim().map_err(|_| Failure::Transport)?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let wait = phase_end.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            return Err(Failure::Transport);
        }
        let stream = TcpStream::connect_timeout(&addr, wait).map_err(|_| Failure::Transport)?;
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
        self.socket = Some(socket);
        self.phase_end = phase_end;
        self.send(Message::text(
            json!({"kind":"open","round":self.id,"language":language}).to_string(),
        ))
    }

    fn mark_cancelled(&mut self) {
        if self.socket.is_some() || self.closing.is_some() {
            self.close_evidence = Some(CloseEvidence {
                sent: false,
                outcome: CloseOutcome::Cancelled,
            });
        }
    }

    fn finish_close(&mut self) -> Option<CloseEvidence> {
        if let Some(PendingClose {
            mut socket,
            deadline,
        }) = self.closing.take()
        {
            socket.get_mut().deadline = deadline;
            let mut evidence = match socket.get_ref().remaining() {
                Err(err) => CloseEvidence {
                    sent: false,
                    outcome: close_error(socket.get_ref(), WsError::Io(err)),
                },
                Ok(_) => match socket.close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "".into(),
                })) {
                    Ok(()) => CloseEvidence {
                        sent: true,
                        outcome: wait_peer_close(&mut socket),
                    },
                    Err(err) => CloseEvidence {
                        sent: false,
                        outcome: close_error(socket.get_ref(), err),
                    },
                },
            };
            // Do not claim an on-time peer receipt that was only taken from a buffered read
            // after the absolute bound or after this round's cancellation.
            if matches!(evidence.outcome, CloseOutcome::Peer { .. }) {
                if let Err(err) = socket.get_ref().remaining() {
                    evidence.outcome = close_error(socket.get_ref(), WsError::Io(err));
                }
            }
            drop(socket);
            self.close_evidence = Some(evidence);
        }
        self.close_evidence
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
        if let Err(err) = io.remaining() {
            self.close_evidence = Some(CloseEvidence {
                sent: false,
                outcome: close_error(io, WsError::Io(err)),
            });
            return Err(Failure::Transport);
        }
        Ok(())
    }

    fn send(&mut self, msg: Message) -> Result<(), Failure> {
        self.arm()?;
        self.socket
            .as_mut()
            .unwrap()
            .send(msg)
            .map_err(|_| Failure::Transport)
    }

    /// At most one outstanding ping per socket, at most once per second. Repeated requests
    /// never renew an unanswered heartbeat's deadline. The owning worker drives this while idle.
    fn heartbeat(&mut self) -> Result<bool, Failure> {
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

    fn read_one(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure> {
        self.arm()?;
        let socket = self.socket.as_mut().unwrap();
        let before = socket.get_ref().bytes;
        let start = Instant::now();
        socket.get_mut().polling(true);
        let result = socket.read();
        let received_bytes = socket.get_ref().bytes - before;
        self.unaccounted_bytes = self.unaccounted_bytes.saturating_add(received_bytes);
        socket.get_mut().polling(false);
        if let Err(err) = socket.get_ref().remaining() {
            self.close_evidence = Some(CloseEvidence {
                sent: false,
                outcome: close_error(socket.get_ref(), WsError::Io(err)),
            });
            return Err(Failure::Transport);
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
            Err(err) => {
                self.close_evidence = Some(CloseEvidence {
                    sent: false,
                    outcome: close_error(socket.get_ref(), err),
                });
                return Err(Failure::Transport);
            }
        };
        let reply = match msg {
            Message::Text(s) => serde_json::from_str::<Reply>(&s).map_err(|_| Failure::Protocol)?,
            Message::Ping(payload) => {
                self.account_control(payload.len(), start);
                if self.incoming_ping_window.elapsed() >= PING_INTERVAL {
                    self.incoming_ping_window = Instant::now();
                    self.incoming_pings = 0;
                }
                self.incoming_pings += 1;
                if self.incoming_pings > 16 {
                    return Err(Failure::Protocol);
                }
                self.socket
                    .as_mut()
                    .unwrap()
                    .flush()
                    .map_err(|_| Failure::Transport)?;
                return Ok(Poll::Ready(None));
            }
            Message::Pong(bytes) => {
                self.account_control(bytes.len(), start);
                if self.pong_due.is_some() && bytes.as_ref() == self.ping_sequence.to_be_bytes() {
                    self.pong_due = None;
                }
                return Ok(Poll::Ready(None));
            }
            Message::Close(_) => {
                // Tungstenite queued the RFC 6455 reply. Echo it promptly, with an absolute
                // bound, then report a premature application disconnect regardless of code.
                socket.get_mut().deadline =
                    socket.get_ref().deadline.min(Instant::now() + CLOSE_WAIT);
                self.close_evidence = Some(CloseEvidence {
                    sent: socket.flush().is_ok(),
                    outcome: CloseOutcome::PeerBeforeCompleted,
                });
                return Err(Failure::Transport);
            }
            _ => return Err(Failure::Protocol),
        };
        self.fragment_end = None;
        self.unaccounted_bytes = 0;
        let (round, event) = match reply {
            Reply::Ready { round } => (round, Event::Ready),
            Reply::Interim { round, text } => (round, Event::Interim(text)),
            Reply::Segment {
                round,
                sequence,
                text,
            } => (round, Event::Segment { sequence, text }),
            Reply::Final { round, text } => (round, Event::Final(text)),
            Reply::Completed { round } => (round, Event::Completed),
            Reply::Error { round } => (round, Event::Error(Failure::Transport)),
        };
        Ok(Poll::Ready(Some((round, event))))
    }
}

impl Transport for LoopbackTransport {
    fn check(&mut self) -> Result<(), Failure> {
        self.arm()
    }

    fn poll(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure> {
        self.read_one()
    }

    fn wait(&mut self) -> Result<(), Failure> {
        let deadline = self.phase_deadline();
        let io = self.socket.as_mut().ok_or(Failure::Transport)?.get_mut();
        io.deadline = deadline;
        io.wait().map_err(|err| {
            self.close_evidence = Some(CloseEvidence {
                sent: false,
                outcome: close_error(io, WsError::Io(err)),
            });
            Failure::Transport
        })
    }

    fn ready(&mut self) {
        self.phase_end = Instant::now() + MAX_RECORDING;
    }

    fn send_pcm(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.send(Message::Binary(bytes.to_vec().into()))
    }

    fn end_audio(&mut self) -> Result<(), Failure> {
        self.phase_end = self.phase_end.min(Instant::now() + IO_WAIT);
        self.send(Message::text(
            json!({"kind":"stop","round":self.id}).to_string(),
        ))
    }

    fn completed(&mut self) {
        self.closing = self.socket.take().map(|socket| PendingClose {
            socket,
            deadline: Instant::now() + CLOSE_WAIT,
        });
    }

    fn close(&mut self) {
        self.socket.take();
        self.closing.take();
    }
}

fn close_error(io: &ClockedIo, err: WsError) -> CloseOutcome {
    if io.abort.is_cancelled() {
        return CloseOutcome::Cancelled;
    }
    match err {
        WsError::ConnectionClosed
        | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
            CloseOutcome::Disconnected
        }
        WsError::Io(err) => match err.kind() {
            ErrorKind::TimedOut => CloseOutcome::TimedOut,
            ErrorKind::BrokenPipe
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::UnexpectedEof
            | ErrorKind::NotConnected => CloseOutcome::Disconnected,
            ErrorKind::InvalidData => CloseOutcome::Protocol,
            _ => CloseOutcome::Transport,
        },
        WsError::Protocol(_) | WsError::Utf8(_) | WsError::Capacity(_) => CloseOutcome::Protocol,
        _ => CloseOutcome::Transport,
    }
}

fn wait_peer_close(socket: &mut WebSocket<ClockedIo>) -> CloseOutcome {
    loop {
        if let Err(err) = socket.get_ref().remaining() {
            return close_error(socket.get_ref(), WsError::Io(err));
        }
        match socket.read() {
            Ok(Message::Close(frame)) => {
                return match frame {
                    Some(frame) if !frame.code.is_allowed() => CloseOutcome::Protocol,
                    Some(frame) => CloseOutcome::Peer {
                        code: Some(frame.code.into()),
                    },
                    None => CloseOutcome::Peer { code: None },
                };
            }
            // In-flight messages or control frames do not alter the absolute bound,
            // reenter the application parser, or become another output.
            Ok(_) => {}
            Err(err) => return close_error(socket.get_ref(), err),
        }
    }
}
