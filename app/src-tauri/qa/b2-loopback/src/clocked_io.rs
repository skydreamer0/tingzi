//! An operation's deadline covers *all* underlying TCP reads and writes (including HTTP upgrade).
use mio::{Events, Interest, Poll, Token, Waker};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct CancelHandle(Arc<Latch>);

#[derive(Default)]
struct Latch {
    claimed: OnceLock<()>,
    cancelled: AtomicBool,
    wake: Mutex<Option<Waker>>,
}

impl CancelHandle {
    /// Single-use: a delayed cancellation cannot touch another recording.
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(waker) = self
            .0
            .wake
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            let _ = waker.wake();
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }
    pub(crate) fn claim(&self) -> io::Result<()> {
        if self.is_cancelled() || self.0.claimed.set(()).is_err() {
            Err(io::ErrorKind::NotConnected.into())
        } else {
            Ok(())
        }
    }
}

// Tungstenite may read several frames at once but returns one assembled message per read.
// Limit *raw* reads to a single frame boundary so time spent waiting for the next text
// fragment can never be hidden behind the preceding completed message. Tungstenite owns
// RFC6455 header parsing, message validation, fragmentation and payload handling.
#[derive(Default)]
struct FrameReads {
    header: [u8; 14],
    used: usize,
    payload_left: u64,
}
impl FrameReads {
    fn limit(&self, available: usize) -> usize {
        if self.payload_left != 0 {
            available.min(self.payload_left.min(usize::MAX as u64) as usize)
        } else {
            // Standard prefix first; let the public parser decide if the extended header
            // needs another byte. There are at most 14 header bytes; payloads remain batched.
            available.min(if self.used < 2 { 2 - self.used } else { 1 })
        }
    }
    fn consumed(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.payload_left != 0 {
            self.payload_left -= bytes.len() as u64;
        } else if !bytes.is_empty() {
            let end = self.used + bytes.len();
            self.header
                .get_mut(self.used..end)
                .ok_or(io::ErrorKind::InvalidData)?
                .copy_from_slice(bytes);
            self.used = end;
            match tungstenite::protocol::frame::FrameHeader::parse(&mut io::Cursor::new(
                &self.header[..end],
            )) {
                Ok(Some((_, n))) => {
                    self.payload_left = n;
                    self.used = 0;
                }
                Ok(None) if end < self.header.len() => {}
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
        Ok(())
    }
}

pub(crate) struct ClockedIo {
    tcp: mio::net::TcpStream,
    poller: Poll,
    events: Events,
    pub(crate) abort: CancelHandle,
    pub(crate) deadline: Instant,
    pub(crate) bytes: u64,
    polling: bool,
    frames: Option<FrameReads>,
}

impl ClockedIo {
    pub(crate) fn new(tcp: TcpStream, abort: CancelHandle, deadline: Instant) -> io::Result<Self> {
        tcp.set_nonblocking(true)?;
        let mut tcp = mio::net::TcpStream::from_std(tcp);
        let poller = Poll::new()?;
        poller.registry().register(
            &mut tcp,
            Token(0),
            Interest::READABLE.add(Interest::WRITABLE),
        )?;
        {
            let mut slot = abort.0.wake.lock().unwrap_or_else(|p| p.into_inner());
            if abort.is_cancelled() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            *slot = Some(Waker::new(poller.registry(), Token(1))?);
        }
        Ok(Self {
            tcp,
            poller,
            events: Events::with_capacity(8),
            abort,
            deadline,
            bytes: 0,
            polling: false,
            frames: None,
        })
    }
    pub(crate) fn upgrade_finished(&mut self) {
        self.frames = Some(FrameReads::default());
    }
    pub(crate) fn polling(&mut self, value: bool) {
        self.polling = value;
    }
    // One socket owner. Retry opportunistically before waiting so an event for the opposite
    // direction or a spurious wake cannot consume actual data or extend the phase deadline.
    fn io<T>(
        &mut self,
        mut try_io: impl FnMut(&mut mio::net::TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            self.remaining()?;
            match try_io(&mut self.tcp) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && !self.polling => {
                    self.wait()?;
                }
                other => return other,
            }
        }
    }
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        loop {
            let left = self.remaining()?;
            match self.poller.poll(&mut self.events, Some(left)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }
    pub(crate) fn remaining(&self) -> io::Result<Duration> {
        if self.abort.is_cancelled() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(left)
        }
    }
}
impl Drop for ClockedIo {
    fn drop(&mut self) {
        self.abort
            .0
            .wake
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }
}
impl Read for ClockedIo {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let limit = self
            .frames
            .as_ref()
            .map_or(bytes.len(), |f| f.limit(bytes.len()));
        let n = self.io(|tcp| tcp.read(&mut bytes[..limit]))?;
        if let Some(frame) = &mut self.frames {
            frame.consumed(&bytes[..n])?;
        }
        self.bytes = self.bytes.saturating_add(n as u64);
        Ok(n)
    }
}
impl Write for ClockedIo {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.io(|tcp| tcp.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        // Plain TcpStream has no user-space write buffer. A cancellation or timeout
        // here cannot revoke bytes already accepted by write(). Writes and waits stay
        // fenced, and the close reader still checks cancellation after the send.
        self.tcp.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    fn late_cancel_or_timeout_does_not_revoke_written_bytes_or_admit_more() {
        for cancelled in [true, false] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let abort = CancelHandle::new();
            let mut io =
                ClockedIo::new(tcp, abort.clone(), Instant::now() + Duration::from_secs(5))
                    .unwrap();
            io.write_all(b"accepted").unwrap();
            let mut wire = [0; 8];
            peer.read_exact(&mut wire).unwrap();
            assert_eq!(&wire, b"accepted");

            // Put the stop exactly between the accepted write and TcpStream::flush().
            // A peer receiving a complete Close can wake cancellation in this window.
            let expected = if cancelled {
                abort.cancel();
                io::ErrorKind::NotConnected
            } else {
                io.deadline = Instant::now();
                io::ErrorKind::TimedOut
            };
            io.flush()
                .expect("plain TCP flush must not revoke a completed write");
            assert_eq!(io.write_all(b"remaining").unwrap_err().kind(), expected);
            assert_eq!(io.wait().unwrap_err().kind(), expected);
            drop(io);
            assert_eq!(peer.read(&mut wire).unwrap(), 0); // no retransmit or partial remainder
        }
    }
}
