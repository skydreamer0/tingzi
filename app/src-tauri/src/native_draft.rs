//! A user-initiated external-editor handoff, not a transcription client. Only Claude Code
//! touches its microphone/account. Never send a key, submit a prompt, or watch other terminals.
use crate::{show, sys, Session};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub const NO_FILE: &str = "聽字目前無法用 Claude 辨識匯入的 WAV 音檔。";
const LIMIT: usize = 64 * 1024;
const WINDOW: Duration = Duration::from_secs(3 * 60);
const TOKEN: &str = "TINGZI_DRAFT_TICKET";
const PORT: &str = "TINGZI_DRAFT_PORT";
const ROOT: &str = "TINGZI_DRAFT_TEMP";
const SETTINGS: &str =
    r#"{"voice":{"enabled":true,"mode":"hold","autoSubmit":false},"disableAllHooks":true}"#;

fn cli() -> Option<PathBuf> {
    let home = sys::home();
    let path = home.join(".local").join("bin").join("claude.exe");
    (sys::PLATFORM == "windows" && home.is_absolute() && path.is_file()).then_some(path)
}

/// The supported editor callback is not evidence of programmatic voice readiness or finalization.
pub fn problem() -> Option<String> {
    Some("Claude 快捷鍵聽寫尚未可用。".into())
}

fn manual_problem() -> Option<String> {
    if sys::PLATFORM != "windows" {
        return Some("Claude Code 手動聽寫目前只支援 Windows。".into());
    }
    if cli().is_none() {
        return Some("找不到目前 Windows 使用者安裝的 Claude Code。".into());
    }
    // Do not read, export, clear or replace credentials. Non-standard auth contexts are not
    // the ordinary claude.ai account this mode promises to open.
    if [
        "CLAUDE_CONFIG_DIR",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
    {
        return Some(
            "目前程序使用自訂 Claude 帳戶或服務設定；請從一般 Windows 工作階段開啟聽字。".into(),
        );
    }
    None
}

// Keep the separately verified, user-operated bridge for acceptance work. Do not call it
// from the recording shortcut or selector as a substitute for direct dictation.
#[allow(dead_code)]
fn start_manual(app: &AppHandle) {
    if crate::busy(app) {
        return;
    }
    if let Some(reason) = manual_problem() {
        return show(app, "error", reason, "", false);
    }
    let session = app.state::<Session>();
    let run = session.run.fetch_add(1, Ordering::SeqCst) + 1;
    session.working.store(true, Ordering::SeqCst);
    show(
        app,
        "working",
        "請在 Claude Code 按住空白鍵說話，放開後按 Ctrl+G 交回；點浮窗取消。",
        "",
        false,
    );
    let handle = app.clone();
    let deadline = Instant::now() + WINDOW;
    std::thread::spawn(move || {
        let result = exchange(deadline, &|| handle.state::<Session>().run.load(Ordering::SeqCst) != run);
        let ui = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let state = ui.state::<Session>();
            if state.run.load(Ordering::SeqCst) != run {
                return;
            }
            state.working.store(false, Ordering::SeqCst);
            match result {
                // A host draft can contain typing too. Never label it verified speech.
                // Changing to the terminal moved the focus: preview/copy only, no automatic paste.
                Ok(text) => show(
                    &ui,
                    "done",
                    "已從 Claude Code 取回草稿，可編輯後複製。",
                    text,
                    true,
                ),
                Err(why) => show(&ui, "error", why, "", false),
            }
        });
    });
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid draft handoff")
}

fn word32() -> io::Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| invalid())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

// VISUAL/EDITOR are command strings parsed by the host; quote paths with spaces but never
// interpolate a path with shell or environment expansion syntax. A missing safe path fails closed.
fn editor_command(exe: &Path) -> Option<String> {
    let s = exe.to_str()?;
    if !exe.is_absolute()
        || !s.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '\\' | '/' | ':' | ' ' | '.' | '_' | '-' | '(' | ')')
        })
    {
        return None;
    }
    Some(format!(
        "\"{}\" --claude-draft-editor",
        s.replace('\\', "/")
    ))
}

