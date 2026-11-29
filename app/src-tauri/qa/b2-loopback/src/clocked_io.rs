//! An operation's deadline covers *all* underlying TCP reads and writes (including HTTP upgrade).
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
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
    wake: Mutex<Option<TcpStream>>,
}

impl CancelHandle {
    /// Single-use: a delayed cancellation cannot touch another recording.
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(stream) = self
            .0
            .wake
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            let _ = stream.shutdown(Shutdown::Both);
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

pub(crate) struct ClockedIo {
    tcp: TcpStream,
    pub(crate) abort: CancelHandle,
    pub(crate) deadline: Instant,
    pub(crate) bytes: u64,
    polling: bool,
}

impl ClockedIo {
    pub(crate) fn new(tcp: TcpStream, abort: CancelHandle, deadline: Instant) -> io::Result<Self> {
        {
            let mut slot = abort.0.wake.lock().unwrap_or_else(|p| p.into_inner());
            if abort.is_cancelled() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            *slot = Some(tcp.try_clone()?);
        }
        Ok(Self {
            tcp,
            abort,
            deadline,
            bytes: 0,
            polling: false,
        })
    }
    pub(crate) fn polling(&mut self, value: bool) -> io::Result<()> {
        if self.polling != value {
            self.tcp.set_nonblocking(value)?;
            self.polling = value;
        }
        Ok(())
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
        let left = self.remaining()?;
        if !self.polling {
            self.tcp.set_read_timeout(Some(left))?;
        }
        let n = self.tcp.read(bytes)?;
        self.bytes = self.bytes.saturating_add(n as u64);
        Ok(n)
    }
}
impl Write for ClockedIo {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self.remaining()?;
        if !self.polling {
            self.tcp.set_write_timeout(Some(left))?;
        }
        self.tcp.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.remaining()?;
        self.tcp.flush()
    }
}
