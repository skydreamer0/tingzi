//! A setting-page level check must release its native input stream before its successor opens.
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub(super) struct Device {
    held: Mutex<bool>,
    released: Condvar,
}

pub(super) struct Lease<'a>(&'a Device);

impl Device {
    pub(super) const fn new() -> Self {
        Self { held: Mutex::new(false), released: Condvar::new() }
    }

    pub(super) fn acquire(&self, budget: Duration) -> Option<Lease<'_>> {
        let held = self.held.lock().ok()?;
        let (mut held, _) = self.released.wait_timeout_while(held, budget, |held| *held).ok()?;
        if *held { return None; }
        *held = true;
        Some(Lease(self))
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        *self.0.held.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.0.released.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};

    #[test]
    fn new_probe_waits_for_stream_destructor_not_only_stop_request() {
        struct SlowClose(mpsc::Sender<()>, mpsc::Receiver<()>);
        impl Drop for SlowClose {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
                self.1.recv_timeout(Duration::from_secs(3)).unwrap();
            }
        }
        let device = Device::new();
        thread::scope(|scope| {
            let (closing, started_close) = mpsc::channel();
            let (allow, finish_close) = mpsc::channel();
            let stream = (SlowClose(closing, finish_close), device.acquire(Duration::ZERO).unwrap());
            scope.spawn(move || drop(stream));
            started_close.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(device.acquire(Duration::ZERO).is_none());
            let next = scope.spawn(|| device.acquire(Duration::from_secs(3)).is_some());
            allow.send(()).unwrap();
            assert!(next.join().unwrap());
            assert!(device.acquire(Duration::ZERO).is_some());
        });
    }
}
