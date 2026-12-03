//! Real-machine checks that the app cannot make by itself: `--claudio-check typing [label]` types a
//! fixed run of dictation updates into the field that has the focus and reads the field back after
//! each one; `--claudio-check keys [key] [mode] [seconds]` watches the physical trigger key and
//! reports what the trigger would do, backspacing and restoring the held Space as a recording that
//! typed nothing would; `--claudio-check login` reports which Claude Code sign-in this computer would
//! offer without connecting anywhere. None of those three records or connects.
//! `--claudio-check connect [language]` is the exception and says so in its own output: it opens one
//! real voice-stream connection and closes it again, carrying no audio and no vocabulary, so the one
//! thing it proves is that the service answers this login on the wire.
//!
//! Every check uses the same code the app uses (`live_diff`, `claudio_trigger`, `sys`, `auth`,
//! `claude_transport`). Results go to the console when it is redirected, and to a text file in the
//! app's data folder whose path is printed at the end.

use crate::claudio_trigger::{Action, Armed, Key, Mode, Trigger, DEFAULT_DELAY_MS};
use crate::deliver::{Desk, Desktop, Spot};
use crate::live_diff::{self, Keys, Shown, Typist};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

struct Report {
    lines: Vec<String>,
}

impl Report {
    fn say(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        self.lines.push(line);
    }

    fn save(&mut self, name: &str) {
        let folder = crate::sys::data();
        let file = folder.join(name);
        let written = std::fs::create_dir_all(&folder)
            .and_then(|_| std::fs::File::create(&file))
            .and_then(|mut out| out.write_all((self.lines.join("\r\n") + "\r\n").as_bytes()));
        match written {
            Ok(()) => println!("結果已存到 {}", file.display()),
            Err(error) => println!("結果無法存檔：{error}"),
        }
    }
}

pub fn run(arguments: &[String]) -> i32 {
    match arguments.first().map(String::as_str) {
        Some("typing") => typing(arguments.get(1).map(String::as_str).unwrap_or(""), arguments.get(2).map(String::as_str)),
        Some("keys") => keys(&arguments[1..]),
        Some("login") => login(),
        Some("connect") => connect(arguments.get(1).map(String::as_str).unwrap_or("")),
        _ => {
            println!("用法：--claudio-check typing [說明] [只打進這個程式，例如 notepad.exe] | --claudio-check keys [space|right_option|right_command|caps_lock|f13|f14|f15] [hold|toggle] [秒數] | --claudio-check login | --claudio-check connect [en|zh-TW]");
            2
        }
    }
}

/// One real handshake, so a person can tell whether Claude accepts this computer's sign-in before
/// trying a recording. Prints no token, no account and no folder, and it does not record.
fn connect(language: &str) -> i32 {
    let mut report = Report { lines: Vec::new() };
    report.say(format!("聽字 {} Claude 連線檢查", env!("CARGO_PKG_VERSION")));
    let show = if language.trim().is_empty() { "zh-TW（預設）" } else { language.trim() };
    report.say(format!("語言：{show}（沒有錄音，沒有送出音訊與專業詞彙）"));
    let outcome = crate::recognise::claude::handshake(language);
    let ok = outcome.first().is_some_and(|line| line.starts_with("握手成功"));
    for line in outcome {
        report.say(line);
    }
    report.say("聽字在每次錄音前重新讀取一次登入，不會寫入、更新或刪除它，也不會把它存到別處。");
    report.save("claudio-check-connect.txt");
    i32::from(!ok)
}

/// Reads the Claude Code sign-in this computer would use and says what came of it: which source
/// answered and how long the sign-in is good for. It names no token, no account and no folder, and
/// it neither records nor connects, so it can run wherever the app is installed.
fn login() -> i32 {
    let mut report = Report { lines: Vec::new() };
    report.say(format!("聽字 {} Claude 登入檢查", env!("CARGO_PKG_VERSION")));
    report.say(crate::recognise::auth::checked(SystemTime::now()));
    report.say("聽字在每次錄音前重新讀取一次，不會寫入、更新或刪除這個登入，也不會把它存到別處。");
    report.save("claudio-check-login.txt");
    0
}

/// The keyboard of the field the check started in, as the app's live typing drives it.
struct Field(Desktop);

impl Keys for Field {
    fn here(&mut self) -> bool {
        self.0.still_there()
    }
    fn held(&mut self) -> bool {
        crate::sys::modifier_held()
    }
    fn backspaces(&mut self, count: usize) -> bool {
        crate::sys::press_backspaces(count)
    }
    fn type_text(&mut self, text: &str) -> bool {
        crate::sys::type_text(text)
    }
}