fn auth_shape(raw: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Status {
        logged_in: bool,
        auth_method: String,
    }
    serde_json::from_slice::<Status>(raw).is_ok_and(|v| v.logged_in && v.auth_method == "claude.ai")
}

/// Ask the signed-in CLI, never its credential file; ignore any account-identifying fields.
fn verify_sign_in(host: &Path, cwd: &Path, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    use std::process::Stdio;
    let mut cmd = Command::new(host);
    cmd.args(["auth", "status"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = sys::quiet(&mut cmd)
        .spawn()
        .map_err(|_| "無法檢查 Claude Code 登入。")?;
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut bytes = Vec::new();
                if status.success()
                    && child
                        .stdout
                        .take()
                        .is_some_and(|o| o.take(8193).read_to_end(&mut bytes).is_ok())
                    && bytes.len() <= 8192
                    && auth_shape(&bytes)
                {
                    return Ok(());
                }
                return Err("這個 Windows 帳戶尚未以 claude.ai 登入原生 Claude Code，或目前使用其他服務。未開始錄音。".into());
            }
            Ok(None) if !cancelled() && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(40))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("無法確認 Claude Code 的登入，未開始錄音。".into());
            }
        }
    }
}

fn request_current(deadline: Instant, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        return Err("已取消。".into());
    }
    if Instant::now() >= deadline {
        return Err("草稿交接逾時，沒有送出或改用其他辨識。".into());
    }
    Ok(())
}

fn launch_if_requested<T>(
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    launch: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    request_current(deadline, cancelled)?;
    launch()
}

