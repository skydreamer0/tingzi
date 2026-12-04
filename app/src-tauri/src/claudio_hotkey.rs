//! Claudio's trigger key for Claude dictation: the platform key hook drives the ported state
//! machine in `claudio_trigger`, and its actions start and stop the same Claude recording the
//! app's own shortcut does. Only active while Claude is the engine and a trigger key is chosen;
//! otherwise every key passes untouched.

use crate::claudio_trigger::{Action, Armed, Key, Trigger};
use crate::settings::{Engine, Settings};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};

static TRIGGER: Mutex<Option<Trigger>> = Mutex::new(None);
static DELAY_MS: AtomicU32 = AtomicU32::new(crate::claudio_trigger::DEFAULT_DELAY_MS);
static APP: OnceLock<AppHandle> = OnceLock::new();
static WATCHING: AtomicBool = AtomicBool::new(false);

fn code(key: Key) -> u16 {
    if crate::sys::PLATFORM == "macos" {
        key.mac_code()
    } else {
        key.windows_code()
    }
}

/// Reads the saved choices and applies them. Call at start and whenever they may have changed.
pub(crate) fn configure(app: &AppHandle) {
    // Do not start the global hook, permission prompt or a retry thread for an
    // unavailable provider, even when old settings named Claude and a trigger.
    if !crate::recognise::claude::product_available() {
        *TRIGGER.lock().unwrap_or_else(|p| p.into_inner()) = None;
        return;
    }
    let _ = APP.set(app.clone());
    let prefs = Settings::load();
    if let Some(item) = HINT.get() {
        let _ = item.set_text(hint(&prefs));
    }
    let choice = &prefs.claude_dictation;
    let wanted = (prefs.engine() == Engine::Claude).then_some(choice.trigger_key).flatten();
    DELAY_MS.store(crate::claudio_trigger::clamp_delay(choice.hold_delay_ms), SeqCst);
    {
        let mut current = TRIGGER.lock().unwrap_or_else(|p| p.into_inner());
        let same = current.as_ref().is_some_and(|t| Some(t.key) == wanted && t.mode == choice.trigger_mode);
        if !same {
            // A recording that is running keeps going; it ends through the window or the app's shortcut.
            *current = wanted.map(|key| Trigger::new(key, choice.trigger_mode));
        }
    }
    // The hook is installed the first time a trigger key is in use, and stays for the session.
    // macOS keeps trying every 3 seconds until the accessibility permission is given (Claudio's
    // polling); Windows does not refuse a hook to an ordinary program.
    if wanted.is_some() && !WATCHING.swap(true, SeqCst) && !crate::sys::watch_keys(seen) {
        crate::show(app, crate::Phase::Error, "觸發鍵還不能使用；macOS 請在「隱私權與安全性」的「輔助使用」允許聽字。", "", false);
        // Claudio keeps its warning title until the permission arrives.
        if let Some(tray) = app.tray_by_id(crate::VOICE_TRAY_ID) {
            let _ = tray.set_title(Some("🎙⚠️"));
        }
        let app = app.clone();
        std::thread::spawn(move || {
            while !crate::sys::keys_watched() {
                std::thread::sleep(Duration::from_secs(3));
            }
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || mark(&handle, Mark::Idle));
        });
    }
}

/// The hook's question for each physical key event: swallow it? Runs on the hook's thread and
/// must return quickly, so actions are posted to the main thread.
fn seen(pressed: u16, down: bool) -> bool {
    let mut current = TRIGGER.lock().unwrap_or_else(|p| p.into_inner());
    let Some(trigger) = current.as_mut() else { return false };
    if pressed != code(trigger.key) {
        return false;
    }
    let (swallow, action) = trigger.key(down);
    drop(current);
    let Some(app) = APP.get().cloned() else { return swallow };
    match action {
        Some(Action::StartTimer(timer)) => {
            let delay = Duration::from_millis(u64::from(DELAY_MS.load(SeqCst)));
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let due = TRIGGER.lock().unwrap_or_else(|p| p.into_inner()).as_mut().is_some_and(|t| t.delay_passed(timer));
                    if due {
                        arm(&handle);
                    }
                });
            });
        }
        Some(Action::Arm) => {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || arm(&handle));
        }
        Some(Action::Finish) => {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || finish(&handle));
        }
        None => {}
    }
    swallow
}

