//! Keep the lock inode: deleting it while another opener waits would create two owners.
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) struct Owner {
    pub listener: UnixListener,
    _lock: File,
}

pub(super) fn claim(socket: &Path) -> io::Result<Option<Owner>> {
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(socket.with_extension("lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::other("invalid instance lock"));
    }
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let listener = match UnixListener::bind(socket) {
        Ok(listener) => listener,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            // Older releases do not take the lock. Never unlink an active listener, a
            // regular file/symlink, or a socket whose status we cannot establish.
            if !fs::symlink_metadata(socket)?.file_type().is_socket() { return Err(e); }
            match UnixStream::connect(socket) {
                Ok(_) => return Ok(None),
                Err(e) if e.kind() == ErrorKind::ConnectionRefused => {}
                Err(e) => return Err(e),
            }
            fs::remove_file(socket)?;
            UnixListener::bind(socket)?
        }
        Err(e) => return Err(e),
    };
    Ok(Some(Owner { listener, _lock: lock }))
}

/// Legacy signal names are plain UTF-8, optionally terminated by CR/LF.
pub(super) fn signal_index(socket: &mut UnixStream, names: &[String]) -> io::Result<Option<usize>> {
    let max = names.iter().map(String::len).max().unwrap_or(0) + 2;
    let mut bytes = vec![0; max + 1]; // one overflow byte: never accept a truncated prefix
    let mut used = 0;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { return Err(ErrorKind::TimedOut.into()); }
        socket.set_read_timeout(Some(left))?;
        match socket.read(&mut bytes[used..]) {
            Ok(0) => {
                let signal = std::str::from_utf8(&bytes[..used]).ok().map(str::trim);
                return Ok(names.iter().position(|n| Some(n.as_str()) == signal));
            }
            Ok(n) => { used += n; if used > max { return Ok(None); } }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn signals_require_an_entire_known_command() {
        use std::io::Write;
        use std::net::Shutdown;
        for (input, want) in [("Settings",Some(0)),("Settings\r\n",Some(0)),("Settings   unexpected",None),("",None)] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            client.write_all(input.as_bytes()).unwrap(); client.shutdown(Shutdown::Write).unwrap();
            assert_eq!(signal_index(&mut server, &["Settings".to_owned()]).unwrap(), want);
        }
    }
    #[test]
    fn races_legacy_stale_and_invalid_paths() {
        let dir = std::env::temp_dir().join(format!("tz-lock-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("app.sock");
        let barrier = Arc::new(Barrier::new(12));
        let workers: Vec<_> = (0..12).map(|_| {
            let (barrier, path) = (barrier.clone(), path.clone());
            thread::spawn(move || { barrier.wait(); claim(&path).unwrap() })
        }).collect();
        let owners: Vec<_> = workers.into_iter().filter_map(|w| w.join().unwrap()).collect();
        assert_eq!(owners.len(), 1);
        let client = UnixStream::connect(&path).unwrap();
        let _ = owners[0].listener.accept().unwrap();
        drop(client);
        drop(owners);
        // The old socket remains after process exit, but a new owner can reclaim it.
        assert!(claim(&path).unwrap().is_some());
        fs::remove_file(&path).unwrap();
        let legacy = UnixListener::bind(&path).unwrap();
        assert!(claim(&path).unwrap().is_none());
        assert!(legacy.accept().is_ok());
        drop(legacy);
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"keep").unwrap();
        assert!(claim(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        assert!(claim(&dir.join("missing/sub.sock")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
