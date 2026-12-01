//! Disposable Windows test surface over the reusable, strictly loopback session.
use std::{
    cell::RefCell,
    ffi::OsString,
    fs::File,
    io::Read,
    mem::{size_of, zeroed},
    os::windows::ffi::OsStringExt,
    process::ExitCode,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use tingzi_b2_lab::{
    cloud_gate,
    session::{self, Controls, Source},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::Dialogs::*,
        Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled},
        WindowsAndMessaging::*,
    },
};

const MODE: i32 = 101;
const FILE: i32 = 102;
const DEMO: i32 = 103;
const START: i32 = 104;
const STOP: i32 = 105;
const CANCEL: i32 = 106;
const SOURCE: i32 = 110;
const STATUS: i32 = 111;
const PART: i32 = 112;
const FINAL: i32 = 113;
const TIME: i32 = 114;
const CLOUD: i32 = 2;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
unsafe fn label(h: HWND, id: i32, s: &str) {
    SetWindowTextW(GetDlgItem(h, id), wide(s).as_ptr());
}
unsafe fn enabled(h: HWND, id: i32, on: bool) {
    EnableWindow(GetDlgItem(h, id), on as i32);
}
unsafe fn available(h: HWND, running: bool) {
    for i in [MODE, FILE, DEMO, START] {
        enabled(h, i, !running)
    }
    for i in [STOP, CANCEL] {
        enabled(h, i, running)
    }
}
unsafe fn mode(h: HWND) -> i32 {
    SendDlgItemMessageW(h, MODE, CB_GETCURSEL, 0, 0) as i32
}
unsafe fn wipe(h: HWND) {
    for i in [PART, FINAL] {
        label(h, i, "");
    }
    label(h, TIME, "尚無量測");
}
unsafe fn choice(h: HWND) {
    wipe(h);
    let m = mode(h);
    match m {
        CLOUD => {
            let msg = cloud_gate::preflight().expect_err("standalone cloud unavailable");
            label(
                h,
                STATUS,
                &format!("Claude Cloud｜{} · {}", cloud_gate::STATUS_CODE, msg),
            );
        }
        1 => label(h, STATUS, "Local｜未接本機辨識引擎；不產生辨識文字。"),
        _ => label(
            h,
            STATUS,
            "Mock｜準備就緒。按「開始測試」播放測試流程；不會播放音效或開啟麥克風。",
        ),
    }
    for i in [START, FILE, DEMO] {
        enabled(h, i, m == 0);
    }
}

