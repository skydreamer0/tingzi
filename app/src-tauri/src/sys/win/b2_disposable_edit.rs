//! Cross-process check of the real Windows edit writer, without focus, keyboard, clipboard or IME.
use super::*;
use crate::deliver::{Desk, Mode};
use crate::recognise::{
    controls::Controls,
    session::{Notice, Output},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Stdio},
    sync::mpsc,
    time::Duration,
};
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, HMENU, MSG, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_GETTEXT,
};

#[test]
#[ignore = "child fixture launched by confirmed_round_writes_only_the_disposable_process"]
fn disposable_process_fixture() {
    assert_eq!(std::env::var("TINGZI_B2_EDIT_FIXTURE").as_deref(), Ok("1"));
    let make = |style| unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::w!("Edit"),
            PCWSTR::null(),
            WINDOW_STYLE(style),
            0,
            0,
            80,
            20,
            HWND::default(),
            HMENU::default(),
            HINSTANCE::default(),
            None,
        )
        .unwrap()
    };
    // No WS_VISIBLE, no activation, no foreground probing.
    let (target, decoy, limited) = (make(0x0080), make(0), make(0x0080));
    // An explicit limit plus pre-existing text: even short dictated text may not fit.
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
        SetWindowTextW(limited, windows::core::w!("ABC")).unwrap();
        assert_ne!(
            SendMessageTimeoutW(
                limited,
                0x00C5,
                WPARAM(5),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                1000,
                None
            )
            .0,
            0
        );
    }
    println!(
        "\nB2_EDIT {} {} {}",
        target.0 as isize, decoy.0 as isize, limited.0 as isize
    );
    std::io::stdout().flush().unwrap();
    // Independent expiry if the parent disappears before Drop can reap this fixture.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(12));
        std::process::exit(0);
    });
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    }
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TestTarget {
    spot: Spot,
    allow: isize,
    forbid_copy: bool,
}
impl TestTarget {
    fn valid(&self) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(handle(self.spot.focus), Some(&mut pid));
        }
        self.spot.focus == self.allow
            && self.spot.window == self.allow
            && pid == self.spot.process
            && pid != 0
            && pid != std::process::id()
    }
    fn read(&self) -> String {
        assert!(self.valid());
        let mut buf = [0u16; 128];
        let mut len = 0;
        unsafe {
            assert_ne!(
                SendMessageTimeoutW(
                    handle(self.allow),
                    WM_GETTEXT,
                    WPARAM(buf.len()),
                    LPARAM(buf.as_mut_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    1000,
                    Some(&mut len)
                )
                .0,
                0
            );
        }
        assert!(len < buf.len());
        String::from_utf16_lossy(&buf[..len])
    }
}
impl Desk for TestTarget {
    fn wait_released(&mut self, _: &dyn Fn() -> bool) {}
    fn copy(&mut self, _: &str) -> bool {
        assert!(
            !self.forbid_copy,
            "restricted field tried to change clipboard"
        );
        false
    }
    fn clipboard_holds(&mut self, _: &str) -> bool {
        false
    }
    fn still_there(&mut self) -> bool {
        self.valid()
    }
    fn may_accept_final(&mut self, text: &str) -> bool {
        self.valid() && may_accept_final(&self.spot, text)
    }
    fn write_directly(&mut self, text: &str) -> bool {
        self.valid() && write_to_text_box(&self.spot, text)
    }
    fn paste(&mut self) -> bool {
        panic!("global paste must never run")
    }
    fn held(&mut self) -> bool {
        false
    }
}

#[test]
fn confirmed_round_writes_only_the_disposable_process() {
    use std::os::windows::process::CommandExt;
    let mut child = OwnedChild(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "sys::win::b2_disposable_edit::disposable_process_fixture",
                "--nocapture",
            ])
            .env("TINGZI_B2_EDIT_FIXTURE", "1")
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    let pipe = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some(pair) = line.strip_prefix("B2_EDIT ") {
                let _ = tx.send(pair.to_owned());
                break;
            }
        }
    });
    let pair = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    reader.join().unwrap();
    let handles: Vec<isize> = pair
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(handles.len(), 3);
    assert_ne!(handles[0], handles[1]);
    let bound = |hwnd| TestTarget {
        spot: Spot {
            window: hwnd,
            process: pid,
            focus: hwnd,
        },
        allow: hwnd,
        forbid_copy: hwnd != handles[0],
    };
    let mut ui = Controls::default();
    let id = ui.begin(handles[0], None).unwrap();
    let notice = |output| Notice { run: id, output };
    ui.observe(notice(Output::Ready));
    ui.observe(notice(Output::Interim("暫定".into())));
    assert!(bound(handles[0]).read().is_empty());
    ui.stop(id);
    ui.observe(notice(Output::Final));
    let (handle_id, final_text) = ui
        .observe(notice(Output::Completed(Some("合成 ECG，完成。".into()))))
        .unwrap();
    let mut desk = bound(handle_id);
    let outcome = final_text.deliver(Mode::Insert, &mut desk, || id.get());
    assert!(outcome.inserted && !outcome.copied);
    assert_eq!(desk.read(), "合成 ECG，完成。");
    assert!(ui
        .observe(notice(Output::Completed(Some("again".into()))))
        .is_none());
    assert!(bound(handles[1]).read().is_empty());
    for (handle, original) in [(handles[1], ""), (handles[2], "ABC")] {
        let id = ui.begin(handle, None).unwrap();
        let notice = |output| Notice { run: id, output };
        ui.observe(notice(Output::Ready));
        ui.stop(id);
        ui.observe(notice(Output::Final));
        let (at, text) = ui
            .observe(notice(Output::Completed(Some("合成 ECG，完成。".into()))))
            .unwrap();
        let outcome = text.deliver(Mode::Insert, &mut bound(at), || id.get());
        assert!(!outcome.inserted && !outcome.copied && outcome.expand && !outcome.cancelled);
        assert_eq!(outcome.preview.as_deref(), Some("合成 ECG，完成。"));
        assert_eq!(bound(handle).read(), original);
    }
    assert_eq!(bound(handles[0]).read(), "合成 ECG，完成。");
}