/// What a dictation shows as it goes: interim tails, segments committing, a word revised in the
/// middle, characters made of several code points, and a final that adds punctuation.
fn script() -> Vec<(&'static str, String)> {
    let first = "今天天氣很好".to_owned();
    let segments = |tail: Option<&str>| live_diff::target_of(std::slice::from_ref(&first), tail);
    vec![
        ("暫定稿", live_diff::target_of(&[], Some("今天"))),
        ("暫定稿變長", live_diff::target_of(&[], Some("今天天氣"))),
        ("一段定稿", live_diff::target_of(std::slice::from_ref(&first), None)),
        ("中英相接", segments(Some("hello wrld"))),
        ("改中間的字", segments(Some("hello world"))),
        ("組合字與表情", segments(Some("hello world café 👍🏽"))),
        ("退掉組合表情", segments(Some("hello world café 👍"))),
        ("退掉一整段", segments(None)),
        ("定稿加標點", "今天天氣很好，hello world。".to_owned()),
    ]
}

fn typing(label: &str, only: Option<&str>) -> i32 {
    let mut report = Report { lines: Vec::new() };
    report.say(format!("聽字 {} Claudio 即時輸入實機檢查", env!("CARGO_PKG_VERSION")));
    if !label.is_empty() {
        report.say(format!("說明：{label}"));
    }
    report.say("請在 5 秒內點進要測試的空白文字欄位，之後不要碰鍵盤與滑鼠。");
    for left in (1..=5).rev() {
        println!("{left}…");
        std::thread::sleep(Duration::from_secs(1));
    }
    let spot = Spot::current();
    let program = crate::sys::program(spot.process).unwrap_or_else(|| "（不明）".into());
    report.say(format!("程式：{program}"));
    // An unattended run names the program it means to type into, and types nothing anywhere else.
    if let Some(only) = only {
        if !program.eq_ignore_ascii_case(only) {
            report.say(format!("前景程式不是 {only}，沒有打字。"));
            report.save("claudio-check-typing.txt");
            return 1;
        }
    }
    // Claudio only records into a text field; typing into anything else (a terminal, say) could
    // run commands, and reading it back could copy what is on screen into the result file.
    if !crate::sys::focused_field_editable() {
        report.say("焦點不在文字欄位，沒有打字。請在倒數時點進一個空白的文字欄位再試一次。");
        report.save("claudio-check-typing.txt");
        return 1;
    }
    let before = crate::sys::focused_field_text();
    match &before {
        Some(text) if !text.is_empty() => report.say(format!("欄位原本有文字（{} 字），比對時會保留它", text.chars().count())),
        Some(_) => {}
        None => report.say("這個欄位讀不到內容，只能用眼睛核對；請對照每一步的「應為」"),
    }
    let mut typist = Typist::new(true);
    let mut field = Field(Desktop::here(spot));
    let mut failed = 0;
    for (step, (name, target)) in script().into_iter().enumerate() {
        let started = Instant::now();
        let shown = typist.show(&target, &mut field);
        let took = started.elapsed().as_millis();
        std::thread::sleep(Duration::from_millis(400));
        let read = crate::sys::focused_field_text();
        let expected = before.as_deref().map(|b| format!("{b}{target}"));
        let verdict = match (&shown, &read, &expected) {
            (Shown::Typed, Some(read), Some(expected)) if read.trim_end_matches(['\r', '\n']) == expected => "通過",
            (Shown::Typed, Some(_), Some(_)) => "不符",
            (Shown::Typed, _, _) => "請目視",
            _ => "停止",
        };
        if verdict == "不符" || verdict == "停止" {
            failed += 1;
        }
        report.say(format!("{}. {name}：{verdict}（{shown:?}，{took} ms）", step + 1));
        report.say(format!("   應為：{target}"));
        // Only the part this check typed is written down; the field's own text never is.
        if let Some(read) = read {
            match read.strip_prefix(before.as_deref().unwrap_or("")) {
                Some(typed) => report.say(format!("   讀到：{typed}")),
                None => report.say(format!("   讀到：欄位原有的文字被改動了（共 {} 字，內容不記錄）", read.chars().count())),
            }
        }
        if !matches!(shown, Shown::Typed) {
            report.say("   即時輸入已停止：焦點離開了欄位、按著修飾鍵，或按鍵送不出去。");
            break;
        }
    }
    report.say(if failed == 0 { "結果：沒有發現不符".to_owned() } else { format!("結果：{failed} 步不符") });
    report.save("claudio-check-typing.txt");
    i32::from(failed != 0)
}