/// Claudio `armRecording`: a text field must have the focus, and recording must be able to start
/// (Claudio checks its sign-in here); otherwise the key works as usual.
fn arm(app: &AppHandle) {
    let prefs = Settings::load();
    let ready = prefs.engine() == Engine::Claude
        && crate::sys::focused_field_editable()
        && !crate::busy(app)
        && crate::recognise::claude::problem(crate::recognise::claude::Action::Dictate, &prefs.claude_dictation).is_none();
    let armed = TRIGGER.lock().unwrap_or_else(|p| p.into_inner()).as_mut().map(|t| t.armed(ready));
    let Some(Armed::Recording { .. }) = armed else { return };
    crate::note_trigger(app, "Claude 觸發鍵");
    // The original Space passed to the host before this delayed arm. We cannot prove
    // ownership of that character after a focus/selection change, so leave it untouched.
    if !crate::claude_live::start_round(app, &prefs) {
        ended();
    }
}

/// Claudio `finishRecording`: the key was released (hold) or pressed again (toggle).
fn finish(app: &AppHandle) {
    if let Some(control) = crate::claude_live::control(&app.state::<crate::Session>()) {
        if control.recording() {
            control.toggle();
        }
    }
}

/// The Claude recording is over, however it ended; the key returns to normal.
pub(crate) fn ended() {
    if let Some(trigger) = TRIGGER.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        trigger.ended();
    }
}

/// Claudio's menu bar title: 🎙 idle, ● recording, 🎙⚠️ after an error, 🎙🔑 when the sign-in must
/// be renewed; an error mark returns to idle after 2 seconds. The app's own tray icon stands for
/// 🎙, so idle clears the title. macOS shows the title beside the icon; Windows has none, and its
/// tray tooltip already names the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Idle,
    Recording,
    Warning,
    SignIn,
}

static MARKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn mark(app: &AppHandle, mark: Mark) {
    mark_then(app, mark, Mark::Idle);
}

/// As `mark`, but an error mark returns to `back` instead of idle.
pub(crate) fn mark_then(app: &AppHandle, mark: Mark, back: Mark) {
    if !crate::recognise::claude::product_available() {
        return;
    }
    let title = match mark {
        Mark::Idle => None,
        Mark::Recording => Some("●"),
        Mark::Warning => Some("🎙⚠️"),
        Mark::SignIn => Some("🎙🔑"),
    };
    let shown = MARKS.fetch_add(1, SeqCst) + 1;
    if let Some(tray) = app.tray_by_id(crate::VOICE_TRAY_ID) {
        let _ = tray.set_title(title);
    }
    if matches!(mark, Mark::Warning | Mark::SignIn) {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if MARKS.load(SeqCst) == shown {
                    self::mark(&handle, back);
                }
            });
        });
    }
}

/// The key icon is only for a sign-in that has expired or that the service refused (401/403).
pub(crate) fn error_mark(reason: &str) -> Mark {
    use crate::recognise::auth::AuthProblem;
    if [AuthProblem::Expired, AuthProblem::Rejected].iter().any(|p| p.needs_login() && reason.starts_with(p.message())) {
        Mark::SignIn
    } else {
        Mark::Warning
    }
}

static HINT: OnceLock<tauri::menu::MenuItem<tauri::Wry>> = OnceLock::new();

/// Claudio's first menu line, "Hold Space to dictate", kept up to date with the choices.
pub(crate) fn hint_item(app: &tauri::App) -> tauri::Result<tauri::menu::MenuItem<tauri::Wry>> {
    let item = tauri::menu::MenuItem::with_id(app, "claude-trigger-hint", hint(&Settings::load()), false, None::<&str>)?;
    let _ = HINT.set(item.clone());
    Ok(item)
}

fn hint(prefs: &Settings) -> String {
    if !crate::recognise::claude::product_available() {
        return "Claude 觸發鍵：此版本未開放".into();
    }
    let choice = &prefs.claude_dictation;
    let Some(key) = choice.trigger_key else { return "Claude 觸發鍵：使用錄音快捷鍵".into() };
    let mac = crate::sys::PLATFORM == "macos";
    let name = match key {
        Key::Space => "空白鍵",
        Key::RightOption => if mac { "右 Option" } else { "右 Alt" },
        Key::RightCommand => if mac { "右 Command" } else { "右 Windows 鍵" },
        Key::CapsLock => "Caps Lock",
        Key::F13 => "F13",
        Key::F14 => "F14",
        Key::F15 => "F15",
    };
    match choice.trigger_mode {
        crate::claudio_trigger::Mode::Hold => format!("按住 {name} 以 Claude 口述"),
        crate::claudio_trigger::Mode::Toggle => format!("按一下 {name} 以 Claude 口述"),
    }
}
