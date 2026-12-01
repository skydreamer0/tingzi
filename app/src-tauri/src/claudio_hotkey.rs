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
    let _ = APP.set(app.clone());
    let prefs = Settings::load();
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
        crate::show(app, "error", "觸發鍵還不能使用；macOS 請在「隱私權與安全性」的「輔助使用」允許聽字。", "", false);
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
    let ready = crate::sys::focused_field_editable()
        && !crate::busy(app)
        && crate::recognise::claude::problem(crate::recognise::claude::Action::Dictate, &prefs.claude_dictation).is_none();
    let armed = TRIGGER.lock().unwrap_or_else(|p| p.into_inner()).as_mut().map(|t| t.armed(ready));
    let Some(Armed::Recording { erase_space }) = armed else { return };
    crate::note_trigger(app, "Claude 觸發鍵");
    // The held Space already typed one space; Claudio takes it back before recording.
    if erase_space {
        crate::sys::press_backspaces(1);
    }
    if !crate::claude_live::start_with(app, &prefs, erase_space) {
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
