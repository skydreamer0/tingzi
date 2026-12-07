//! Direct native smoke, independent of installed Tingzi and Tauri.
//! SOURCE_SHA must be fixed by the caller at compile time.
mod sys {
    pub fn is_registered_float() -> bool { true } // isolated identity fixture
}
#[path = "../src/runtime_identity.rs"]
mod runtime_identity;

use std::{ffi::c_void, fs::File, io::Read, os::windows::io::AsRawHandle, time::{Duration, Instant}};

#[link(name = "kernel32")]
extern "system" {
    fn GetNamedPipeServerProcessId(pipe: *mut c_void, pid: *mut u32) -> i32;
}

fn main() {
    let pid = std::process::id();
    let name = format!(r"\\.\pipe\Tingzi.VoiceIdentity.v1.{pid}");
    assert!(File::open(&name).is_err(), "endpoint appeared before readiness");
    runtime_identity::after_startup();
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    let expected = format!("1\t{pid}\t{}\tinstalled\t{}\n", env!("SOURCE_SHA"), exe.to_str().unwrap());
    for _ in 0..32 {
        let until = Instant::now() + Duration::from_secs(2);
        let mut client = loop {
            match File::open(&name) {
                Ok(file) => break file,
                Err(error) if Instant::now() >= until => panic!("identity endpoint unavailable: {error}"),
                Err(_) => std::thread::sleep(Duration::from_millis(3)),
            }
        };
        let mut observed = 0;
        // SAFETY: client remains open and the out pointer refers to an initialized local DWORD.
        assert_ne!(unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut observed) }, 0);
        assert_eq!(observed, pid);
        let mut frame = String::new();
        client.read_to_string(&mut frame).expect("read native identity frame");
        assert_eq!(frame, expected);
    }
    println!("PASS: native read-only readiness, server PID, SHA and image path (32/32)");
}
