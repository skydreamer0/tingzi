//! Local, fixed-text field diagnostics. A public executable never reads Claude Code sign-in,
//! contacts the voice service or installs an optional Claudio keyboard hook from here.

use crate::deliver::{Desk, Desktop, Spot};
use crate::live_diff::{self, Keys, Shown, Typist};
use std::io::Write;
use std::time::{Duration, Instant};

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
        Some("keys" | "login" | "connect") => {
            println!("{}", crate::recognise::claude::PRODUCT_UNAVAILABLE);
            2
        }
        _ => {
            println!("用法：--claudio-check typing [說明] [只打進這個程式，例如 notepad.exe]");
            2
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_cli_refuses_credential_network_and_key_hook_commands() {
        for name in ["login", "connect", "keys"] {
            assert_eq!(run(&[name.into(), "en".into()]), 2);
        }
    }
}