fn key_named(name: &str) -> Option<Key> {
    Key::ALL.into_iter().find(|key| serde_json::to_value(key).ok().and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some(name))
}

fn keys(arguments: &[String]) -> i32 {
    let key = arguments.first().map_or(Some(Key::Space), |name| key_named(name));
    let mode = match arguments.get(1).map(String::as_str) {
        None | Some("hold") => Some(Mode::Hold),
        Some("toggle") => Some(Mode::Toggle),
        Some(_) => None,
    };
    let seconds: u64 = arguments.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    let (Some(key), Some(mode)) = (key, mode) else { return run(&[]) };
    let report = Arc::new(Mutex::new(Report { lines: Vec::new() }));
    let say = {
        let report = report.clone();
        move |line: String| report.lock().unwrap_or_else(|p| p.into_inner()).say(line)
    };
    say(format!("聽字 {} Claudio 觸發鍵實機檢查：{key:?}，{mode:?}，{seconds} 秒", env!("CARGO_PKG_VERSION")));
    say("短按、長按、在文字欄位內外按觸發鍵；每個按鍵事件與觸發鍵的決定都會列出。".into());
    let trigger = Arc::new(Mutex::new(Trigger::new(key, mode)));
    let code = if crate::sys::PLATFORM == "macos" { key.mac_code() } else { key.windows_code() };
    let started = Instant::now();
    let at = move || format!("{:>6.2}s", started.elapsed().as_secs_f32());
    // Arming and finishing run off the hook's thread, as the app posts them to its main thread.
    let arm = {
        let (trigger, say) = (trigger.clone(), say.clone());
        move || {
            let editable = crate::sys::focused_field_editable();
            let armed = trigger.lock().unwrap_or_else(|p| p.into_inner()).armed(editable);
            match armed {
                Armed::Recording { erase_space } => {
                    say(format!("{} 開始錄音（文字欄位：是{}）", at(), if erase_space { "，退掉按住空白鍵打出的空格" } else { "" }));
                    if erase_space {
                        crate::sys::press_backspaces(1);
                    }
                    erase_space
                }
                Armed::Passthrough => {
                    say(format!("{} 不錄音，按鍵照常（文字欄位：{}）", at(), if editable { "是" } else { "否" }));
                    false
                }
            }
        }
    };
    let erased = Arc::new(Mutex::new(false));
    let seen = {
        let (trigger, say, erased) = (trigger.clone(), say.clone(), erased.clone());
        move |pressed: u16, down: bool| -> bool {
            if pressed != code {
                return false;
            }
            let (swallow, action) = trigger.lock().unwrap_or_else(|p| p.into_inner()).key(down);
            say(format!("{} {}{}", at(), if down { "按下" } else { "放開" }, if swallow { "（攔下）" } else { "（送出）" }));
            let (trigger, say, erased, arm) = (trigger.clone(), say.clone(), erased.clone(), arm.clone());
            std::thread::spawn(move || match action {
                Some(Action::StartTimer(timer)) => {
                    std::thread::sleep(Duration::from_millis(u64::from(DEFAULT_DELAY_MS)));
                    let due = trigger.lock().unwrap_or_else(|p| p.into_inner()).delay_passed(timer);
                    if due {
                        *erased.lock().unwrap() = arm();
                    }
                }
                Some(Action::Arm) => *erased.lock().unwrap() = arm(),
                Some(Action::Finish) => {
                    // Nothing was dictated, so the held Space is given back as Claudio does.
                    if std::mem::take(&mut *erased.lock().unwrap()) {
                        crate::sys::type_text(" ");
                    }
                    trigger.lock().unwrap_or_else(|p| p.into_inner()).ended();
                    say(format!("{} 結束錄音", at()));
                }
                None => {}
            });
            swallow
        }
    };
    if !crate::sys::watch_keys(seen) {
        say("無法安裝鍵盤掛鉤（macOS 請在「輔助使用」允許聽字）".into());
        report.lock().unwrap_or_else(|p| p.into_inner()).save("claudio-check-keys.txt");
        return 1;
    }
    say(format!("鍵盤掛鉤已安裝：{}", crate::sys::keys_watched()));
    std::thread::sleep(Duration::from_secs(seconds));
    say(format!("{} 檢查結束", at()));
    report.lock().unwrap_or_else(|p| p.into_inner()).save("claudio-check-keys.txt");
    0
}