struct App {
    source: Source,
    worker: Option<(Controls, Receiver<Update>, Instant)>,
    first: Option<u128>,
    last: Option<String>,
    // An opt-in hidden regression run. Never synthesizes system input or opens the mic.
    smoke: bool,
    stage: u8,
    since: Instant,
    saw_interim: bool,
}
enum Update {
    Event(String, String),
    Done(Result<(), &'static str>),
}
thread_local! {static APP:RefCell<App>=RefCell::new(App{source:Source::Demo,worker:None,first:None,last:None,smoke:false,stage:0,since:Instant::now(),saw_interim:false});}

unsafe fn add(
    h: HWND,
    cl: &str,
    value: &str,
    id: i32,
    x: i32,
    y: i32,
    w: i32,
    ht: i32,
    style: u32,
) -> HWND {
    let hwnd = CreateWindowExW(
        0,
        wide(cl).as_ptr(),
        wide(value).as_ptr(),
        WS_VISIBLE | WS_CHILD | style,
        x,
        y,
        w,
        ht,
        h,
        id as usize as _,
        GetModuleHandleW(null()),
        null(),
    );
    if !hwnd.is_null() {
        SendMessageW(
            hwnd,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT) as usize,
            1,
        );
    }
    hwnd
}
unsafe fn controls(h: HWND) -> bool {
    let mut ok = true;
    let mut put = |c, s, id, x, y, w, ht, style| {
        let hwnd = add(h, c, s, id, x, y, w, ht, style);
        ok &= !hwnd.is_null();
        hwnd
    };
    put(
        "STATIC",
        "聽字 B2 Lab　｜　語音串流測試",
        1,
        20,
        16,
        590,
        23,
        0,
    );
    put(
        "STATIC",
        "本機測試不會錄音、上傳、存下逐字稿或寫入其他視窗。",
        2,
        20,
        44,
        610,
        22,
        0,
    );
    put("STATIC", "模式", 3, 20, 85, 50, 23, 0);
    let cb = put(
        "COMBOBOX",
        "",
        MODE,
        72,
        81,
        385,
        130,
        WS_TABSTOP | CBS_DROPDOWNLIST as u32,
    );
    for s in [
        "Mock  ·  本機腳本（不是語音辨識）",
        "Local  ·  未接入辨識引擎",
        "Claude Cloud  ·  未接通",
    ] {
        SendMessageW(cb, CB_ADDSTRING, 0, wide(s).as_ptr() as isize);
    }
    SendMessageW(cb, CB_SETCURSEL, 0, 0);
    put("BUTTON", "內建樣本", DEMO, 20, 119, 108, 30, WS_TABSTOP);
    put("BUTTON", "選擇 WAV…", FILE, 138, 119, 112, 30, WS_TABSTOP);
    put(
        "STATIC",
        "內建 3.6 秒合成 PCM（無語音）",
        SOURCE,
        264,
        126,
        405,
        30,
        0,
    );
    put(
        "BUTTON",
        "開始測試",
        START,
        20,
        169,
        120,
        36,
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
    );
    put("BUTTON", "停止並定稿", STOP, 152, 169, 120, 36, WS_TABSTOP);
    put("BUTTON", "取消", CANCEL, 284, 169, 100, 36, WS_TABSTOP);
    put("STATIC", "", STATUS, 20, 225, 620, 43, 0);
    put(
        "STATIC",
        "暫定稿（Mock 使用固定測試文字）",
        5,
        20,
        278,
        615,
        23,
        0,
    );
    put(
        "EDIT",
        "",
        PART,
        20,
        304,
        615,
        42,
        WS_BORDER | ES_MULTILINE as u32 | ES_READONLY as u32,
    );
    put("STATIC", "整輪定稿", 6, 20, 360, 615, 20, 0);
    put(
        "EDIT",
        "",
        FINAL,
        20,
        383,
        615,
        49,
        WS_BORDER | ES_MULTILINE as u32 | ES_READONLY as u32,
    );
    put("STATIC", "尚無量測", TIME, 20, 446, 615, 21, 0);
    available(h, false);
    choice(h);
    ok
}
unsafe fn pick(h: HWND) {
    const EXT: &str = "WAV 音檔（*.wav）\0*.wav\0\0";
    let filter = wide(EXT);
    let mut path = vec![0u16; 32768];
    let mut o: OPENFILENAMEW = zeroed();
    o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    o.hwndOwner = h;
    o.lpstrFile = path.as_mut_ptr();
    o.nMaxFile = path.len() as u32;
    o.lpstrFilter = filter.as_ptr();
    o.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT;
    if GetOpenFileNameW(&mut o) == 0 {
        return;
    }
    let end = path.iter().position(|&c| c == 0).unwrap_or(0);
    let name = OsString::from_wide(&path[..end]);
    let load = || {
        let f = File::open(name).map_err(|_| "wav_open")?;
        let mut buf = Vec::new();
        f.take(session::MAX_WAV_FILE + 1)
            .read_to_end(&mut buf)
            .map_err(|_| "wav_read")?;
        Source::wave(&buf)
    };
    wipe(h);
    match load() {
        Ok(src) => {
            label(
                h,
                SOURCE,
                &format!("已選 WAV · {} ms · 16 kHz / mono / PCM16", src.millis()),
            );
            APP.with_borrow_mut(|a| a.source = src);
            label(
                h,
                STATUS,
                "WAV 已載入。Mock 會使用音訊封包，但固定測試文字不是音檔的辨識結果。",
            );
        }
        Err(e) => label(
            h,
            STATUS,
            &format!(
                "WAV 未載入（{e}）。請選 16 kHz、單聲道、16-bit PCM，最長 120 秒。原音源未變。"
            ),
        ),
    }
}
unsafe fn start(h: HWND) {
    if mode(h) != 0 {
        choice(h);
        return;
    }
    APP.with_borrow_mut(|a| {
        if a.worker.is_some() {
            return;
        }
        wipe(h);
        a.first = None;
        a.last = None;
        a.saw_interim = false;
        let (tx, rx) = mpsc::channel();
        let ctl = Controls::default();
        let c = ctl.clone();
        let src = a.source.clone();
        let spawned = thread::Builder::new()
            .name("local-test-turn".into())
            .spawn(move || {
                let out = session::run_mock(src, c, true, |k, v| {
                    let _ = tx.send(Update::Event(k.to_owned(), v.to_owned()));
                });
                let _ = tx.send(Update::Done(out));
            });
        match spawned {
            Ok(_) => {
                a.worker = Some((ctl, rx, Instant::now()));
                available(h, true);
                label(h, STATUS, "Mock｜正在連接本機測試服務…");
            }
            Err(_) => label(h, STATUS, "無法啟動測試工作。請關閉視窗並重試。"),
        }
    });
}
unsafe fn command(h: HWND, id: i32, code: u16) {
    match id {
        MODE if code == CBN_SELCHANGE as u16 => choice(h),
        START => start(h),
        STOP | CANCEL => APP.with_borrow_mut(|a| {
            if let Some((c, _, _)) = &a.worker {
                if id == STOP {
                    c.stop();
                    label(h, STATUS, "Mock｜已要求停止，等候本輪完成事件。");
                } else {
                    c.cancel();
                    label(h, PART, "");
                    label(h, FINAL, "");
                    label(h, STATUS, "Mock｜取消中，不會交付文字。");
                }
                enabled(h, STOP, false);
            }
        }),
        FILE => pick(h),
        DEMO => {
            APP.with_borrow_mut(|a| a.source = Source::Demo);
            label(h, SOURCE, "內建 3.6 秒合成 PCM（無語音）");
            choice(h);
        }
        _ => (),
    }
}
unsafe fn tick(h: HWND) {
    APP.with_borrow_mut(|a| {
        let Some((ctl, rx, t0)) = &a.worker else {
            return;
        };
        loop {
            let msg = match rx.try_recv() {
                Ok(v) => v,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Update::Done(Err("worker_exited")),
            };
            match msg {
                Update::Event(k, v) => match k.as_str() {
                    "READY" => label(
                        h,
                        STATUS,
                        "Mock｜已連線，測試音訊透過本機 WebSocket 傳送中。",
                    ),
                    "INTERIM" | "SEGMENT" if !ctl.cancelled() => {
                        a.saw_interim = true;
                        a.first.get_or_insert(t0.elapsed().as_millis());
                        label(h, PART, &v);
                    }
                    "DELIVER" if !ctl.cancelled() => {
                        label(h, FINAL, &v);
                        a.last = Some(v);
                    }
                    "CANCELLED" | "NO_TEXT" => {
                        label(h, PART, "");
                        label(h, FINAL, "");
                        a.last = None;
                    }
                    _ => (),
                },
                Update::Done(r) => {
                    let cancel = ctl.cancelled();
                    let ms = t0.elapsed().as_millis();
                    if let Err(e) = r {
                        wipe(h);
                        a.last = None;
                        label(h, STATUS, &format!("Mock｜測試失敗：{e}。沒有定稿。"));
                    } else if cancel {
                        wipe(h);
                        a.last = None;
                        label(h, STATUS, "Mock｜已取消，未交付定稿。");
                    } else if a.last.is_some() {
                        label(
                            h,
                            STATUS,
                            "Mock｜同輪定稿已收到。這是腳本結果，不是語音辨識。",
                        );
                    } else {
                        label(h, STATUS, "Mock｜本輪未交付文字。");
                    }
                    let latency = a.first.map(|i| i.to_string()).unwrap_or_else(|| "—".into());
                    label(
                        h,
                        TIME,
                        &format!(
                            "本機流程：首個暫定稿 {latency} ms　／　完成 {ms} ms（非模型延遲）"
                        ),
                    );
                    available(h, false);
                    a.worker = None;
                    break;
                }
            }
        }
    });
    let (smoke, stage, done, has_final, interim, timeout) = APP.with_borrow(|a| {
        (
            a.smoke,
            a.stage,
            a.worker.is_none(),
            a.last.is_some(),
            a.saw_interim,
            a.since.elapsed() > Duration::from_secs(15),
        )
    });
    if !smoke {
        return;
    }
    if timeout {
        PostQuitMessage(2);
        return;
    }
    if stage == 1 && interim && !done {
        command(h, STOP, 0);
    }
    if stage == 1 && done {
        if !has_final || !interim {
            PostQuitMessage(3);
            return;
        }
        APP.with_borrow_mut(|a| a.stage = 2);
        command(h, START, 0);
        command(h, CANCEL, 0);
    } else if stage == 2 && done {
        if has_final {
            PostQuitMessage(4);
            return;
        }
        SendDlgItemMessageW(h, MODE, CB_SETCURSEL, CLOUD as usize, 0);
        command(h, MODE, CBN_SELCHANGE as u16);
        if IsWindowEnabled(GetDlgItem(h, START)) != 0
            || GetWindowTextLengthW(GetDlgItem(h, FINAL)) != 0
        {
            PostQuitMessage(5);
        } else {
            PostQuitMessage(0);
        }
    }
}
unsafe extern "system" fn window(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_CREATE => {
            if controls(h) && SetTimer(h, 1, 40, None) != 0 {
                0
            } else {
                -1
            }
        }
        WM_COMMAND => {
            command(h, (w & 0xffff) as i32, (w >> 16) as u16);
            0
        }
        WM_TIMER => {
            tick(h);
            0
        }
        WM_DESTROY => {
            APP.with_borrow(|a| {
                if let Some((c, _, _)) = &a.worker {
                    c.cancel();
                }
            });
            KillTimer(h, 1);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}
pub fn main_entry() -> ExitCode {
    unsafe {
        let smoke = std::env::args().skip(1).any(|s| s == "--ui-smoke");
        APP.with_borrow_mut(|a| a.smoke = smoke);
        let inst = GetModuleHandleW(null());
        let class = wide("TingziB2LabTestWindow_v2");
        let mut wc: WNDCLASSW = zeroed();
        wc.hInstance = inst;
        wc.lpfnWndProc = Some(window);
        wc.lpszClassName = class.as_ptr();
        wc.hbrBackground = (COLOR_WINDOW as usize + 1) as _;
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        if RegisterClassW(&wc) == 0 {
            return ExitCode::FAILURE;
        }
        let h = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            wide("聽字 B2 Lab · 語音串流測試").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            686,
            535,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if h.is_null() {
            return ExitCode::FAILURE;
        }
        if smoke {
            APP.with_borrow_mut(|a| {
                a.stage = 1;
                a.since = Instant::now();
            });
            command(h, START, 0);
        } else {
            ShowWindow(h, SW_SHOWNORMAL);
        }
        let mut m: MSG = zeroed();
        loop {
            let r = GetMessageW(&mut m, null_mut(), 0, 0);
            if r <= 0 {
                return if r == 0 && m.wParam == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
