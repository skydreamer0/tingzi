//! Handshake ownership separate from raw audio capture. The existing Adapter holds canonical
//! pre-Ready PCM; this module never queues audio or manufactures a provider event.

use super::{
    adapter::Transport,
    session::{Event, Failure},
};
use std::{
    num::NonZeroU64,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    task::Poll,
    time::{Duration, Instant},
};

/// One blocking opener per release provider; a cancelled worker that hasn't exited cannot
/// accumulate on repeated presses. The dialer must honor this absolute deadline and cancellation.
#[derive(Default)]
pub(super) struct OpenSlot(AtomicBool);

impl OpenSlot {
    pub(super) fn available(&self) -> bool {
        !self.0.load(SeqCst)
    }
}

struct Lease(Arc<OpenSlot>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0 .0.store(false, SeqCst);
    }
}

#[derive(Clone)]
pub(super) struct OpenSignal {
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

impl OpenSignal {
    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(SeqCst)
    }
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }
    fn check(&self) -> Result<(), Failure> {
        if self.cancelled() || Instant::now() >= self.deadline {
            Err(Failure::Transport)
        } else {
            Ok(())
        }
    }
}

// A queued completion can be dropped without a receiver, e.g. Escape races the handshake.
struct Undelivered<T: Transport>(Option<T>);
impl<T: Transport> Drop for Undelivered<T> {
    fn drop(&mut self) {
        if let Some(wire) = &mut self.0 {
            wire.close();
        }
    }
}

struct Pending<T: Transport> {
    signal: OpenSignal,
    result: Receiver<Result<Undelivered<T>, Failure>>,
    wake_on_cancel: Box<dyn FnOnce()>,
}

pub(super) struct Opening<T: Transport> {
    pending: Option<Pending<T>>,
    wire: Option<T>,
    closed: bool,
}

impl<T: Transport> Opening<T> {
    #[allow(dead_code, reason = "Used by the separate B2 loopback QA crate.")]
    pub(super) fn from_connected(wire: T) -> Self {
        Self {
            wire: Some(wire),
            pending: None,
            closed: false,
        }
    }

    #[allow(dead_code, reason = "Used by the separate B2 loopback QA crate.")]
    pub(super) fn connected(&mut self) -> Option<&mut T> {
        self.wire.as_mut()
    }

    fn install(&mut self, mut result: Undelivered<T>) -> Result<(), Failure> {
        self.pending
            .as_ref()
            .ok_or(Failure::Transport)?
            .signal
            .check()?;
        self.wire = result.0.take();
        self.pending = None;
        Ok(())
    }
}

impl<T: Transport + Send + 'static> Opening<T> {
    pub(super) fn start(
        slot: Arc<OpenSlot>,
        deadline: Instant,
        wake_on_cancel: impl FnOnce() + 'static,
        connect: impl FnOnce(OpenSignal) -> Result<T, Failure> + Send + 'static,
    ) -> Result<Self, Failure> {
        let signal = OpenSignal {
            deadline,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        signal.check()?;
        slot.0
            .compare_exchange(false, true, SeqCst, SeqCst)
            .map_err(|_| Failure::Transport)?;
        let lease = Lease(slot);
        let (send, result) = mpsc::sync_channel(1);
        let worker = signal.clone();
        std::thread::Builder::new()
            .name("tingzi-b2-open".into())
            .spawn(move || {
                let _lease = lease;
                let answer = worker
                    .check()
                    .and_then(|()| connect(worker.clone()))
                    .map(|wire| Undelivered(Some(wire)));
                let answer = worker.check().and(answer);
                // SendError drops Undelivered; so does an unread queue, even in the cancellation race.
                let _ = send.send(answer);
            })
            .map_err(|_| Failure::Transport)?;
        Ok(Self {
            pending: Some(Pending {
                signal,
                result,
                wake_on_cancel: Box::new(wake_on_cancel),
            }),
            wire: None,
            closed: false,
        })
    }
}

impl<T: Transport> Transport for Opening<T> {
    fn check(&mut self) -> Result<(), Failure> {
        if self.closed {
            return Err(Failure::Transport);
        }
        if let Some(pending) = &self.pending {
            return pending.signal.check();
        }
        self.wire.as_mut().ok_or(Failure::Transport)?.check()
    }

    fn poll(&mut self) -> Result<Poll<Option<(NonZeroU64, Event)>>, Failure> {
        if self.closed {
            return Err(Failure::Transport);
        }
        if let Some(pending) = &self.pending {
            pending.signal.check()?;
            match pending.result.try_recv() {
                Ok(result) => self.install(result?)?,
                Err(TryRecvError::Empty) => return Ok(Poll::Pending),
                Err(TryRecvError::Disconnected) => return Err(Failure::Transport),
            }
        }
        self.wire.as_mut().ok_or(Failure::Transport)?.poll()
    }

    fn wait(&mut self) -> Result<(), Failure> {
        if self.closed {
            return Err(Failure::Transport);
        }
        if let Some(pending) = &self.pending {
            pending.signal.check()?;
            // Desktop uses poll, not wait. Preserve bounded waiting for the isolated wire harness.
            let wait = pending
                .signal
                .deadline()
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(10));
            return match pending.result.recv_timeout(wait) {
                Ok(result) => self.install(result?),
                Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(Failure::Transport),
            };
        }
        self.wire.as_mut().ok_or(Failure::Transport)?.wait()
    }

    fn ready(&mut self) {
        if let Some(wire) = &mut self.wire {
            wire.ready();
        }
    }

    fn send_pcm(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        if self.closed {
            return Err(Failure::Transport);
        }
        self.wire
            .as_mut()
            .ok_or(Failure::Transport)?
            .send_pcm(bytes)
    }

    fn end_audio(&mut self) -> Result<(), Failure> {
        if self.closed {
            return Err(Failure::Transport);
        }
        self.wire.as_mut().ok_or(Failure::Transport)?.end_audio()
    }

    fn completed(&mut self) {
        if let Some(wire) = &mut self.wire {
            wire.completed();
        }
    }

    fn close(&mut self) {
        // Both Adapter and its owner may cancel a failed round, and Drop is a final
        // safety net. Report cleanup evidence without asking the transport to close twice.
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        if let Some(pending) = self.pending.take() {
            pending.signal.cancelled.store(true, SeqCst);
            (pending.wake_on_cancel)();
            // Drop the waiting receiver without joining a slow DNS/TLS/API opener.
        }
        if let Some(wire) = &mut self.wire {
            wire.close();
        }
    }

    fn finish_close(&mut self) {
        if let Some(wire) = &mut self.wire {
            wire.finish_close();
        }
    }
}

impl<T: Transport> Drop for Opening<T> {
    fn drop(&mut self) {
        self.close();
    }
}