fn exchange(deadline: Instant, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    request_current(deadline, cancelled)?;
    if let Some(why) = manual_problem() {
        return Err(why);
    }
    let host = cli().ok_or("找不到 Claude Code。")?;
    let exe = std::env::current_exe().map_err(|_| "找不到聽字本身。")?;
    let editor = editor_command(&exe).ok_or("目前安裝路徑無法安全啟動交接。")?;
    let scratch = tempfile::Builder::new()
        .prefix("tingzi-draft-")
        .tempdir()
        .map_err(|_| "無法準備草稿空間。")?;
    let tmp = scratch.path().join("temp");
    std::fs::create_dir(&tmp).map_err(|_| "無法準備草稿空間。")?;
    verify_sign_in(&host, scratch.path(), cancelled)?;
    let settings = scratch.path().join("session.json");
    std::fs::write(&settings, SETTINGS).map_err(|_| "無法準備專用視窗設定。")?;
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "無法建立本機草稿交接。")?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "無法準備本機草稿交接。")?;
    let port = listener
        .local_addr()
        .map_err(|_| "無法建立本機草稿交接。")?
        .port();
    let ticket = word32().map_err(|_| "無法準備一次性交接。")?;
    let mut command = Command::new(host);
    command
        .current_dir(scratch.path())
        .args([
            "--safe-mode",
            "--strict-mcp-config",
            "--no-chrome",
            "--tools",
            "",
            "--settings",
        ])
        .arg(&settings)
        .env("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1")
        .env("EDITOR", &editor)
        .env("VISUAL", &editor)
        .env(TOKEN, &ticket)
        .env(PORT, port.to_string())
        .env(ROOT, &tmp)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .env("TMPDIR", &tmp);
    let mut child = launch_if_requested(deadline, cancelled, || {
        sys::claude_console(&mut command).map_err(|_| "無法開啟 Claude Code 專用視窗。".into())
    })?;
    let result = loop {
        if let Err(reason) = request_current(deadline, cancelled) {
            break Err(reason);
        }
        match listener.accept() {
            Ok((mut stream, peer)) if peer.ip().is_loopback() => {
                if let Ok(text) = receive(&mut stream, &ticket, deadline, cancelled) {
                    if confirm_receipt(deadline, cancelled, |timeout| {
                        stream.set_write_timeout(Some(timeout))?;
                        stream.write_all(b"OK")
                    }).is_ok() {
                        break Ok(text);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Ok(_) => (),
            Err(_) => break Err("草稿交接中斷。".into()),
        }
        match child.try_wait() {
            Ok(Some(_)) => break Err("Claude Code 已關閉，沒有收到草稿。".into()),
            Err(_) => break Err("無法確認專用視窗狀態。".into()),
            _ => (),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // Close only the fresh child we own. Ordinary sessions are never enumerated or killed.
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn confirm_receipt(
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    acknowledge: impl FnOnce(Duration) -> io::Result<()>,
) -> io::Result<()> {
    let timeout = receipt_time_left(deadline, cancelled)?.min(Duration::from_secs(2));
    acknowledge(timeout)?;
    // Do not show a draft if cancellation or expiry overtook the write.
    receipt_time_left(deadline, cancelled)?;
    Ok(())
}

fn receipt_time_left(deadline: Instant, cancelled: &dyn Fn() -> bool) -> io::Result<Duration> {
    if cancelled() {
        return Err(invalid());
    }
    deadline.checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(invalid)
}

fn validate(bytes: Vec<u8>) -> io::Result<String> {
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err(invalid());
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    let text = text.trim_end_matches(['\r', '\n']);
    // Claude may prefix Ctrl+G buffers with a decorated comment containing its last reply.
    // Reject that envelope; never guess which lines to remove or edit global Claude settings.
    if text.starts_with("# \u{2500}\u{2500}\u{2500}") {
        return Err(invalid());
    }
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid());
    }
    Ok(text.to_string())
}

fn receive(
    stream: &mut TcpStream,
    ticket: &str,
    round_deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<String> {
    // Neither a slow frame nor a connection just before expiry extends the round.
    let deadline = round_deadline.min(Instant::now() + Duration::from_secs(2));
    stream.set_nonblocking(false)?;
    let mut read = |mut dest: &mut [u8]| -> io::Result<()> {
        while !dest.is_empty() {
            let left = receipt_time_left(deadline, cancelled)?;
            stream.set_read_timeout(Some(left))?;
            let n = stream.read(dest)?;
            if n == 0 {
                return Err(invalid());
            }
            dest = &mut dest[n..];
        }
        Ok(())
    };
    let mut header = [0u8; 68];
    read(&mut header)?;
    if header[..64] != *ticket.as_bytes() {
        return Err(invalid());
    }
    let size = u32::from_le_bytes(header[64..].try_into().unwrap()) as usize;
    if size == 0 || size > LIMIT {
        return Err(invalid());
    }
    let mut payload = vec![0u8; size];
    read(&mut payload)?;
    receipt_time_left(deadline, cancelled)?;
    validate(payload)
}

pub fn editor(mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let file = PathBuf::from(args.next().ok_or_else(invalid)?);
    if args.next().is_some() {
        return Err(invalid());
    }
    let tmp = PathBuf::from(std::env::var_os(ROOT).ok_or_else(invalid)?);
    let port = std::env::var(PORT)
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p != 0)
        .ok_or_else(invalid)?;
    let token = std::env::var(TOKEN).map_err(|_| invalid())?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let bytes = sys::read_claude_editor_file(&file, &tmp, LIMIT)?;
    let text = validate(bytes)?;
    let timeout = Duration::from_secs(2);
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut stream = TcpStream::connect_timeout(&address.into(), timeout)?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(token.as_bytes())?;
    stream.write_all(&(text.len() as u32).to_le_bytes())?;
    stream.write_all(text.as_bytes())?;
    let mut ack = [0u8; 2];
    stream.read_exact(&mut ack)?;
    if &ack != b"OK" {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_claude_is_unavailable_even_when_the_manual_cli_exists() {
        assert_eq!(problem().as_deref(), Some("Claude 快捷鍵聽寫尚未可用。"));
    }
    #[test]
    fn inactive_or_expired_request_cannot_launch_the_voice_host() {
        let calls = std::cell::Cell::new(0);
        let launch = || { calls.set(calls.get() + 1); Ok(()) };
        assert!(launch_if_requested(Instant::now() + WINDOW, &|| true, launch).is_err());
        assert!(launch_if_requested(Instant::now(), &|| false, launch).is_err());
        assert_eq!(calls.get(), 0);
        assert!(launch_if_requested(Instant::now() + WINDOW, &|| false, launch).is_ok());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn login_requires_claude_ai_and_never_implies_transcription() {
        assert!(auth_shape(
            br#"{"loggedIn":true,"authMethod":"claude.ai","other":"ignored"}"#
        ));
        assert!(!auth_shape(
            br#"{"loggedIn":false,"authMethod":"claude.ai"}"#
        ));
        assert!(!auth_shape(br#"{"loggedIn":true,"authMethod":"api_key"}"#));
        assert!(!auth_shape(b"<html/>"));
    }
    #[test]
    fn receipt_rejects_cancelled_or_expired_round_without_acknowledgement() {
        let called = std::cell::Cell::new(false);
        let ack = |_| { called.set(true); Ok(()) };
        assert!(confirm_receipt(Instant::now() + WINDOW, &|| true, ack).is_err());
        assert!(confirm_receipt(Instant::now(), &|| false, ack).is_err());
        assert!(!called.get());
    }

    #[test]
    fn receipt_requires_a_successful_acknowledgement_and_a_live_round() {
        assert!(confirm_receipt(Instant::now() + WINDOW, &|| false, |_| {
            Err(io::ErrorKind::BrokenPipe.into())
        }).is_err());

        let cancelled = std::cell::Cell::new(false);
        assert!(confirm_receipt(Instant::now() + WINDOW, &|| cancelled.get(), |_| {
            cancelled.set(true);
            Ok(())
        }).is_err());

        assert!(confirm_receipt(Instant::now() + WINDOW, &|| false, |timeout| {
            assert!(timeout <= Duration::from_secs(2) && !timeout.is_zero());
            Ok(())
        }).is_ok());
    }

    #[test]
    fn frame_text_is_bounded_and_preserves_chinese() {
        assert_eq!(
            validate("聽字測試。\n".as_bytes().to_vec()).unwrap(),
            "聽字測試。"
        );
        for invalid in [
            vec![],
            vec![b'x'; LIMIT + 1],
            vec![0xff],
            vec![27, 65],
            vec![b' '],
        ] {
            assert!(validate(invalid).is_err());
        }
    }
    #[test]
    fn rejects_an_external_editors_reference_header_instead_of_returning_old_chat() {
        let header = "# \u{2500}\u{2500}\u{2500} Context \u{2500}\u{2500}\u{2500}\r\n# Previous answer\r\n\r\nCurrent draft";
        assert!(validate(header.as_bytes().to_vec()).is_err());
        assert_eq!(validate(b"# Plain title\nActual draft".to_vec()).unwrap(), "# Plain title\nActual draft");
    }
    #[test]
    fn only_non_submitting_hold_mode_is_configured() {
        let v: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
        assert_eq!(v["voice"]["mode"], "hold");
        assert_eq!(v["voice"]["autoSubmit"], false);
        assert_eq!(v["disableAllHooks"], true);
    }
    #[test]
    fn ready_frame_is_rejected_after_the_round_deadline() {
        let ticket = word32().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(ticket.as_bytes()).unwrap();
        client.write_all(&1_u32.to_le_bytes()).unwrap();
        client.write_all(b"x").unwrap();
        let mut stream = listener.accept().unwrap().0;
        assert!(receive(&mut stream, &ticket, Instant::now(), &|| false).is_err());
    }

    #[test]
    fn wrong_ticket_never_delivers_and_one_use_listener_receives_utf8() {
        let ticket = word32().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for (key, valid) in [("x".repeat(64), false), (ticket.clone(), true)] {
            let mut s =
                TcpStream::connect_timeout(&listener.local_addr().unwrap(), Duration::from_secs(2))
                    .unwrap();
            let data = "臺南".as_bytes();
            let mut bytes = key.into_bytes();
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(data);
            s.write_all(&bytes).unwrap();
            let mut stream = listener.accept().unwrap().0;
            let deadline = Instant::now() + WINDOW;
            let got = receive(&mut stream, &ticket, deadline, &|| false);
            if valid {
                assert_eq!(got.unwrap().as_bytes(), data);
                confirm_receipt(deadline, &|| false, |timeout| {
                    stream.set_write_timeout(Some(timeout))?;
                    stream.write_all(b"OK")
                }).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut ack = [0; 2];
                s.read_exact(&mut ack).unwrap();
                assert_eq!(&ack, b"OK");
            } else {
                assert!(got.is_err())
            }
        }
    }
}
