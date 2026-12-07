//! Cross-process check of the real Windows edit writer, without focus, keyboard, clipboard or IME.
use super::*;
use crate::deliver::{ConfirmedWrite, Desk, Mode};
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
    let selection9 = make(0x0080);
    let selection8 = make(0x0080);
    let split_pair = make(0x0080);
    for (field, limit, value) in [
        (selection9, 9, windows::core::w!("前舊尾")),
        (selection8, 8, windows::core::w!("前舊尾")),
        (split_pair, 11, windows::core::w!("X🙂Y")),
    ] {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
            SetWindowTextW(field, value).unwrap();
            for (cmd, w, l) in [(0x00C5, limit, 0), (0x00B1, 1, 2)] {
                assert_ne!(
                    SendMessageTimeoutW(
                        field,
                        cmd,
                        WPARAM(w),
                        LPARAM(l),
                        SMTO_ABORTIFHUNG,
                        1000,
                        None
                    )
                    .0,
                    0
                );
            }
        }
    }
    println!(
        "\nB2_EDIT {} {} {} {} {} {}",
        target.0 as isize,
        decoy.0 as isize,
        limited.0 as isize,
        selection9.0 as isize,
        selection8.0 as isize,
        split_pair.0 as isize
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
        String::from_utf16(&self.raw()).expect("valid UTF-16 in disposable Edit")
    }

    fn raw(&self) -> Vec<u16> {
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
        buf[..len].to_vec()
    }

    fn query(&self, msg: u32, arg: usize) -> usize {
        assert!(self.valid());
        let mut result = 0;
        unsafe {
            assert_ne!(
                SendMessageTimeoutW(
                    handle(self.allow),
                    msg,
                    WPARAM(arg),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    1000,
                    Some(&mut result)
                )
                .0,
                0
            );
        }
        result
    }

    fn selection(&self) -> (usize, usize) {
        let packed = self.query(0x00B0, 0);
        (packed & 0xffff, (packed >> 16) & 0xffff)
    }

    fn set_selection(&self, start: usize, end: isize) {
        assert!(self.valid());
        unsafe {
            assert_ne!(
                SendMessageTimeoutW(
                    handle(self.allow),
                    0x00B1,
                    WPARAM(start),
                    LPARAM(end),
                    SMTO_ABORTIFHUNG,
                    1000,
                    None
                )
                .0,
                0
            );
        }
    }

    fn verifies(&self, limits: b2_edit::Layout) -> bool {
        let raw = self.raw(); // WM_GETTEXT only in the owned disposable child.
        raw.len() == limits.count
            && String::from_utf16(&raw).is_ok()
            && [limits.start, limits.end].into_iter().all(|at| {
                raw.get(at)
                    .is_none_or(|unit| !(0xdc00..=0xdfff).contains(unit))
            })
    }
}
impl Desk for TestTarget {
    fn wait_released(&mut self, _: &dyn Fn() -> bool) {}
    fn copy(&mut self, _: &str) -> bool {
        panic!("native B2 final must never change clipboard")
    }
    fn clipboard_holds(&mut self, _: &str) -> bool {
        false
    }
    fn still_there(&mut self) -> bool {
        self.valid()
    }
    fn write_confirmed(
        &mut self,
        text: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<ConfirmedWrite> {
        b2_edit::write_with_boundaries(
            &self.spot,
            text,
            &|| self.valid() && !cancelled(),
            |limits| self.verifies(limits),
        )
    }
    fn write_directly(&mut self, text: &str) -> Option<ConfirmedWrite> {
        panic!(
            "native B2 final must not retry through the legacy direct writer: {}",
            text.len()
        )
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
    assert_eq!(handles.len(), 6);
    assert_ne!(handles[0], handles[1]);
    let bound = |hwnd| TestTarget {
        spot: Spot {
            window: hwnd,
            process: pid,
            focus: hwnd,
        },
        allow: hwnd,
    };
    // An originally empty native field can revise only this round's exact text.
    // A moved caret or a same-length manual edit must suppress BOTH deletion and insertion.
    let field = bound(handles[0]);
    let anchor = LiveField::capture_native(field.spot).unwrap();
    let here = || field.valid();
    assert_eq!(anchor.apply_native("", "abc🙂", &here), ConfirmedWrite::Inserted);
    assert_eq!(anchor.apply_native("abc🙂", "ax", &here), ConfirmedWrite::Inserted);
    assert_eq!(field.read(), "ax");
    field.set_selection(0, 0);
    assert_eq!(anchor.apply_native("ax", "NO", &here), ConfirmedWrite::Refused);
    assert_eq!(field.read(), "ax");
    field.set_selection(0, -1);
    assert!(replace_selection(handle(field.allow), &wide("zz"), SMTO_ABORTIFHUNG));
    assert_eq!(field.selection(), (2, 2));
    assert_eq!(anchor.apply_native("ax", "NO", &here), ConfirmedWrite::Refused);
    assert_eq!(field.read(), "zz");
    assert_eq!(anchor.apply_native("zz", "NO", &|| false), ConfirmedWrite::Refused);
    field.set_selection(0, -1);
    assert!(replace_selection(handle(field.allow), &wide(""), SMTO_ABORTIFHUNG));
    assert!(bound(handles[1]).read().is_empty());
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
    const BEFORE: &str = "前舊尾";
    const FIXTURE: &str = "藥API🙂。";
    const REPLACED: &str = "前藥API🙂。尾";
    let ordinary = bound(handles[3]);
    // The general Desktop route must not try to prove an interior selection using private text.
    assert_eq!(
        write_confirmed_edit(&ordinary.spot, FIXTURE, &|| ordinary.valid()),
        Some(ConfirmedWrite::Refused)
    );
    assert_eq!(ordinary.read(), BEFORE);
    assert_eq!(ordinary.selection(), (1, 2));
    let split = bound(handles[5]);
    assert_eq!(split.read(), "X🙂Y");
    assert_eq!(split.selection(), (1, 2));
    assert_eq!(
        b2_edit::write_with_boundaries(&split.spot, FIXTURE, &|| split.valid(), |limits| split
            .verifies(limits)),
        Some(ConfirmedWrite::Refused)
    );
    assert_eq!(split.read(), "X🙂Y");
    assert_eq!(split.selection(), (1, 2));
    assert_eq!(
        b2_edit::write_with_boundaries(&ordinary.spot, FIXTURE, &|| ordinary.valid(), |limits| {
            assert!(ordinary.verifies(limits));
            ordinary.set_selection(0, 0);
            true
        }),
        Some(ConfirmedWrite::Refused)
    );
    assert_eq!(ordinary.read(), BEFORE);
    assert_eq!(ordinary.selection(), (0, 0));
    // The reverse selection is normalized by Win32 and replaces the same code unit.
    ordinary.set_selection(2, 1);
    assert_eq!(ordinary.selection(), (1, 2));
    assert_eq!(
        (
            BEFORE.encode_utf16().count(),
            FIXTURE.encode_utf16().count(),
            REPLACED.encode_utf16().count()
        ),
        (3, 7, 9)
    );
    for (hwnd, fits) in [(handles[3], true), (handles[4], false)] {
        let mut desk = bound(hwnd);
        assert_eq!(desk.read(), BEFORE);
        assert_eq!(desk.selection(), (1, 2));
        let id = ui.begin(hwnd, None).unwrap();
        let notice = |output| Notice { run: id, output };
        ui.observe(notice(Output::Ready));
        ui.stop(id);
        ui.observe(notice(Output::Final));
        let (at, text) = ui
            .observe(notice(Output::Completed(Some(FIXTURE.into()))))
            .unwrap();
        assert_eq!(at, hwnd);
        let result = text.deliver(Mode::Insert, &mut desk, || id.get());
        assert!(!result.copied && !result.cancelled);
        assert_eq!(result.inserted, fits);
        if fits {
            assert_eq!(desk.read(), REPLACED);
            assert_eq!(desk.selection(), (8, 8));
        } else {
            assert!(result.expand);
            assert_eq!(result.preview.as_deref(), Some(FIXTURE));
            assert_eq!(desk.read(), BEFORE);
            assert_eq!(desk.selection(), (1, 2));
        }
    }
    // A full-value selection has provable boundaries without the fixture's content callback.
    ordinary.set_selection(0, -1);
    assert_eq!(ordinary.selection(), (0, 9));
    assert!(LiveField::capture_native(ordinary.spot).is_none());
    assert_eq!(
        write_confirmed_edit(&ordinary.spot, FIXTURE, &|| ordinary.valid()),
        Some(ConfirmedWrite::Inserted)
    );
    assert_eq!(ordinary.read(), FIXTURE);
    assert_eq!(ordinary.selection(), (7, 7));
}
