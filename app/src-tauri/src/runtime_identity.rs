//! Metadata only: the Windows launcher's positive readiness proof for this exact process.
//! This is not another control channel. The client connects read-only and sends no command.

const MAX_WIRE: usize = 32 * 1024;

fn wire(pid: u32, sha: Option<&str>, installed: bool, path: &str) -> Option<String> {
    if pid == 0 || path.is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let sha = sha.filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    let scope = if installed && sha.is_some() { "installed" } else { "preview" };
    let row = format!("1\t{pid}\t{}\t{scope}\t{path}\n", sha.unwrap_or("-"));
    (row.len() <= MAX_WIRE).then_some(row)
}

#[cfg(windows)]
mod win {
    use super::{wire, MAX_WIRE};
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::Write;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const OUTBOUND: u32 = 0x0000_0002;
    const FIRST_INSTANCE: u32 = 0x0008_0000;
    const REJECT_REMOTE: u32 = 0x0000_0008;
    const PIPE_CONNECTED: u32 = 535;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(name: *const u16, access: u32, mode: u32, max_instances: u32,
            output_bytes: u32, input_bytes: u32, default_timeout: u32, security: *const c_void) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> i32;
        fn GetLastError() -> u32;
        fn GetNamedPipeClientProcessId(pipe: Handle, pid: *mut u32) -> i32;
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }

    fn login_session(pid: u32) -> Option<u32> {
        let mut session = 0;
        // SAFETY: an initialized writable DWORD is used only for this call.
        (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
    }

    fn serve(pid: u32, session: u32, row: String) {
        let name = format!(r"\\.\pipe\Tingzi.VoiceIdentity.v1.{pid}")
            .encode_utf16().chain(std::iter::once(0)).collect::<Vec<_>>();
        loop {
            // SAFETY: name is NUL-terminated and security is null (the Win32 default).
            // Only local, same-session clients receive the small read-only identity record.
            let raw = unsafe { CreateNamedPipeW(name.as_ptr(), OUTBOUND | FIRST_INSTANCE,
                REJECT_REMOTE, 1, MAX_WIRE as u32, 0, 0, std::ptr::null()) };
            if raw == INVALID_HANDLE_VALUE { return; }
            // SAFETY: this successful create supplied a fresh owned handle.
            let owner = unsafe { OwnedHandle::from_raw_handle(raw) };
            // SAFETY: synchronous pipe, so no OVERLAPPED lifetime is needed.
            let connected = unsafe {
                ConnectNamedPipe(raw, std::ptr::null_mut()) != 0 || GetLastError() == PIPE_CONNECTED
            };
            if !connected {
                // Don't spin on an invalid/failed connection.
                return;
            }
            let mut client = 0;
            // SAFETY: pipe is owned and client points to a writable DWORD.
            if unsafe { GetNamedPipeClientProcessId(raw, &mut client) } != 0
                && login_session(client) == Some(session)
            {
                // One frame fits the outbound buffer. No command input, flush, or
                // DisconnectNamedPipe: the latter would discard unread data.
                let _ = File::from(owner).write_all(row.as_bytes());
            }
        }
    }

    pub fn after_startup() {
        let pid = std::process::id();
        let Some(session) = login_session(pid) else { return };
        let Ok(path) = std::env::current_exe().and_then(|p| p.canonicalize()) else { return };
        let registered = crate::sys::is_registered_float() && std::env::var_os("TINGZI_RECORD_KEY").is_none();
        let Some(row) = path.to_str().and_then(|p| wire(pid, option_env!("SOURCE_SHA"), registered, p)) else { return };
        let _ = std::thread::Builder::new().name("tingzi-runtime-identity".into()).spawn(move || serve(pid, session, row));
    }
}

#[cfg(windows)]
pub use win::after_startup;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_keeps_full_identity_and_unicode_path() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let path = r"\\?\C:\Program Files\聽字\TingziFloat.exe";
        let row = wire(123, Some(sha), true, path).unwrap();
        assert_eq!(row, format!("1\t123\t{sha}\tinstalled\t{path}\n"));
        assert!(wire(123, Some(sha), false, path).unwrap().contains("\tpreview\t"));
        assert!(wire(123, Some("0123456"), true, path).unwrap().contains("\t-\tpreview\t"));
    }

    #[test]
    fn malformed_or_oversized_values_dont_become_attestations() {
        for path in ["", "one\ttwo", "line\nbreak", "nul\0path"] {
            assert!(wire(3, None, true, path).is_none());
        }
        assert!(wire(0, None, true, "nonzero").is_none());
        assert!(wire(1, None, false, &"字".repeat(MAX_WIRE / 3 + 1)).is_none());
        assert!(wire(1, Some(&"F".repeat(40)), true, "uppercase").unwrap().contains("\t-\tpreview\t"));
    }
}
