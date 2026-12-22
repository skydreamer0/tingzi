//! Tingzi voice window: press the shortcut, speak, and the text lands where you were typing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod native_draft;
mod apps;
mod claude_live;
mod claudio_check;
mod claudio_hotkey;
mod claudio_trigger;
mod audio;
mod codex;
mod deliver;
mod dialogs;
mod fetch;
mod history;
mod hotkey;
mod instance;
mod layout;
mod learn;
mod live;
mod live_diff;
mod panel;
mod paths;
mod recognise;
mod record_gesture;
mod refine;
mod replace;
mod report;
#[cfg(any(windows, test))]
mod runtime_identity;
mod secret;
mod settings;
mod streaming_asr;
mod streaming_preview;
mod sys;
mod tidy;
mod update;
mod words;

use deliver::{Desktop, Mode, Outcome, Spot, Typed};
use instance::Request;
use layout::Layout;
use serde::Serialize;
use settings::{Engine, Settings};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

/// Present while a recording or recognition runs; the Windows installer waits for it to go.
/// windows/installer/Tingzi.iss names the same marker.
const BUSY_MARKER: &str = "TingziVoiceBusyV1";

/// Where the voice session is. Every change goes through `announce`; see
/// docs/specs/lifecycle-architecture.md for who owns what in each phase.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    #[default]
    Idle,
    /// The microphone is open for the current round.
    Recording,
    /// The recording has stopped; the round is being recognised, refined or delivered.
    Working,
    /// The round has ended with text that is waiting for the user in the preview:
    /// not inserted, recalled from history, or kept after a refused insertion.
    Done,
    /// The round has ended and nothing waits for the user: the text was inserted, the
    /// user put the preview away, or there was no text. The last text may still be kept
    /// for the paste shortcut. This is standby, the same as `Idle`, for the input method.
    /// The window draws it as `done`, so the page needs no new state name.
    #[serde(rename = "done")]
    Sent,
    /// Online recognition failed and the recording is kept so this computer can try.
    Retry,
    Error,
}

impl Phase {
    /// Whether the session may go from `self` to `next`. Cancelling, failing and
    /// returning to idle are always allowed. A new recording never starts on top of a
    /// round that is still being recognised; a kept recording only follows a round.
    pub(crate) fn may_become(self, next: Phase) -> bool {
        match next {
            Phase::Idle | Phase::Error => true,
            Phase::Recording => self != Phase::Working,
            Phase::Retry => matches!(self, Phase::Recording | Phase::Working | Phase::Retry),
            Phase::Working | Phase::Done => true,
            // Text is only marked sent after a round or once pending text is put away.
            Phase::Sent => matches!(self, Phase::Recording | Phase::Working | Phase::Done | Phase::Sent),
        }
    }

    fn active(self) -> bool {
        matches!(self, Phase::Recording | Phase::Working)
    }

    /// Nothing runs and nothing waits for the user, so the input method may show the standby cue.
    fn standby(self) -> bool {
        matches!(self, Phase::Idle | Phase::Sent)
    }

    fn clears_on_dismiss(self) -> bool {
        matches!(self, Phase::Retry | Phase::Error)
    }

    /// The name the window knows this state by, as it is sent in `Voice`.
    fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Recording => "recording",
            Phase::Working => "working",
            Phase::Done | Phase::Sent => "done",
            Phase::Retry => "retry",
            Phase::Error => "error",
        }
    }

    /// A round that ends with no text has nothing waiting for the user.
    fn settled(self, text: &str) -> Phase {
        if self == Phase::Done && text.is_empty() { Phase::Sent } else { self }
    }
}

/// What the window shows. `state` is idle, recording, working, done, retry or error.
#[derive(Clone, Serialize)]
struct Voice {
    recording_id: u64,
    capturing: bool,
    state: Phase,
    /// The round's text waits for the user because it was not typed in (`Done`). The page
    /// sees `Sent` as `done` too, so this is how it tells the two apart.
    waiting: bool,
    message: String,
    /// The recognised text, kept so the user can edit, copy or paste it.
    text: String,
}

#[derive(Default)]
struct Session {
    capturing: AtomicBool,
    recorder: Mutex<Option<Recording>>,
    claude_live: Mutex<Option<recognise::claude::RoundControl>>,
    streaming: Mutex<Option<Arc<streaming_asr::Requests>>>,
    streaming_preview: Mutex<streaming_preview::Preview>,
    /// Set while a recording's sentences are typed where the user was as they are recognised.
    live: Mutex<Option<Arc<Live>>>,
    /// Goes up whenever work starts or is cancelled; a result from an older run is dropped.
    run: AtomicU64,
    working: AtomicBool,
    importing: Arc<AtomicBool>,
    state: Mutex<Phase>,
    message: Mutex<String>,
    preview: Mutex<String>,
    /// A recording kept after online recognition failed, so this computer can recognise it instead.
    kept: Mutex<Option<(Vec<u8>, RoundChoices)>>,
    draft_shortcut: AtomicBool,
    /// Whether the Zhuyin input method is typing Chinese or English, once it has said so.
    mode: Mutex<&'static str>,
    /// Whether the input method is typing full-width letters and digits.
    full_width: AtomicBool,
    /// When the shortcut went down to start a recording, while it may still be held.
    held_since: Mutex<Option<Instant>>,
    next_script_bound: AtomicBool,
    script_held: AtomicBool,
    // Queued right-Alt taps must not survive a user switching this option off and on.
    right_alt_visit: AtomicU64,
    right_alt_bound: AtomicBool,
    voice_script: Mutex<record_gesture::ScriptOverride<(u32, u64)>>,
    /// The selected text the running recording is a command for, after Ctrl+Alt+E.
    rewrite: Mutex<Option<deliver::Selection>>,
}

impl Session {
    /// The input method's state as the window shows it, or empty before it has said anything.
    fn mode_label(&self) -> String {
        let mode = *self.mode.lock().unwrap();
        match (mode.is_empty(), self.full_width.load(Ordering::SeqCst)) {
            (true, false) => String::new(),
            (true, true) => "全形".into(),
            (false, false) => mode.into(),
            (false, true) => format!("{mode}・全形"),
        }
    }
}

/// Ctrl+Alt+V is taken only while text waits for the user in the preview, so that other programs
/// (and AltGr+V on some keyboards) keep it the rest of the time, also after the text was inserted.
fn wants_draft_keys(state: Phase, text: &str) -> bool {
    state == Phase::Done && !text.is_empty()
}

fn draft_keys() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyV)
}

/// Ctrl+Alt+E rewrites the selected text, when the user turned that on.
fn rewrite_keys() -> Shortcut {
    hotkey::REWRITE.shortcut_unchecked()
}

/// Only release the key if rewriting owned it. The user can assign the same chord to recording.
pub fn rewrite_follows(app: &AppHandle, prefs: &Settings) -> bool {
    app.state::<Keys>().sync_rewrite(prefs.rewrite_selection, |key, on| change_shortcut(app, key, on))
}

fn change_shortcut(app: &AppHandle, key: Shortcut, on: bool) -> bool {
    if on {
        app.global_shortcut().register(key).is_ok()
    } else {
        app.global_shortcut().unregister(key).is_ok()
    }
}

/// Alt+Shift+Z pastes the most recent dictation again, wherever the keyboard is now.
pub(crate) fn extra_shortcuts_follow(app: &AppHandle, prefs: &Settings) -> Result<(), String> {
    if sys::PLATFORM != "windows" { return Ok(()); }
    let session = app.state::<Session>();
    let app_handle = app.clone();
    if prefs.right_alt_tap != session.right_alt_bound.load(Ordering::SeqCst) {
        session.right_alt_visit.fetch_add(1, Ordering::SeqCst);
        if !sys::set_right_alt_tap(prefs.right_alt_tap, move || {
            // The low-level hook never runs UIA or starts a microphone.
            let point = Spot::current();
            let Some(visit) = foreground_visit(point) else { return };
            let session = app_handle.state::<Session>();
            let config = session.right_alt_visit.load(Ordering::SeqCst);
            let run = session.run.load(Ordering::SeqCst);
            let handle = app_handle.clone();
            let _ = app_handle.run_on_main_thread(move || {
                let session = handle.state::<Session>();
                if handle.state::<Keys>().capturing() || session.right_alt_visit.load(Ordering::SeqCst) != config
                    || session.run.load(Ordering::SeqCst) != run || point != Spot::current()
                    || foreground_visit(point) != Some(visit) || !sys::right_alt_target_ready()
                    || point != Spot::current() || foreground_visit(point) != Some(visit)
                {
                    return;
                }
                note_trigger(&handle, "右 Alt 單點錄音");
                session.held_since.lock().unwrap().take();
                toggle_with(&handle, true);
            });
        }) {
            return Err("無法啟用右 Alt 錄音，原錄音鍵仍可使用。".into());
        }
        session.right_alt_bound.store(prefs.right_alt_tap, Ordering::SeqCst);
    }
    let state = &session.next_script_bound;
    let shortcuts = app.global_shortcut();
    let chord = script_keys();
    match (prefs.next_voice_script, state.load(Ordering::SeqCst)) {
        (true, false) => {
            if !sys::watch_foreground() || shortcuts.register(chord).is_err() {
                return Err("語音繁簡快切無法啟用；Ctrl+Shift+F12 可能已被其他程式使用。".into());
            }
            state.store(true, Ordering::SeqCst);
        }
        (false, true) => {
            shortcuts.unregister(chord).map_err(|_| "無法解除繁簡快切快捷鍵。".to_string())?;
            state.store(false, Ordering::SeqCst);
            session.script_held.store(false, Ordering::SeqCst);
            session.voice_script.lock().unwrap().clear();
        }
        _ => {}
    }
    Ok(())
}

fn script_keys() -> Shortcut { hotkey::NEXT_SCRIPT.shortcut_unchecked() }

fn foreground_visit(point: Spot) -> Option<(u32, u64)> {
    if point.window == 0 || point.process == 0 || point.ours() { return None; }
    let visit = sys::foreground_generation();
    (visit != 0 && Spot::current().process == point.process).then_some((point.process, visit))
}

fn switch_voice_script(app: &AppHandle) {
    let point = Spot::current();
    let Some(visit) = foreground_visit(point) else { return };
    let fallback = apps::effective(&Settings::load(), rule_for(Some(point)).as_ref()).simplified;
    if foreground_visit(point) != Some(visit) { return; }
    let next = app.state::<Session>().voice_script.lock().unwrap().toggle(visit, fallback);
    // Keep any active caption/preview alone; display the transient choice in the tray tooltip.
    if let Some(tray) = app.tray_by_id(VOICE_TRAY_ID) {
        let _ = tray.set_tooltip(Some(if next { "聽字：這個程式的下一輪語音用簡體" } else { "聽字：這個程式的下一輪語音用繁體" }));
    }
}

fn last_keys() -> Shortcut {
    Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyZ)
}

/// Tells the window what happened, without changing its shape.
fn announce(app: &AppHandle, state: Phase, message: impl Into<String>, text: impl Into<String>) {
    let (message, text) = (message.into(), text.into());
    let state = state.settled(&text);
    let session = app.state::<Session>();
    if !state.active() {
        change_streaming_preview(app, streaming_preview::Preview::clear);
    }
    if state != Phase::Recording { session.capturing.store(false, Ordering::SeqCst); }
    let before = std::mem::replace(&mut *session.state.lock().unwrap(), state);
    if !before.may_become(state) {
        report::note(format!("錄音狀態從 {before:?} 變成 {state:?}，不在預期的轉換內"));
    }
    let state_changed = before != state;
    if before.active() != state.active() {
        sys::set_busy_marker(BUSY_MARKER, state.active());
    }
    *session.message.lock().unwrap() = message.clone();
    *session.preview.lock().unwrap() = text.clone();
    let wanted = wants_draft_keys(state, &text);
    if wanted != session.draft_shortcut.load(Ordering::SeqCst) {
        let shortcuts = app.global_shortcut();
        let changed = if wanted { shortcuts.register(draft_keys()).is_ok() } else { shortcuts.unregister(draft_keys()).is_ok() };
        if changed {
            session.draft_shortcut.store(wanted, Ordering::SeqCst);
        }
    }
    let _ = app.emit("voice", Voice { recording_id: session.run.load(Ordering::SeqCst), capturing: session.capturing.load(Ordering::SeqCst), state, waiting: state == Phase::Done, message, text });
    if state_changed {
        refresh_tray_tooltip(app);
    }
}

fn change_streaming_preview(app: &AppHandle, change: impl FnOnce(&mut streaming_preview::Preview) -> bool) {
    let resize = {
        let session = app.state::<Session>();
        let mut preview = session.streaming_preview.lock().unwrap();
        let had_text = preview.has_text();
        if !change(&mut preview) {
            return;
        }
        let _ = app.emit("voice-preview", &*preview);
        preview.has_text() && !had_text
    };
    // The first readable words of a dictation may open the slim pill; see layout::show_streaming_preview.
    if resize {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let has_text = handle.state::<Session>().streaming_preview.lock().unwrap().has_text();
            layout::show_streaming_preview(&handle, has_text);
        });
    }
}

/// A recording whose sentences go where the user was typing as soon as each is recognised.
struct Live {
    target: Spot,
    /// The choices for the program being dictated into, which finish each sentence.
    prefs: Settings,
    words: Arc<RoundWords>,
    typing: Mutex<live::Typing>,
    /// Held for as long as a sentence is being typed, so the end of the recording waits for it. Keeps when
    /// the paste keys were last pressed.
    pasted: Mutex<Option<Instant>>,
    /// The recording's sound, to recognise what is left of it if a sentence fails.
    audio: Mutex<Option<audio::SegmentAudio>>,
}

/// A program reads the clipboard a moment after the paste keys, so the clipboard is left alone for half a second.
fn wait_for_paste(pasted: Option<Instant>) {
    if let Some(left) = pasted.and_then(|at| Duration::from_millis(500).checked_sub(at.elapsed())) {
        std::thread::sleep(left);
    }
}

/// Finishes a sentence recognised while recording and types it, with any sentence still waiting before it.
/// Sentences come here one at a time, in order, on the thread that recognises them.
fn type_sentence(live: &Live, heard: &str, end: usize, requests: &streaming_asr::Requests, replaced: &dyn Fn() -> bool) {
    let prepared = correct(&clean(heard, &live.prefs), &live.prefs, live.words.entries());
    let mut pasted = live.pasted.lock().unwrap();
    // A late reply must not advance the recognised sample boundary after fallback.
    let next = requests.commit_live(|| {
        let mut typing = live.typing.lock().unwrap();
        if replaced() || typing.ended() {
            return None;
        }
        typing.add(&prepared, end);
        typing.next()
    }).flatten();
    let Some(next) = next else { return };
    wait_for_paste(*pasted);
    let cancelled = || replaced() || !requests.active();
    match deliver::type_now(&next, &mut Desktop::new(live.target), &cancelled) {
        Typed::Inserted => {
            live.typing.lock().unwrap().note_typed(&next);
            *pasted = Some(Instant::now());
        }
        Typed::Gone => live.typing.lock().unwrap().leave(),
        Typed::Later => {}
    }
}

fn show_sentences(app: &AppHandle, run: u64, queue: &streaming_asr::Queue, live: Option<&Live>) {
    change_streaming_preview(app, |preview| {
        if app.state::<Session>().run.load(Ordering::SeqCst) != run {
            return false;
        }
        // Sentences already typed are in the user's own window; the bar lists only what is still waiting.
        let waiting = live.map(|live| live.typing.lock().unwrap().waiting());
        preview.update(run, |view| {
            view.segments = queue.accepted();
            view.fallback = queue.fell_back();
            match waiting {
                Some(waiting) if waiting.is_empty() => {
                    view.pending = 0;
                    view.sentences.clear();
                }
                Some(waiting) => {
                    view.pending = queue.pending();
                    view.sentences = vec![waiting];
                }
                None => {
                    view.pending = queue.pending();
                    view.sentences = queue.sentences().to_vec();
                }
            }
            true
        })
    });
}

fn segment_listener(app: &AppHandle, run: u64, prefs: Settings, requests: Arc<streaming_asr::Requests>, live: Option<Arc<Live>>) -> audio::SegmentListener {
    let app = app.clone();
    (run, Box::new(move |event, audio| {
        let handle = app.clone();
        let shown = live.clone();
        let publish = move |queue: &streaming_asr::Queue| show_sentences(&handle, run, queue, shown.as_deref());
        if let Some(live) = &live {
            live.audio.lock().unwrap().get_or_insert_with(|| audio.clone());
        }
        match event {
            audio::SegmentEvent::Ready(segment) if segment.recording_id == run => {
                let handle = app.clone();
                let prefs = prefs.clone();
                let audio = audio.clone();
                let live = live.clone();
                let queue = requests.clone();
                requests.submit(segment.sequence, segment.start..segment.end, move |range, abandoned| {
                    let replaced = || handle.state::<Session>().run.load(Ordering::SeqCst) != run;
                    let cancelled = || abandoned() || replaced();
                    let end = range.end;
                    // How long each sentence was and how long it took to come back, to tune where sentences are cut.
                    let length = audio.millis(range.len());
                    let began = Instant::now();
                    let heard = recognise::run(Engine::Codex, &prefs, audio.encode(range)?, &cancelled)?;
                    report::note(format!("逐句辨識：語音 {length} ms，辨識 {} ms，{} 字", began.elapsed().as_millis(), heard.chars().count()));
                    if let Some(live) = live.as_deref().filter(|_| !heard.trim().is_empty() && !cancelled()) {
                        type_sentence(live, &heard, end, &queue, &replaced);
                    }
                    Ok(heard)
                }, publish);
            }
            audio::SegmentEvent::Incomplete => requests.fallback(publish),
            audio::SegmentEvent::Ready(_) => {}
        }
    }))
}

fn cancel_streaming(app: &AppHandle) {
    let session = app.state::<Session>();
    if let Some(requests) = session.streaming.lock().unwrap().take() {
        requests.cancel();
    }
    // Sentences already typed stay where they are; nothing more is typed.
    if let Some(live) = session.live.lock().unwrap().take() {
        live.typing.lock().unwrap().end();
    }
    change_streaming_preview(app, streaming_preview::Preview::clear);
}

/// Announces a change and gives the window the shape that suits it.
/// `expand` opens the editor so text that was not inserted is in front of the user.
fn show(app: &AppHandle, state: Phase, message: impl Into<String>, text: impl Into<String>, _expand: bool) {
    let text = text.into();
    let state = state.settled(&text);
    announce(app, state, message, text);
    layout::shorten(app, state.active());
    let now = layout::current(app);
    match state {
        Phase::Idle | Phase::Sent => { layout::fold(app); return; }
        Phase::Done => layout::reshape(app, Layout::Editor),
        // A dictation keeps the mark lit for as long as it runs.
        Phase::Recording | Phase::Working if now != Layout::Editor => layout::open_for_work(app),
        // The editor rolls up into the short pill first; the window shrinks once that has played.
        Phase::Recording | Phase::Working if layout::shrinking() => {}
        // A problem opens a panel under the mark, until the user deals with it.
        Phase::Error | Phase::Retry => {
            layout::alert(app);
            expire_unseen_alert(app);
        }
        _ if now == Layout::Editor => layout::reshape(app, Layout::Bar),
        _ => {}
    }
}

/// How long a problem stays before it goes by itself: `ALERT_MS` in app.js, which also waits while the pointer is on it.
const ALERT_MS: Duration = Duration::from_millis(4000);

/// Counts the alerts shown; a newer one makes an older one's check stand down.
static ALERT_SHOWN: AtomicU64 = AtomicU64::new(0);

/// A problem the window is not showing, because the window is hidden by the user's choice or was put out of
/// sight, must not keep a recording for a retry nobody can see. The page puts away an alert it shows; this puts
/// away, from Rust, one it does not, so it does not depend on a hidden page's timers. While the window is in
/// sight the check waits, so the alert, and clicking to retry, stay the page's and the user's.
fn expire_unseen_alert(app: &AppHandle) {
    let session = app.state::<Session>();
    let mine = ALERT_SHOWN.fetch_add(1, Ordering::SeqCst) + 1;
    let run = session.run.load(Ordering::SeqCst);
    let phase = *session.state.lock().unwrap();
    check_unseen_alert(app.clone(), mine, run, phase, false);
}

fn check_unseen_alert(app: AppHandle, mine: u64, run: u64, phase: Phase, waited: bool) {
    std::thread::spawn(move || {
        std::thread::sleep(ALERT_MS);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let session = handle.state::<Session>();
            if ALERT_SHOWN.load(Ordering::SeqCst) != mine || !away_still_meant(session.run.load(Ordering::SeqCst), *session.state.lock().unwrap(), Some(run), Some(phase.name())) || recording_or_working(&session) {
                return;
            }
            let in_sight = layout::in_sight(&handle);
            match unseen_alert(in_sight, layout::alert_in_sight(&handle)) {
                AlertCheck::Wait => {
                    // Noted once per alert, so a report shows the page held it rather than that no check ran.
                    if !waited { report::note(format!("第 {run} 輪的提示仍在畫面上，由浮窗收起")); }
                    return check_unseen_alert(handle.clone(), mine, run, phase, true);
                }
                AlertCheck::PutAway { rest } => {
                    let place = if in_sight { "浮窗沒有顯示提示" } else { "浮窗不在畫面上" };
                    report::note(format!("{place}，收起第 {run} 輪的{}提示", if phase == Phase::Retry { "重試" } else { "錯誤" }));
                    put_away(&handle);
                    if rest { layout::rest(&handle); }
                }
            }
        });
    });
}

#[derive(Debug, PartialEq, Eq)]
enum AlertCheck {
    /// The alert is on screen: the page puts it away after its four seconds, or later while the pointer is on it.
    Wait,
    /// Nobody can see the alert. `rest` is false when the window is in sight with another shape, such as the
    /// bar opened from the tray, so the user's window is not moved; the round's state still goes back to idle.
    PutAway { rest: bool },
}

/// Only a window that shows the alert itself keeps a problem past its four seconds. A window that is hidden,
/// or opened in another shape with no alert and so no timer of the page's, does not.
fn unseen_alert(window_in_sight: bool, alert_in_sight: bool) -> AlertCheck {
    if alert_in_sight { AlertCheck::Wait } else { AlertCheck::PutAway { rest: !window_in_sight } }
}

fn text_pending(app: &AppHandle) -> bool {
    !app.state::<Session>().preview.lock().unwrap().is_empty()
}

/// Present a terminal after the engine has released its own round resources.
fn show_voice_terminal(app: &AppHandle, state: Phase, message: String, text: String, expand: bool, inserted: bool) {
    if !inserted {
        show(app, state, message, text, expand);
        return;
    }
    // The page shortens this to fit the small panel and keeps the whole sentence for screen readers.
    let speaks_for_itself = typed_in(&message);
    announce(app, Phase::Sent, if message.is_empty() { "已輸入".to_string() } else { message }, text);
    layout::shorten(app, false);
    // Text that appeared where the user was typing needs no words; text only on the clipboard does.
    if speaks_for_itself || !Settings::load().result_notice { layout::fold(app); } else { layout::notice(app); }
}

/// Whether a finished round's message says no more than that the text was typed in, which the user can see.
fn typed_in(message: &str) -> bool {
    let after = message.strip_prefix('已').map(|rest| rest.strip_prefix("逐句").or_else(|| rest.strip_prefix("即時")).unwrap_or(rest));
    message.is_empty() || (after.is_some_and(|rest| rest.starts_with("插入") || rest.starts_with("輸入"))
        && !["無法確認", "預覽", "取回", "留在"].iter().any(|more| message.contains(more)))
}

/// Dismisses alerts and marks preview text as dealt with, keeping the text for the paste shortcut.
pub(crate) fn put_away(app: &AppHandle) {
    let session = app.state::<Session>();
    let state = *session.state.lock().unwrap();
    if state.clears_on_dismiss() {
        discard_kept(app);
        announce(app, Phase::Idle, "", "");
    } else if state == Phase::Done {
        let (message, text) = (session.message.lock().unwrap().clone(), session.preview.lock().unwrap().clone());
        announce(app, Phase::Sent, message, text);
    }
}

fn idle(app: &AppHandle, message: &str) {
    show(app, Phase::Idle, message, "", false);
}

/// The steps before refinement: Traditional characters, then tidied speech.
fn clean(heard: &str, prefs: &Settings) -> String {
    let traditional = deliver::convert_script(heard.trim(), false);
    if prefs.tidy { tidy::tidy(&traditional) } else { traditional }
}

/// The steps after refinement, so the user's own words, words learned from fixes and replacement rules undo
/// any spelling the model changed; then the script the user chose.
fn correct(text: &str, prefs: &Settings, entries: &[words::Entry]) -> String {
    let corrected = if prefs.use_phrases { words::apply_selected(text, entries) } else { text.to_string() };
    let corrected = if prefs.learn_fixes { learn::apply(&corrected) } else { corrected };
    let replaced = if prefs.use_replacements { replace::apply(&corrected) } else { corrected };
    deliver::convert_script(&replaced, prefs.simplified)
}

/// Complete ordinary or confirmed live dictation with the captured app's rules.
/// Call after cleaning, or after the batch engine's optional refinement. Live drafts and
/// recovery text do not go through this step.
fn finish_voice_text(text: &str, prefs: &Settings, rule: Option<&apps::AppRule>) -> String {
    let words = if prefs.use_phrases { words::selected(rule.and_then(|rule| rule.voice_word_categories.as_deref())) } else { Vec::new() };
    finish_voice_snapshot(text, prefs, rule, &words)
}

fn finish_voice_snapshot(text: &str, prefs: &Settings, rule: Option<&apps::AppRule>, words: &[words::Entry]) -> String {
    apps::finish(&correct(text, prefs, words), rule)
}

/// Tidies cleaned speech into written text with the user's service, when this dictation is refined. `chosen` says
/// Refine is on in the main settings. A failure keeps the text as it was and says why, so the dictation still goes
/// through; the status is None only when Refine is off everywhere, so there is nothing to tell.
/// Blocks; call it on the dictation's own thread.
fn refined(app: &AppHandle, run: u64, cleaned: String, choices: &RoundChoices) -> (String, Option<refine::Status>) {
    let prefs = &choices.prefs;
    let chosen = choices.refine_chosen;
    // Nothing is read from the key store, and nothing is sent, while refinement is off.
    if !prefs.refine {
        return (cleaned, chosen.then_some(refine::Status::OffHere));
    }
    let current_rule = choices.application.read_rule();
    let hint = choices.words.outbound_hint(current_rule.as_ref().ok().and_then(|rule| rule.as_ref()));
    // Separate the capture of a Prompt and data rules from the authorization
    // to send. An opt-out or destination change during speech or before a
    // retry must stop text from leaving, without switching to another service.
    let Ok(rule) = current_rule else { return (cleaned, Some(refine::Status::NotSetUp)); };
    let Ok(now) = Settings::load_for_edit() else { return (cleaned, Some(refine::Status::NotSetUp)); };
    if !apps::permits_text_request(prefs, &now, rule.as_ref(), false) {
        return (cleaned, Some(refine::Status::OffHere));
    }
    if let Some(skipped) = refine::skipped(prefs, chosen, secret::refine_exists(), &cleaned) {
        return (cleaned, Some(skipped));
    }
    if app.state::<Session>().run.load(Ordering::SeqCst) != run {
        return (cleaned, None);
    }
    working(app, run, refine::WORKING);
    let started = std::time::Instant::now();
    match refine::refine_with_hint(&cleaned, &prefs.refine_url, &prefs.refine_model, &refine::Ask::of(prefs), Some(&hint)) {
        // The model may answer in Simplified characters; the user's words are matched in Traditional.
        Ok(text) => (deliver::convert_script(&text, false), Some(refine::Status::Refined(started.elapsed()))),
        Err(failure) => (cleaned, Some(refine::Status::Failed(failure))),
    }
}

/// Queue voice UI work on the same thread as user cancellation, and reject work from
/// a superseded app round at execution time, not only when it was queued.
fn post_voice_round(app: &AppHandle, run: u64, update: impl FnOnce(&AppHandle) + Send + 'static) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if handle.state::<Session>().run.load(Ordering::SeqCst) == run {
            update(&handle);
        }
    });
}

#[derive(Default)]
struct PendingPeak(AtomicU32);

impl PendingPeak {
    fn record(&self, peak: f32) -> bool {
        // Nonnegative float bits sort by loudness. Reserve zero for an empty slot so
        // a genuine silence sample can still wake the UI.
        let peak = if peak.is_finite() && peak > 0.0 { peak.min(1.0) } else { 0.0 };
        let sample = peak.to_bits() + 1;
        self.0.fetch_max(sample, Ordering::Relaxed) == 0
    }

    fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Ordering::Relaxed).saturating_sub(1))
    }
}

/// A stalled UI keeps at most one pending meter callback per recording.
fn recording_meter(app: &AppHandle, run: u64) -> impl Fn(f32) + Send + 'static {
    let app = app.clone();
    let pending = Arc::new(PendingPeak::default());
    move |peak| {
        if pending.record(peak) {
            let slot = Arc::clone(&pending);
            post_voice_round(&app, run, move |app| {
                let peak = slot.take();
                if app.state::<Session>().capturing.load(Ordering::SeqCst) {
                    #[derive(Clone, Serialize)]
                    struct Level { recording_id: u64, peak: f32 }
                    let _ = app.emit("level", Level { recording_id: run, peak });
                }
            });
        }
    }
}

/// A batch recogniser can also leave the working phase without starting a new round.
fn working(app: &AppHandle, run: u64, message: &'static str) {
    post_voice_round(app, run, move |app| {
        if app.state::<Session>().working.load(Ordering::SeqCst) {
            show(app, Phase::Working, message, "", false);
        }
    });
}

/// The user's rule for the program they were typing in; None when there is no such place or no rule for it.
fn rule_for(target: Option<Spot>) -> Option<apps::AppRule> {
    RoundApp::capture(target).read_rule().ok().flatten()
}

enum RoundApp {
    /// An explicit request to transcribe a file, not a foreground app.
    Global,
    Named(String),
    Unknown,
}

impl RoundApp {
    fn capture(target: Option<Spot>) -> Self {
        let Some(spot) = target else { return Self::Global };
        if spot.process == 0 || spot.ours() { return Self::Unknown; }
        apps::program(spot.process).filter(|name| !name.trim().is_empty())
            .map_or(Self::Unknown, Self::Named)
    }

    fn read_rule(&self) -> std::io::Result<Option<apps::AppRule>> {
        match self {
            Self::Global => Ok(None),
            Self::Unknown => Err(std::io::Error::other("dictation's target program was not verified")),
            Self::Named(name) => Ok(apps::find(&apps::editable(&apps::own_file())?, name).cloned()),
        }
    }
}

/// Notes what the user pressed and what that does now, so a report says how each dictation began and ended.
fn note_trigger(app: &AppHandle, source: &str) {
    let session = app.state::<Session>();
    let doing = if let Some(control) = claude_live::control(&session) {
        if control.recording() { "停止錄音" } else { "取消辨識" }
    } else if session.working.load(Ordering::SeqCst) {
        "取消辨識"
    } else if session.recorder.lock().unwrap().is_some() {
        "停止錄音"
    } else if session.kept.lock().unwrap().is_some() {
        "改用本機重試"
    } else {
        "開始錄音"
    };
    report::note(format!("{source}：{doing}"));
}

/// The recogniser's name in the problem report's record.
fn report_engine(engine: Engine) -> &'static str {
    match engine {
        Engine::Claude => "Claude 語音直連",
        Engine::Local => "本機辨識",
        Engine::Codex => "Codex 辨識",
        Engine::Api => "雲端辨識",
    }
}

enum Sound {
    Recording(audio::Recorder),
    Wav(Vec<u8>),
}

const RECOVER_RECORDING: &str = "麥克風斷線，辨識已錄內容・可按「取消」";

impl Sound {
    fn finish(self) -> (Result<Vec<u8>, String>, bool) {
        let capture = match self {
            Self::Wav(wav) => return (Ok(wav), false),
            Self::Recording(recorder) => recorder.finish(),
        };
        let capture = match capture {
            Ok(capture) => capture,
            Err(reason) => return (Err(reason), false),
        };
        let audio::CaptureLevels { captured_ms, kept_ms, peak_dbfs, rms_dbfs, gain_db, speech_detected } = capture.levels;
        let measured = if speech_detected { "語音" } else { "全段" };
        let noise_suppression = if capture.noise_suppression { "開啟" } else { "關閉" };
        report::note(format!("錄音結束，收音 {captured_ms} ms，{measured}峰值 {peak_dbfs} dBFS，均方根 {rms_dbfs} dBFS，裁切後 {kept_ms} ms，增益 +{gain_db} dB，降噪{noise_suppression}"));
        if capture.failed {
            report::note(audio::MICROPHONE_LOST);
        }
        (capture.wav, capture.failed)
    }
}

fn microphone_result(message: String, failed: bool) -> String {
    if failed && !message.starts_with(audio::MICROPHONE_LOST) {
        format!("{}・{message}", audio::MICROPHONE_LOST)
    } else {
        message
    }
}

/// Per-round choices are captured against the original app. Updating settings
/// or changing focus while speech is running does not change delivery policy.
struct RoundChoices {
    prefs: Settings,
    refine_chosen: bool,
    rule: Option<apps::AppRule>,
    words: Arc<RoundWords>,
    application: RoundApp,
}

struct RoundWords {
    profiles: Option<words::WordCategories>,
    category_ids: Option<Vec<String>>,
    chosen: OnceLock<Vec<words::Entry>>,
}

impl RoundWords {
    // Open the old (potentially large) word file only on the recognition
    // worker, not between pressing the recording key and acquiring audio.
    fn entries(&self) -> &[words::Entry] {
        let Some(profiles) = &self.profiles else { return &[]; };
        self.chosen.get_or_init(|| words::selected_at(profiles, self.category_ids.as_deref()))
    }

    fn outbound_hint(&self, current_rule: Option<&apps::AppRule>) -> String {
        let allowed = current_rule.and_then(|rule| rule.voice_word_categories.as_deref());
        let current = words::categories().ok();
        let entries = current.map_or_else(Vec::new, |profiles| words::filter_existing(self.entries(), allowed, &profiles));
        recognise::hint_for_words(&entries)
    }
}

fn round_asr_hint(choices: &RoundChoices, engine: Engine) -> Option<String> {
    (engine == Engine::Api).then(|| match choices.application.read_rule() {
        Ok(rule) => choices.words.outbound_hint(rule.as_ref()),
        Err(_) => recognise::hint_for_words(&[]),
    })
}

impl RoundChoices {
    fn capture(app: &AppHandle, main: &Settings, target: Option<Spot>, rewriting: bool) -> Self {
        let application = RoundApp::capture(target);
        let loaded = application.read_rule();
        let unknown = loaded.is_err();
        let rule = loaded.ok().flatten();
        // Selection rewrite intentionally keeps its existing settings and instructions.
        let mut prefs = if rewriting { main.clone() } else { apps::effective(main, rule.as_ref()) };
        if !rewriting {
            if let Some(token) = target.and_then(|spot| foreground_visit(spot)) {
                prefs.simplified = app.state::<Session>().voice_script.lock().unwrap()
                    .resolve(token, prefs.simplified);
            }
        }
        let sends_hint = prefs.engine() == Engine::Api || prefs.refine || rewriting;
        let category_ids = rule.as_ref().and_then(|rule| rule.voice_word_categories.clone());
        // Snapshot classifications at round start (bounded, separate from the
        // much larger legacy word file). The startup worker selects once.
        let profiles = if !unknown && (prefs.use_phrases || sends_hint) { words::categories().ok() } else { None };
        let vocabulary = RoundWords { profiles, category_ids, chosen: OnceLock::new() };
        Self { prefs, refine_chosen: main.refine, rule, words: Arc::new(vocabulary), application }
    }
}

struct Recording {
    recorder: audio::Recorder,
    engine: Engine,
    deadline: mpsc::Sender<()>,
    choices: RoundChoices,
}

/// Recognises `sound` in the background and delivers the text.
/// `target` is where the user was typing; None shows the text without inserting it.
fn recognise(app: &AppHandle, sound: Sound, engine: Engine, target: Option<Spot>, choices: Option<RoundChoices>) {
    let session = app.state::<Session>();
    let streaming = if matches!(&sound, Sound::Recording(_)) {
        session.streaming.lock().unwrap().clone()
    } else {
        None
    };
    let live = streaming.as_ref().and_then(|_| session.live.lock().unwrap().take());
    // Stopping an active stream keeps its recording ID valid while the tail drains.
    let run = if streaming.is_some() {
        session.run.load(Ordering::SeqCst)
    } else {
        session.run.fetch_add(1, Ordering::SeqCst) + 1
    };
    session.working.store(true, Ordering::SeqCst);
    let rewrite = session.rewrite.lock().unwrap().take();
    let choices = choices.unwrap_or_else(|| RoundChoices::capture(app, &Settings::load(), target, rewrite.is_some()));
    let label = if matches!(&sound, Sound::Recording(recorder) if recorder.failed()) {
        RECOVER_RECORDING
    } else if streaming.is_some() {
        "逐句辨識中・可按「取消」"
    } else {
        recognise::working_label(engine, &choices.prefs)
    };
    show(app, Phase::Working, label, "", false);
    let app = app.clone();
    std::thread::spawn(move || {
        let session = app.state::<Session>();
        let cancelled = || session.run.load(Ordering::SeqCst) != run;
        if cancelled() { return; }
        if let Some(selection) = rewrite {
            return rewrite_with(&app, run, sound, engine, target, selection, choices);
        }
        let prefs = &choices.prefs;
        let rule = choices.rule.as_ref();
        let captured_hint = round_asr_hint(&choices, engine);
        let hint = captured_hint.as_deref();
        let (wav, failed) = sound.finish();
        if failed && wav.is_ok() && label != RECOVER_RECORDING {
            working(&app, run, RECOVER_RECORDING);
        }
        let started = Instant::now();
        let transcript = streaming.map(|requests| {
            let transcript = if wav.is_ok() {
                requests.finish()
            } else {
                requests.cancel();
                streaming_asr::Transcript::FullRecording
            };
            let mut current = session.streaming.lock().unwrap();
            if !cancelled() {
                current.take();
                change_streaming_preview(&app, |preview| preview.clear_recording(run));
            }
            transcript
        });
        if cancelled() {
            return;
        }
        // Sentences typed while recording stand as they are. Waiting for `pasted` lets one that is being typed finish.
        let live = live.filter(|live| {
            let _typed = live.pasted.lock().unwrap();
            let mut typing = live.typing.lock().unwrap();
            typing.end();
            typing.started()
        });
        // Whether the end of the recording could not be recognised after its first sentences were typed.
        let mut missed = false;
        let heard = match (live.as_deref(), wav.as_ref(), transcript) {
            (_, _, Some(streaming_asr::Transcript::Cancelled)) => return,
            (_, Err(reason), _) if failed => Err(reason.clone()),
            (Some(live), _, transcript) => {
                // A sentence failed part-way: only the recording after the last recognised sentence is heard again.
                if transcript == Some(streaming_asr::Transcript::FullRecording) {
                    report::note("逐句辨識中斷，補辨識剩下的錄音");
                    if !failed {
                        working(&app, run, "辨識剩下的錄音・可按「取消」");
                    }
                    let from = live.typing.lock().unwrap().heard_to();
                    let audio = live.audio.lock().unwrap().clone();
                    let rest = audio.ok_or_else(|| "錄音資料損毀".to_string()).and_then(|audio| audio.encode_from(from));
                    match rest.and_then(|rest| rest.map(|rest| recognise::run_with_hint(engine, prefs, rest, hint, &cancelled)).transpose()) {
                        Ok(Some(rest)) if !rest.trim().is_empty() => {
                            live.typing.lock().unwrap().add(&correct(&clean(&rest, &live.prefs), &live.prefs, live.words.entries()), usize::MAX);
                        }
                        Ok(_) => {}
                        Err(reason) => {
                            report::note(format!("{}：剩下的錄音辨識失敗，{reason}", report_engine(engine)));
                            missed = true;
                        }
                    }
                }
                Ok(live.typing.lock().unwrap().text())
            }
            (None, Err(reason), _) => Err(reason.clone()),
            (None, _, Some(streaming_asr::Transcript::Sentences(text))) => Ok(text),
            (None, Ok(wav), transcript) => {
                if !failed && transcript == Some(streaming_asr::Transcript::FullRecording) {
                    working(&app, run, "整段辨識中・可按「取消」");
                }
                recognise::run_with_hint(engine, prefs, wav.clone(), hint, &cancelled)
            }
        };
        if cancelled() {
            return;
        }
        match &heard {
            Ok(heard) => report::note(format!("{}：辨識完成，{} 字，{} ms", report_engine(engine), heard.chars().count(), started.elapsed().as_millis())),
            Err(reason) => report::note(format!("{}：辨識失敗，{reason}", report_engine(engine))),
        }
        // Refinement goes between tidying and the user's own words, so their words win over the model's.
        // What the text would have been without the model is kept with a refined dictation, to compare and get back.
        let (mut refinement, mut before) = (None, None);
        // Text typed sentence by sentence is finished already, each sentence by itself, and is never refined.
        let text = if live.is_some() { heard } else { heard.map(|heard| {
            let cleaned = clean(&heard, prefs);
            let (text, status) = refined(&app, run, cleaned.clone(), &choices);
            if matches!(status, Some(refine::Status::Refined(_))) {
                before = Some(finish_voice_snapshot(&cleaned, prefs, rule, choices.words.entries()));
            }
            if let Some(status) = &status {
                report::note(format!("潤稿結果{}", status.suffix()));
            }
            refinement = status;
            finish_voice_snapshot(&text, prefs, rule, choices.words.entries())
        }) };
        // A request cannot be stopped once sent, so a cancel while refining is honoured when it returns.
        if cancelled() {
            return;
        }
        // An online failure keeps the recording so it can be tried on this computer.
        let can_retry = matches!(engine, Engine::Codex | Engine::Api) && recognise::problem(Engine::Local, &prefs).is_none();
        let mut kept = None;
        let (state, message, text, expand, inserted) = match (text, wav) {
            (Ok(text), _) if !text.is_empty() => {
                // What the window shows when only the first sentences reached the user's window: the rest.
                let mut left = None;
                let outcome = match (target, live.as_deref()) {
                    (Some(spot), Some(live)) => {
                        let typed = live.typing.lock().unwrap().typed().to_string();
                        match text.strip_prefix(typed.as_str()) {
                            Some("") => Outcome::typed(),
                            Some(rest) => {
                                wait_for_paste(*live.pasted.lock().unwrap());
                                let outcome = deliver::deliver(rest, Mode::Insert, &mut Desktop::new(spot), &cancelled);
                                if !outcome.inserted && !typed.is_empty() {
                                    left = Some(rest.to_string());
                                }
                                outcome
                            }
                            None => deliver::deliver(&text, Mode::Copy, &mut Desktop::new(spot), &cancelled),
                        }
                    }
                    (Some(spot), None) => deliver::deliver(&text, prefs.mode(), &mut Desktop::new(spot), &cancelled),
                    (None, _) => deliver::deliver(&text, Mode::Preview, &mut Desktop::new(Spot::default()), &cancelled),
                };
                if outcome.cancelled || cancelled() {
                    return;
                }
                // Typed in full, or copied and still on the clipboard: nothing waits for the user, so the
                // window shows the outcome briefly and goes. Anything else stays open in the preview.
                let fully_inserted = (outcome.inserted || outcome.copied_intact()) && left.is_none() && !missed;
                let program = target.filter(|spot| spot.process != 0).and_then(|spot| apps::program(spot.process)).unwrap_or_else(|| "無".into());
                let mode = if target.is_some() { prefs.mode() } else { Mode::Preview };
                let piecewise = if live.is_some() { "，逐句插入" } else { "" };
                report::note(format!("送出：{mode:?}{piecewise}，程式 {program}，插入 {}，複製 {}，{}", outcome.inserted, outcome.copied, outcome.message));
                let Outcome { message, expand, inserted, .. } = outcome;
                if prefs.keep_history {
                    history::add(&text, before.filter(|before| *before != text), inserted);
                    // The Zhuyin input method notes a word typed over part of it, to learn from.
                    if inserted && prefs.learn_fixes {
                        crate::sys::note_dictation(&text);
                    }
                }
                // Words learned from the user's fixes since the last dictation are mentioned once.
                // Whether the text was refined, and why not, is told after the usual message.
                let message = match refinement {
                    Some(status) => format!("{message}{}", status.suffix()),
                    None => message.to_string(),
                };
                let message = if left.is_some() { format!("前面的句子已插入・其餘{message}") } else { message };
                let message = if missed { format!("{message}・最後一段沒有辨識成功") } else { message };
                let learned = learn::take_fresh();
                let message = if learned.is_empty() { message } else { format!("{message}・已學會「{}」", learned.join("、")) };
                (Phase::Done, message, left.unwrap_or(text), expand, fully_inserted)
            }
            (failed, Ok(wav)) if can_retry => {
                kept = Some(wav);
                let reason = failed.err().unwrap_or_else(|| "線上未回傳文字".into());
                (Phase::Retry, format!("{reason}・點圖示改用本機辨識"), String::new(), false, false)
            }
            (Ok(_), _) => (Phase::Error, "沒有辨識到文字，點圖示重新錄音".to_string(), String::new(), false, false),
            (Err(reason), _) => (Phase::Error, reason, String::new(), false, false),
        };
        post_voice_round(&app, run, move |app| {
            let session = app.state::<Session>();
            if let Some(wav) = kept {
                *session.kept.lock().unwrap() = Some((wav, choices));
            } else {
                deliver::end();
            }
            session.working.store(false, Ordering::SeqCst);
            let message = if inserted { message } else { microphone_result(message, failed) };
            show_voice_terminal(app, state, message, text, expand, inserted);
        });
    });
}

/// The second half of Ctrl+Alt+E: recognises the spoken command, has the service rewrite the selection, and pastes
/// the result over it. A failure leaves the selected text and the clipboard as they were.
fn rewrite_with(app: &AppHandle, run: u64, sound: Sound, engine: Engine, target: Option<Spot>, selection: deliver::Selection, choices: RoundChoices) {
    let session = app.state::<Session>();
    let cancelled = || session.run.load(Ordering::SeqCst) != run;
    let prefs = &choices.prefs;
    let captured_hint = round_asr_hint(&choices, engine);
    let hint = captured_hint.as_deref();
    let (wav, failed) = sound.finish();
    if failed && wav.is_ok() {
        working(app, run, RECOVER_RECORDING);
    }
    let heard = wav.and_then(|wav| recognise::run_with_hint(engine, prefs, wav, hint, &cancelled));
    if cancelled() {
        return;
    }
    let (state, message, text, expand) = match heard {
        Ok(heard) if !heard.trim().is_empty() => {
            let command = clean(&heard, prefs);
            let rule = choices.application.read_rule();
            let current_hint = choices.words.outbound_hint(rule.as_ref().ok().and_then(|rule| rule.as_ref()));
            if rule.is_err() || !Settings::load_for_edit().ok()
                .is_some_and(|latest| apps::permits_text_request(prefs, &latest, None, true)) {
                (Phase::Error, "語音改寫已停用或服務已變更，未送出選取文字".into(), String::new(), false)
            } else {
                if cancelled() { return; }
                working(app, run, "改寫中・可按「取消」");
                match refine::rewrite_with_hint(&selection.text, &command, &prefs.refine_url, &prefs.refine_model, Some(&current_hint)) {
                    _ if cancelled() => return,
                    Ok(rewritten) => {
                        let text = correct(&deliver::convert_script(&rewritten, false), prefs, choices.words.entries());
                        let spot = target.unwrap_or_default();
                        let outcome = deliver::deliver(&text, Mode::Insert, &mut Desktop::new(spot), &cancelled);
                        if outcome.cancelled || cancelled() {
                            return;
                        }
                        if outcome.inserted {
                            deliver::give_back(&text, selection.clipboard.as_deref());
                            (Phase::Done, format!("已照「{command}」改寫選取的文字"), text, false)
                        } else {
                            (Phase::Done, format!("已照「{command}」改寫・{}", outcome.message), text, outcome.expand)
                        }
                    }
                    Err(failure) => {
                        report::note(format!("改寫選取文字失敗：{failure:?}"));
                        (Phase::Error, format!("沒有改寫：{}", failure.sentence()), String::new(), false)
                    }
                }
            }
        }
        Ok(_) => (Phase::Error, "沒有聽到要怎麼改，選取的文字沒有變動".to_string(), String::new(), false),
        Err(reason) => {
            report::note(format!("改寫選取文字：{}辨識失敗，{reason}", report_engine(engine)));
            (Phase::Error, reason, String::new(), false)
        }
    };
    // Back on the UI thread, and only for this round: a cancel or a new round that came in meanwhile keeps
    // its own message and its own delivery target.
    post_voice_round(app, run, move |app| {
        deliver::end();
        app.state::<Session>().working.store(false, Ordering::SeqCst);
        show(app, state, microphone_result(message, failed), text, expand);
    });
}

/// Ctrl+Alt+E: copies the selected text and starts recording the command for it; pressing it again sends.
fn rewrite_key(app: &AppHandle) {
    let session = app.state::<Session>();
    if session.rewrite.lock().unwrap().is_some() {
        if session.recorder.lock().unwrap().is_some() {
            toggle(app);
        }
        return;
    }
    if busy(app) {
        return;
    }
    let prefs = Settings::load();
    if prefs.engine() == Engine::Claude {
        if let Some(reason) = recognise::claude::problem(recognise::claude::Action::Rewrite, &prefs.claude_dictation) {
            return show(app, Phase::Error, reason, "", false);
        }
    }
    if !prefs.rewrite_selection || refine::problem(&prefs.refine_url, &prefs.refine_model, secret::refine_exists()).is_some() {
        return show(app, Phase::Error, "用語音改寫選取的文字，要先在設定的「語音」頁填好 AI 潤稿服務", "", false);
    }
    // The selection belongs to this press: the round and the program in front when it was made. A copy that
    // comes back after another round began, or after the user moved to another window, is dropped, and so is
    // its failure, so neither can start or overwrite a newer round.
    let run = session.run.load(Ordering::SeqCst);
    let spot = Spot::current();
    let app = app.clone();
    std::thread::spawn(move || {
        let stale = move |app: &AppHandle| {
            let session = app.state::<Session>();
            session.run.load(Ordering::SeqCst) != run || session.rewrite.lock().unwrap().is_some() || busy(app)
        };
        let taken = deliver::take_selection(&|| stale(&app));
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let session = handle.state::<Session>();
            if stale(&handle) || Spot::current().window != spot.window {
                report::note("略過過期的改寫選取結果");
                return;
            }
            match taken {
                Some(selection) => {
                    // A recording kept for a retry, and its target, belong to the round before: the command
                    // is recorded afresh and never taken from that recording.
                    discard_kept(&handle);
                    *session.rewrite.lock().unwrap() = Some(selection);
                    toggle(&handle);
                    if session.recorder.lock().unwrap().is_some() {
                        let message = format!("說出要怎麼改，例如「改得客氣一點」，再按一次 {} 送出", hotkey::REWRITE.label());
                        show(&handle, Phase::Recording, message, "", false);
                    } else {
                        session.rewrite.lock().unwrap().take();
                    }
                }
                None => show(&handle, Phase::Error, "請先選取要改寫的文字，再按一次", "", false),
            }
        });
    });
}

/// The mic button and the recording shortcut: start, stop, cancel, or retry on this computer.
fn toggle(app: &AppHandle) { toggle_with(app, false); }

fn toggle_with(app: &AppHandle, from_alt_tap: bool) {
    let session = app.state::<Session>();
    if session.importing.load(Ordering::SeqCst) { return; }
    if let Some(control) = claude_live::control(&session) {
        control.toggle();
        return;
    }
    if session.working.swap(false, Ordering::SeqCst) {
        session.run.fetch_add(1, Ordering::SeqCst);
        cancel_streaming(app);
        session.rewrite.lock().unwrap().take();
        deliver::end();
        idle(app, "已取消");
        return;
    }
    let recording = session.recorder.lock().unwrap().take();
    if let Some(recording) = recording {
        session.capturing.store(false, Ordering::SeqCst);
        recording.recorder.request_stop();
        drop(recording.deadline);
        recognise(app, Sound::Recording(recording.recorder), recording.engine, Some(deliver::target()), Some(recording.choices));
        return;
    }
    let prefs = Settings::load();
    if prefs.engine() == Engine::Claude {
        claude_live::start_round(app, &prefs);
        return;
    }
    let state = *session.state.lock().unwrap();
    if state == Phase::Retry {
        let kept = session.kept.lock().unwrap().take();
        if let Some((wav, choices)) = kept {
            // The retry button took the keyboard; the user can go on typing while the recording is recognised.
            layout::hand_back(app);
            recognise(app, Sound::Wav(wav), Engine::Local, Some(deliver::target()), Some(choices));
            return;
        }
    } else {
        discard_kept(app);
    }
    let spot = deliver::begin();
    let rewriting = session.rewrite.lock().unwrap().is_some();
    let choices = RoundChoices::capture(app, &prefs, Some(spot), rewriting);
    let run = session.run.fetch_add(1, Ordering::SeqCst) + 1;
    let segments: Option<audio::SegmentListener> = if prefs.segment_dictation(rewriting) {
        change_streaming_preview(app, |preview| {
            preview.begin(run);
            true
        });
        let requests = Arc::new(streaming_asr::Requests::default());
        *session.streaming.lock().unwrap() = Some(requests.clone());
        // Each sentence goes straight to where the user is typing when the whole text would be inserted there
        // as it is. Refinement reads the whole text at once, so a refined dictation is still delivered at the end.
        let here = &choices.prefs;
        let live = (spot.window != 0 && here.mode() == Mode::Insert && !here.refine).then(|| {
            Arc::new(Live { target: spot, prefs: here.clone(), words: choices.words.clone(), typing: Mutex::new(live::Typing::new(choices.rule.clone(), here.tidy)), pasted: Mutex::default(), audio: Mutex::default() })
        });
        *session.live.lock().unwrap() = live.clone();
        Some(segment_listener(app, run, prefs.clone(), requests, live))
    } else {
        None
    };
    let meter = recording_meter(app, run);
    let disconnect = app.clone();
    let started = audio::Recorder::start_with_segments(prefs.microphone_name.clone(), prefs.noise_suppression, meter, segments, move || {
        let handle = disconnect.clone();
        let _ = disconnect.run_on_main_thread(move || {
            let session = handle.state::<Session>();
            if session.run.load(Ordering::SeqCst) == run && session.recorder.lock().unwrap().is_some() {
                session.held_since.lock().unwrap().take();
                let _ = handle.emit("microphone", audio::MICROPHONE_LOST);
                toggle(&handle);
            }
        });
    });
    match started {
        Ok(recorder) => {
            session.capturing.store(true, Ordering::SeqCst);
            // The program's name only, never what is in it, so a report says where the dictation was going.
            let program = (spot.process != 0).then(|| apps::program(spot.process)).flatten().unwrap_or_else(|| "無".into());
            report::note(format!("錄音中，{}，目標程式 {program}", report_engine(prefs.engine())));
            let audio::CaptureInfo { name, rate, channels, format } = recorder.info();
            report::note(format!("錄音麥克風 {name:?}，取樣率 {rate} Hz，{channels} 聲道，取樣格式 {format:?}"));
            let notes: Vec<_> = [recorder.substitute().map(str::to_owned), audio::low_rate_note(*rate)]
                .into_iter().flatten().collect();
            for note in &notes {
                report::note(note.clone());
            }
            let deadline = stop_at_limit(app.clone(), run);
            let words = choices.words.clone();
            *session.recorder.lock().unwrap() = Some(Recording { recorder, engine: prefs.engine(), deadline, choices });
            // While the user speaks: the connection to an online service is opened, and words typed
            // to fix earlier dictations are picked up, which needs those dictations to have been kept.
            let ahead = prefs.clone();
            std::thread::spawn(move || {
                words.entries();
                recognise::warm(ahead.engine(), &ahead);
                if ahead.learn_fixes && ahead.keep_history {
                    learn::catch_up();
                }
            });
            show(app, Phase::Recording, if prefs.hold_to_talk && !from_alt_tap { "錄音中，放開快捷鍵送出" } else { "錄音中，再按一次停止" }, "", false);
            // The window keeps this above the timer until the recording ends.
            if !notes.is_empty() {
                let _ = app.emit("microphone", notes.join("・"));
            }
        }
        Err(reason) => {
            cancel_streaming(app);
            report::note(format!("無法開始錄音：{reason}"));
            deliver::end();
            show(app, Phase::Error, reason, "", false);
        }
    }
}

/// The recording shortcut going down or coming up.
/// With hold-to-talk, holding records and releasing sends; a tap shorter than a third of a second
/// latches instead, so the next press stops, as it does without hold-to-talk.
fn record_key(app: &AppHandle, pressed: bool) {
    let session = app.state::<Session>();
    let recording = || session.recorder.lock().unwrap().is_some()
        || claude_live::control(&session).is_some_and(|control| control.recording());
    if pressed {
        let was_recording = recording();
        note_trigger(app, "錄音快捷鍵");
        toggle(app);
        let started = !was_recording && recording();
        *session.held_since.lock().unwrap() = (started && Settings::load().hold_to_talk).then(Instant::now);
    } else if record_gesture::release_stops(session.held_since.lock().unwrap().take(), Instant::now()) && recording() {
        toggle(app);
    }
}

/// The active recording owns this wait. Taking or discarding that recording
/// closes the channel immediately; an already-dispatched deadline still
/// checks the round on the main thread.
fn recording_deadline(delay: Duration, elapsed: impl FnOnce() + Send + 'static) -> mpsc::Sender<()> {
    let (owner, stop) = mpsc::channel();
    std::thread::spawn(move || {
        if matches!(stop.recv_timeout(delay), Err(mpsc::RecvTimeoutError::Timeout)) {
            elapsed();
        }
    });
    owner
}

fn stop_at_limit(app: AppHandle, run: u64) -> mpsc::Sender<()> {
    recording_deadline(Duration::from_secs(audio::LONGEST_SECONDS as u64), move || {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let session = handle.state::<Session>();
            if session.run.load(Ordering::SeqCst) == run && session.recorder.lock().unwrap().is_some() {
                toggle(&handle);
            }
        });
    })
}

/// Releases a recording awaiting retry and its old delivery target before another round starts.
fn discard_kept(app: &AppHandle) {
    let discarded = app.state::<Session>().kept.lock().unwrap().take().is_some();
    if discarded {
        deliver::end();
    }
}

/// Drops whatever is in progress and any kept recording or text.
fn discard(app: &AppHandle) {
    let was_running = release_round(app);
    idle(app, if was_running { "已取消" } else { "" });
}

/// Ends the round in progress and releases what it holds, without changing the window:
/// the microphone, the deadline, streaming requests, live typing and the delivery target.
/// Results that arrive later belong to an older round and are dropped. Returns whether a
/// recording or recognition was running.
fn release_round(app: &AppHandle) -> bool {
    let session = app.state::<Session>();
    if let Some(control) = claude_live::control(&session) {
        control.cancel();
        // Keep the worker's device reservation until its owner has actually stopped.
        // Any already queued preview sees the cancellation before applying.
        session.kept.lock().unwrap().take();
        return true;
    }
    session.run.fetch_add(1, Ordering::SeqCst);
    // Disconnect the capture owner immediately; unlike stop, cancel must not drain its tail.
    let was_recording = session.recorder.lock().unwrap().take().is_some();
    cancel_streaming(app);
    let was_working = session.working.swap(false, Ordering::SeqCst);
    session.kept.lock().unwrap().take();
    session.rewrite.lock().unwrap().take();
    deliver::end();
    was_working || was_recording
}

/// Held from before the file picker until the main thread accepts the prepared WAV.
/// Dropping the worker or an undispatched callback also releases its reservation.
struct ImportPermit(Arc<AtomicBool>);

impl ImportPermit {
    fn acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok()?;
        Some(Self(Arc::clone(flag)))
    }
}

impl Drop for ImportPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn recording_or_working(session: &Session) -> bool {
    session.recorder.lock().unwrap().is_some() || session.working.load(Ordering::SeqCst) || claude_live::control(session).is_some()
}

/// Import preparation also owns the single GUI dictation slot.
pub fn busy(app: &AppHandle) -> bool {
    let session = app.state::<Session>();
    session.importing.load(Ordering::SeqCst) || recording_or_working(&session)
}

/// Recognises a WAV file, asking the user to pick one when none is given. The text is shown, never inserted.
fn import(app: &AppHandle, chosen: Option<std::path::PathBuf>) {
    let session = app.state::<Session>();
    let Some(permit) = ImportPermit::acquire(&session.importing) else { return };
    if recording_or_working(&session) { return; }
    let run = session.run.load(Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        let prefs = Settings::load();
        if prefs.engine() == Engine::Claude {
            if let Some(reason) = recognise::claude::problem(recognise::claude::Action::Wav, &prefs.claude_dictation) {
                // Shown on the UI thread and only if no round started meanwhile, like every other result.
                let reason = reason.to_string();
                return post_voice_round(&app, run, move |app| {
                    let _permit = permit;
                    if !recording_or_working(&app.state::<Session>()) {
                        discard_kept(app);
                        show(app, Phase::Error, reason, "", false);
                    }
                });
            }
        }
        let Some(file) = chosen.or_else(|| dialogs::pick(0, dialogs::Kind::Wav, None)) else { return };
        if app.state::<Session>().run.load(Ordering::SeqCst) != run { return; }
        let local_wav = file.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("wav")) && !file.to_string_lossy().starts_with(r"\\");
        let sound = if !local_wav {
            Err("請選本機的 WAV 音檔".into())
        } else {
            if let Some(going) = recognise::destination(prefs.engine(), &prefs) {
                if !dialogs::confirm(0, &format!("將這個 WAV {going}辨識？")) { return; }
            }
            if app.state::<Session>().run.load(Ordering::SeqCst) != run { return; }
            audio::import_wav(&file, prefs.noise_suppression)
        };
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _permit = permit;
            let session = handle.state::<Session>();
            if session.run.load(Ordering::SeqCst) != run || recording_or_working(&session) { return; }
            discard_kept(&handle);
            match sound {
                Ok(wav) => recognise(&handle, Sound::Wav(wav), prefs.engine(), None, None),
                Err(reason) => show(&handle, Phase::Error, reason, "", false),
            }
        });
    });
}

/// Ctrl+Alt+V: pastes the preview into Codex's message box, and nowhere else.
fn paste_draft(app: &AppHandle) {
    let app = app.clone();
    let run = app.state::<Session>().run.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        let text = app.state::<Session>().preview.lock().unwrap().clone();
        if text.is_empty() {
            return;
        }
        let here = Spot::current();
        let pasted = codex::in_message_box(here.process) && deliver::deliver(&text, Mode::Insert, &mut Desktop::here(here), &|| false).inserted;
        // Report on the UI thread, and only if no round started meanwhile and the text is the same.
        post_voice_round(&app, run, move |app| {
            let session = app.state::<Session>();
            let phase = *session.state.lock().unwrap();
            if busy(app) || !matches!(phase, Phase::Done | Phase::Sent) || *session.preview.lock().unwrap() != text {
                return;
            }
            announce(app, phase, if pasted { "已送出貼上鍵" } else { "請點複製，再到草稿貼上" }, text);
        });
    });
}

/// Alt+Shift+Z: pastes the most recent dictation where the keyboard is now.
fn paste_last(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(latest) = history::load().into_iter().next() else {
            let _ = app.emit("notice", "還沒有辨識紀錄");
            return;
        };
        let pasted = deliver::deliver(&latest.text, Mode::Insert, &mut Desktop::here(Spot::current()), &|| false).inserted;
        let _ = app.emit("notice", if pasted { "已貼上上一則" } else { "上一則已複製，請手動貼上" });
    });
}

fn copy_preview_text(app: &AppHandle) -> bool {
    let text = app.state::<Session>().preview.lock().unwrap().clone();
    let copied = !text.is_empty() && deliver::copy(&text);
    let _ = app.emit("notice", if copied { "已複製文字" } else if text.is_empty() { "目前沒有辨識文字" } else { "剪貼簿忙碌，請再試一次" });
    copied
}

/// Turns the clipboard text into the other script, for the bar's button and the tray menu.
fn convert_clipboard(app: &AppHandle) {
    // Delivery pastes through the clipboard, so it is left alone while a dictation is in progress.
    if busy(app) {
        return;
    }
    let message = match deliver::clipboard_text().and_then(|text| deliver::other_script(&text)) {
        None => "剪貼簿沒有可轉換的文字",
        Some((text, _)) if !deliver::copy(&text) => "剪貼簿忙碌，請再試一次",
        Some((_, true)) => "已轉成簡體",
        Some((_, false)) => "已轉成繁體",
    };
    let _ = app.emit("notice", message);
}

/// Opens the recognised text for editing.
fn edit(app: &AppHandle) {
    if app.state::<Session>().preview.lock().unwrap().is_empty() {
        let _ = app.emit("notice", "目前沒有辨識文字");
        return;
    }
    layout::arrange(app, Layout::Editor);
    if let Some(window) = app.get_webview_window("capsule") {
        let _ = window.set_focus();
        let _ = window.emit("edit-requested", "text");
    }
}

/// Standby for the input method: no round runs and no text, error or retry waits for the
/// user. Inserted text kept only for the paste shortcut is standby; the window's shape is not
/// consulted, so the input method, the window and the tray read the same answer.
fn profile_idle(app: &AppHandle) -> bool {
    let phase = *app.state::<Session>().state.lock().unwrap();
    standby(phase, busy(app))
}

fn standby(state: Phase, busy: bool) -> bool {
    state.standby() && !busy
}

fn profile_cue_allowed(state: Phase, busy: bool, visible: bool) -> bool {
    standby(state, busy) && !visible
}

/// Carries out a request from a second launch or from the Zhuyin text service.
fn serve(app: &AppHandle, request: Request) {
    match request {
        Request::Show => layout::recover(app),
        // TSF on focus only needs the service running. Do not resurrect a hidden idle
        // icon or yesterday's transcript, or change an active dictation's current layout.
        Request::WakeOnly => {}
        Request::ProfileReady => {
            let phase = *app.state::<Session>().state.lock().unwrap();
            let visible = app.get_webview_window("capsule").and_then(|w| w.is_visible().ok()).unwrap_or(true);
            if profile_cue_allowed(phase, busy(app), visible) {
                // Passive native reveal preserves the saved position and focused application.
                // The existing round guard prevents this timer from hiding later dictation.
                layout::profile_ready(app);
            }
        }
        Request::Settings => panel::open(app),
        Request::Edit => edit(app),
        Request::OpenWav(file) => import(app, file),
        Request::Chinese | Request::English | Request::FullWidth | Request::HalfWidth => {
            let session = app.state::<Session>();
            match request {
                Request::Chinese => *session.mode.lock().unwrap() = "中文",
                Request::English => *session.mode.lock().unwrap() = "英數",
                _ => session.full_width.store(request == Request::FullWidth, Ordering::SeqCst),
            }
            let _ = app.emit("mode", session.mode_label());
        }
    }
}

/// Starts one of the tools installed beside the word list.
fn run_tool(app: &AppHandle, name: &str, argument: Option<&str>) {
    let started = paths::tool(name).is_some_and(|tool| sys::quiet(std::process::Command::new(tool).args(argument)).spawn().is_ok());
    if !started {
        let _ = app.emit("notice", "找不到這個工具，請確認完整套件已安裝");
    }
}

#[tauri::command]
fn toggle_recording(app: AppHandle) {
    let session = app.state::<Session>();
    if button_waits(claude_live::control(&session).map(|control| control.recording()), session.working.load(Ordering::SeqCst)) {
        report::note("浮窗按鈕：辨識中，不動作");
        return;
    }
    note_trigger(&app, "浮窗按鈕");
    toggle(&app);
}

/// Whether the window's main button does nothing for now. Its first click stopped the recording; a second one
/// right after must not throw the words away, and may arrive before the page has heard that recognition began.
/// While recognising only the cancel button cancels, or the recording shortcut. `claude` is whether a Claude
/// round, when there is one, is still recording.
fn button_waits(claude: Option<bool>, working: bool) -> bool {
    claude.map_or(working, |recording| !recording)
}

#[tauri::command]
fn set_preview(text: String, session: State<'_, Session>) {
    *session.preview.lock().unwrap() = text;
}

#[tauri::command]
fn copy_preview(app: AppHandle) -> bool {
    copy_preview_text(&app)
}

#[tauri::command]
fn convert_clipboard_script(app: AppHandle) {
    convert_clipboard(&app);
}

#[tauri::command(async)]
fn history_list() -> Vec<history::Item> {
    history::load()
}

/// Brings a past dictation back as the current text, so it can be edited, copied or pasted. `before` asks for
/// the text as it was before the model refined it.
#[tauri::command]
fn history_use(app: AppHandle, index: usize, before: Option<bool>) {
    if busy(&app) {
        return;
    }
    let Some(item) = history::load().into_iter().nth(index) else { return };
    discard_kept(&app);
    match item.before.filter(|_| before == Some(true)) {
        Some(text) => announce(&app, Phase::Done, "從紀錄取回潤稿前的文字・可編輯後複製", text),
        None => announce(&app, Phase::Done, "從紀錄取回・可編輯後複製", item.text),
    }
}

#[tauri::command]
fn history_clear() -> bool {
    crate::sys::forget_dictations();
    history::clear()
}

#[tauri::command]
fn discard_result(app: AppHandle) {
    discard(&app);
}

/// The pointer came to or left the mark of a dictation: opens or closes the panel with the time and cancel.
/// Returns false when the page has to ask again, since the window is being dragged.
#[tauri::command]
fn peek(app: AppHandle, on: bool) -> bool {
    layout::peek(&app, on)
}

#[tauri::command]
fn arrange(app: AppHandle, shape: Layout) {
    if shape == Layout::Docked && !busy(&app) {
        put_away(&app);
    }
    layout::arrange(&app, shape);
}

/// The shape the window returns to once the text is copied or put away. The page names the round, and for an
/// alert also its state, that it means to put away; a request for an older round or state does nothing, so a
/// timer that fires late cannot clear a newer round's recording, target or window. Returns whether it acted.
#[tauri::command]
fn hide_capsule(app: AppHandle, recording_id: Option<u64>, state: Option<String>) -> bool {
    let session = app.state::<Session>();
    let phase = *session.state.lock().unwrap();
    if !away_still_meant(session.run.load(Ordering::SeqCst), phase, recording_id, state.as_deref()) {
        report::note(format!("略過過期的收起要求：第 {recording_id:?} 輪 {state:?}，目前第 {} 輪 {}", session.run.load(Ordering::SeqCst), phase.name()));
        return false;
    }
    // A file picker can reserve the next round while a previous alert is still visible.
    if recording_or_working(&session) {
        return false;
    }
    put_away(&app);
    layout::rest(&app);
    true
}

/// Whether a request to put the window away still concerns the current round, and the state it was made for.
fn away_still_meant(run: u64, phase: Phase, recording_id: Option<u64>, state: Option<&str>) -> bool {
    recording_id.is_none_or(|id| id == run) && state.is_none_or(|state| state == phase.name())
}

/// What the window needs to draw itself when it loads.
#[derive(Serialize)]
struct Facts {
    #[serde(flatten)]
    look: panel::Look,
    layout: Layout,
    side: layout::Side,
    state: Phase,
    recording_id: u64,
    capturing: bool,
    waiting: bool,
    message: String,
    text: String,
    streaming_preview: streaming_preview::Preview,
    mode: String,
    /// "windows" or "macos", so the page can name this system's keys.
    platform: &'static str,
}

#[tauri::command]
fn facts(app: AppHandle, keys: State<'_, Keys>, session: State<'_, Session>) -> Facts {
    let state = *session.state.lock().unwrap();
    Facts {
        look: panel::look(&Settings::load(), keys.label()),
        layout: layout::current(&app),
        side: layout::side(&app),
        state,
        recording_id: session.run.load(Ordering::SeqCst),
        capturing: session.capturing.load(Ordering::SeqCst),
        waiting: state == Phase::Done,
        mode: session.mode_label(),
        platform: sys::PLATFORM,
        message: session.message.lock().unwrap().clone(),
        text: session.preview.lock().unwrap().clone(),
        streaming_preview: session.streaming_preview.lock().unwrap().clone(),
    }
}

/// The recording shortcut in use, so the settings page can change it while the app runs.
pub struct Keys {
    current: Mutex<Option<Shortcut>>,
    label: Mutex<String>,
    bound: AtomicBool,
    capturing: AtomicBool,
    // The event handler must not wait for a lock held across a system registration.
    recording_id: AtomicU32,
    rewrite_bound: AtomicBool,
}

impl Keys {
    fn new() -> Self {
        Self {
            current: Mutex::new(None), label: Mutex::new("停用".into()),
            bound: AtomicBool::new(false), capturing: AtomicBool::new(false),
            recording_id: AtomicU32::new(u32::MAX),
            rewrite_bound: AtomicBool::new(false),
        }
    }

    pub fn label(&self) -> String {
        self.label.lock().unwrap().clone()
    }

    /// False when another program holds the shortcut the user chose.
    pub fn bound(&self) -> bool {
        self.bound.load(Ordering::SeqCst)
    }

    fn owns_recording(&self, key: Shortcut) -> bool {
        !self.capturing() && self.bound() && self.recording_id.load(Ordering::SeqCst) == key.id()
    }

    fn capturing(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
    }

    fn reject_recording_key(&self) {
        self.recording_id.store(u32::MAX, Ordering::SeqCst);
    }

    fn finish_capture(&self, restored: bool) {
        if !restored { self.reject_recording_key(); }
        self.capturing.store(false, Ordering::SeqCst);
    }

    fn resume(&self, app: &AppHandle) -> bool {
        let restored = self.rebind(app, &Settings::load());
        self.finish_capture(restored);
        restored
    }

    /// Lets go of the shortcut while the settings page listens for new keys, so pressing the current ones does not start a recording.
    /// `rebind` takes it back.
    pub fn suspend(&self, app: &AppHandle) -> bool {
        let current = self.current.lock().unwrap();
        if let Some(keys) = current.filter(|_| self.bound()) {
            if !change_shortcut(app, keys, false) { return false; }
            self.bound.store(false, Ordering::SeqCst);
        }
        self.capturing.store(true, Ordering::SeqCst);
        true
    }

    /// Switches to the shortcut in `prefs`. Returns false, keeping the old one, when the system refuses the new one.
    pub fn rebind(&self, app: &AppHandle, prefs: &Settings) -> bool {
        self.bind_recording(shortcut(prefs), prefs.rewrite_selection, |key, on| change_shortcut(app, key, on))
    }

    fn sync_rewrite(&self, enabled: bool, change: impl FnOnce(Shortcut, bool) -> bool) -> bool {
        if enabled == self.rewrite_bound.load(Ordering::SeqCst) { return true; }
        if !change(rewrite_keys(), enabled) { return false; }
        self.rewrite_bound.store(enabled, Ordering::SeqCst);
        true
    }

    fn bind_recording(&self, wanted: Option<(Shortcut, String)>, rewrite: bool, change: impl Fn(Shortcut, bool) -> bool) -> bool {
        let next = wanted.as_ref().map(|(keys, _)| *keys);
        if rewrite && next == Some(rewrite_keys()) { return false; }
        let mut current = self.current.lock().unwrap();
        if *current != next || !self.bound() {
            // Saving or rolling back both settings at once can transfer Ctrl+Alt+E
            // without releasing it to another application between the two uses.
            let old = current.filter(|_| self.bound());
            let take = next == Some(rewrite_keys()) && self.rewrite_bound.load(Ordering::SeqCst);
            let give = old == Some(rewrite_keys()) && rewrite;
            if !take && next.is_some_and(|key| !change(key, true)) { return false; }
            if !give && old.is_some_and(|key| !change(key, false)) {
                if let Some(key) = next.filter(|_| !take) { change(key, false); }
                return false;
            }
            if give || take { self.rewrite_bound.store(give, Ordering::SeqCst); }
            *current = next;
        }
        // u32::MAX is outside the set of modifier/key IDs supported by hotkey.rs.
        self.recording_id.store(next.map_or(u32::MAX, |key| key.id()), Ordering::SeqCst);
        *self.label.lock().unwrap() = wanted.map_or_else(|| "停用".into(), |(_, name)| name);
        self.bound.store(true, Ordering::SeqCst);
        true
    }
}

/// The recording shortcut from the saved preferences; None when the user turned it off.
fn shortcut(prefs: &Settings) -> Option<(Shortcut, String)> {
    let mut keys = prefs.hotkey();
    // A development override keeps this app from fighting the installed voice window for the same keys.
    if let Some(letter) = std::env::var("TINGZI_RECORD_KEY").ok().and_then(|value| value.bytes().next()).filter(u8::is_ascii_alphabetic) {
        let held = keys.modifiers & (hotkey::CONTROL | hotkey::ALT | hotkey::SUPER) != 0;
        keys = hotkey::Hotkey { modifiers: if held { keys.modifiers } else { hotkey::DEFAULT.modifiers }, key: u32::from(letter.to_ascii_uppercase()) };
    }
    Some((keys.shortcut()?, keys.label()))
}

/// Keys the system would accept now, to offer when the chosen ones are taken.
pub fn free_keys(app: &AppHandle, taken: hotkey::Hotkey) -> Option<hotkey::Hotkey> {
    hotkey::suggestion(taken, |keys| {
        let Some(shortcut) = keys.shortcut() else { return false };
        // Keys this app holds already are the current shortcut; offering them would change nothing.
        if app.global_shortcut().is_registered(shortcut) {
            return false;
        }
        let free = app.global_shortcut().register(shortcut).is_ok();
        if free {
            let _ = app.global_shortcut().unregister(shortcut);
        }
        free
    })
}

const VOICE_TRAY_ID: &str = "tingzi-voice";

/// A tray tooltip can be seen when the floating window is hidden. Never copy its
/// message or transcript into this shared surface; it only needs the session category.
fn tray_tooltip(state: Phase) -> String {
    let label = match state {
        Phase::Idle => "待命",
        Phase::Recording => "錄音中",
        Phase::Working => "處理中",
        Phase::Done => "文字已就緒",
        Phase::Sent => "待命",
        Phase::Retry => "等待重試",
        Phase::Error => "需要處理",
    };
    format!("{}｜{label}", sys::TITLE)
}

fn refresh_tray_tooltip(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        // A request can queue behind another transition. Read the current state on dispatch.
        if let Some(tray) = handle.tray_by_id(VOICE_TRAY_ID) {
            let state = *handle.state::<Session>().state.lock().unwrap();
            let _ = tray.set_tooltip(Some(tray_tooltip(state)));
        }
    });
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let item = |id: &str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(
        app,
        &[
            &item("settings", "開啟設定…")?,
            &item("show", "顯示／找回浮窗")?,
            &item("record", "開始／停止錄音")?,
            &item("file", "辨識本機音檔…")?,
            &line()?,
            &item("edit", "編輯辨識文字…")?,
            &item("history", "最近的辨識紀錄…")?,
            &item("copy", "複製辨識文字")?,
            &item("convert", "剪貼簿文字簡繁互轉")?,
            &line()?,
            &item("report", "回報問題…")?,
        ],
    )?;
    // Only an available provider needs an extra shortcut hint. The settings page
    // explains unavailability without adding a dead row above common actions.
    if recognise::claude::product_available() {
        menu.prepend_items(&[&claudio_hotkey::hint_item(app)?, &line()?])?;
    }
    // The Zhuyin input method and its learning tool are part of the Windows package only.
    if cfg!(windows) {
        menu.append_items(&[
            &line()?,
            &item("zhuyin", "切換到注音輸入法")?,
            &item("learn-on", "啟用本機學習")?,
            &item("learn-off", "關閉本機學習")?,
        ])?;
    }
    menu.append_items(&[&line()?, &item("dock", "收合成圖示")?, &item("quit", "結束聽字")?])?;
    // A click on a menu bar icon opens its menu on macOS; on Windows it opens the settings.
    let menu_on_click = cfg!(target_os = "macos");
    let current = *app.state::<Session>().state.lock().unwrap();
    let mut tray = TrayIconBuilder::with_id(VOICE_TRAY_ID)
        .tooltip(tray_tooltip(current))
        .menu(&menu)
        .show_menu_on_left_click(menu_on_click)
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                if !menu_on_click {
                    panel::open(tray.app_handle());
                }
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "settings" => panel::open(app),
            "show" => layout::recover(app),
            "record" => {
                note_trigger(app, "系統匣選單");
                toggle(app)
            }
            "file" => import(app, None),
            "edit" => edit(app),
            "history" => {
                layout::arrange(app, Layout::Editor);
                if let Some(window) = app.get_webview_window("capsule") {
                    let _ = window.set_focus();
                    let _ = window.emit("edit-requested", "history");
                }
            }
            "copy" => {
                copy_preview_text(app);
            }
            "convert" => convert_clipboard(app),
            "report" => panel::ask_report(app),
            // Without an argument the tool also adds Tingzi to this user's keyboards first, in case it is not there yet.
            "zhuyin" => run_tool(app, "TingziKeyboard.exe", None),
            "learn-on" => run_tool(app, "TingziLearning.exe", Some("on")),
            "learn-off" => run_tool(app, "TingziLearning.exe", Some("off")),
            "dock" => layout::arrange(app, Layout::Docked),
            // Quitting ends a running round first, so its resources go back the usual way.
            "quit" => {
                release_round(app);
                app.exit(0);
            }
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// `Tingzi --transcribe a.wav [b.wav ...]` checks recognition without the window.
/// `--local`, `--codex` or `--api` before the files picks the recogniser; otherwise it is Codex, as before.
fn transcribe_files(arguments: &[String]) -> i32 {
    let prefs = Settings::load();
    let (engine, files) = match arguments.first().map(String::as_str) {
        Some("--claude") => {
            if let Some(reason) = recognise::claude::problem(recognise::claude::Action::Wav, &prefs.claude_dictation) {
                eprintln!("{reason}");
                return 2;
            }
            (Engine::Claude, &arguments[1..])
        }
        Some("--local") => (Engine::Local, &arguments[1..]),
        Some("--api") => (Engine::Api, &arguments[1..]),
        Some("--codex") => (Engine::Codex, &arguments[1..]),
        _ => (Engine::Codex, arguments),
    };
    for file in files {
        let started = std::time::Instant::now();
        let sound = audio::import_wav(std::path::Path::new(file), prefs.noise_suppression);
        let heard = sound.and_then(|wav| recognise::run(engine, &prefs, wav, &|| false));
        match heard {
            Ok(text) => println!("{}", deliver::convert_script(&text, false)),
            Err(reason) => {
                eprintln!("{reason}");
                return 1;
            }
        }
        eprintln!("{} ms", started.elapsed().as_millis());
    }
    0
}

/// `Tingzi --refine "文字"` tidies the text with the saved refinement service and prints it, without the window.
/// It is for trying the service, so it runs whether or not Refine is on, and sends short text too.
fn refine_text(text: &str) -> i32 {
    let prefs = Settings::load();
    if let Some(problem) = refine::problem(&prefs.refine_url, &prefs.refine_model, secret::refine_exists()) {
        eprintln!("{problem}");
        return 1;
    }
    let started = std::time::Instant::now();
    match refine::refine(text, &prefs.refine_url, &prefs.refine_model, &refine::Ask::of(&prefs)) {
        Ok(refined) => println!("{}", deliver::convert_script(&refined, false)),
        Err(failure) => {
            eprintln!("{}", failure.sentence());
            return 1;
        }
    }
    eprintln!("{} ms", started.elapsed().as_millis());
    0
}

fn main() {
    // The editor callback never starts a second floating window or forwards a file via general IPC.
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--claude-draft-editor")) {
        if !recognise::claude::product_available() {
            eprintln!("{}", recognise::claude::PRODUCT_UNAVAILABLE);
            std::process::exit(2);
        }
        std::process::exit(if native_draft::editor(args).is_ok() { 0 } else { 2 });
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.len() >= 2 && arguments[0] == "--transcribe" {
        std::process::exit(transcribe_files(&arguments[1..]));
    }
    if arguments.first().map(String::as_str) == Some("--claudio-check") {
        std::process::exit(claudio_check::run(&arguments[1..]));
    }
    if arguments.len() >= 2 && arguments[0] == "--refine" {
        std::process::exit(refine_text(&arguments[1..].join(" ")));
    }
    let Some(asked) = instance::parse(&arguments) else { std::process::exit(2) };
    report::note_crashes();
    // A second launch hands its request to the copy already running, then leaves.
    match instance::first() {
        Ok(true) => {}
        Ok(false) => std::process::exit(if instance::forward(&asked.unwrap_or(Request::Show)) { 0 } else { 4 }),
        Err(e) => { eprintln!("無法建立聽字單一執行個體：{e}"); std::process::exit(4); }
    }

    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, keys, event| {
                    let pressed = event.state() == ShortcutState::Pressed;
                    if pressed && app.state::<Keys>().capturing() { return; }
                    if *keys == script_keys() && app.state::<Session>().next_script_bound.load(Ordering::SeqCst) {
                        let session = app.state::<Session>();
                        if pressed {
                            // Auto-repeat must not flip repeatedly while the chord is held.
                            if !session.script_held.swap(true, Ordering::SeqCst) { switch_voice_script(app); }
                        } else {
                            session.script_held.store(false, Ordering::SeqCst);
                        }
                    } else if *keys == rewrite_keys() && app.state::<Keys>().rewrite_bound.load(Ordering::SeqCst) {
                        if pressed {
                            rewrite_key(app);
                        }
                    } else if *keys == draft_keys() || *keys == last_keys() {
                        if pressed && *keys == draft_keys() {
                            paste_draft(app);
                        } else if pressed {
                            paste_last(app);
                        }
                    } else if app.state::<Keys>().owns_recording(*keys) {
                        record_key(app, pressed);
                    }
                })
                .build(),
        )
        .manage(Session::default())
        .manage(Keys::new())
        .manage(panel::MicTest::default())
        .manage(fetch::Fetching::default())
        .manage(layout::start())
        .invoke_handler(tauri::generate_handler![
            toggle_recording,
            set_preview,
            copy_preview,
            discard_result,
            history_list,
            history_use,
            history_clear,
            convert_clipboard_script,
            arrange,
            hide_capsule,
            peek,
            facts,
            panel::open_settings,
            panel::take_welcome,
            panel::take_report,
            panel::report_build,
            panel::report_send,
            panel::report_copy,
            panel::report_save,
            panel::close_settings,
            panel::capture_shortcut,
            panel::load_settings,
            panel::choose_engine,
            panel::save_claude_dictation,
            panel::save_settings,
            panel::output_script,
            panel::set_api_key,
            panel::clear_api_key,
            panel::set_refine_key,
            panel::clear_refine_key,
            panel::refine_test,
            panel::test_microphone,
            panel::learning_state,
            panel::set_learning,
            panel::learning_data,
            panel::learning_clear_v1,
            panel::words_load,
            panel::words_save,
            panel::word_categories_load,
            panel::word_categories_save,
            panel::word_readings,
            panel::words_import,
            panel::words_export,
            panel::replacements_load,
            panel::replacements_save,
            panel::replacements_import,
            panel::replacements_export,
            panel::app_rules_load,
            panel::app_rules_save,
            panel::running_programs,
            panel::learned_words,
            panel::forget_learned_word,
            panel::open_target,
            panel::voice_learned,
            panel::forget_voice_learned,
            fetch::local_state,
            fetch::local_fetch,
            fetch::local_fetch_cancel,
            fetch::local_delete,
            update::update_state,
            update::update_check,
            update::update_install
        ])
        .on_window_event(|window, event| {
            if let (WindowEvent::Destroyed, "settings") = (event, window.label()) {
                window.state::<panel::MicTest>().stop();
                // Closed while it listened for new keys: the page never got to give the shortcut back.
                // Does nothing when the shortcut is already held.
                if !window.state::<Keys>().resume(window.app_handle()) {
                    report::note("關閉設定後無法恢復錄音快捷鍵");
                }
            }
            // A minimised window is parked far off screen; that is not a place the user chose.
            if let (WindowEvent::Moved(to), "capsule") = (event, window.label()) {
                if window.is_minimized().unwrap_or(false) || layout::parked(*to) {
                    return;
                }
                layout::moved(window.app_handle(), *to);
            }
        })
        .setup(move |app| {
            report::note(format!("聽字 {} 啟動，{}", env!("CARGO_PKG_VERSION"), sys::system_version()));
            sys::prepare(app);
            deliver::watch(app.get_webview_window("capsule").map_or(0, |window| sys::window_id(&window)));
            layout::keep(app.handle().clone());
            layout::rest(app.handle());
            *app.state::<Session>().state.lock().unwrap() = Phase::Idle;
            // Another program may already hold the shortcut; the mic button still works.
            if !app.state::<Keys>().rebind(app.handle(), &Settings::load()) {
                report::note("錄音快捷鍵被其他程式占用");
                show(app.handle(), Phase::Error, "錄音快捷鍵被其他程式占用，請點圖示錄音或到設定更換", "", false);
            }
            // Another program may hold this one; pasting the last dictation is then only in the window.
            let _ = app.global_shortcut().register(last_keys());
            rewrite_follows(app.handle(), &Settings::load());
            claudio_hotkey::configure(app.handle());
            build_tray(app)?;
            if let Err(problem) = extra_shortcuts_follow(app.handle(), &Settings::load()) {
                report::note(problem);
            }
            if let Ok(rules) = apps::editable(&apps::own_file()) {
                if apps::sync_english_lock(&rules).is_err() {
                    report::note("無法套用依程式的注音英文鎖定");
                }
            }
            panel::follow_upgrade();
            panel::welcome_first_run(app.handle());
            update::start(app.handle());
            let handle = app.handle().clone();
            let ipc_ready = instance::listen(move |request| {
                let app = handle.clone();
                let _ = handle.run_on_main_thread(move || serve(&app, request));
            });
            if !ipc_ready {
                report::note("無法啟動聽字的本機訊號接收");
            }
            if let Some(request) = asked {
                serve(app.handle(), request);
            }
            #[cfg(windows)]
            if ipc_ready { runtime_identity::after_startup(); }
            // Reads the word list now so the first dictation does not wait for it.
            std::thread::spawn(|| {
                recognise::reclaim_old_local_audio();
                words::apply("預先載入");
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the voice window could not start")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                release_round(app);
                recognise::close_local_jobs();
            }
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_second_click_after_stopping_never_cancels_the_recognition() {
        assert!(!button_waits(None, false)); // Idle, recording or a retry: the click does its work.
        assert!(button_waits(None, true));
        assert!(!button_waits(Some(true), false));
        assert!(button_waits(Some(false), false));
    }

    #[test]
    fn only_text_the_user_can_see_being_typed_finishes_without_words() {
        for message in ["", "已輸入文字", "已逐句插入文字", "已即時輸入文字", "已插入並複製文字"] {
            assert!(typed_in(message), "{message}");
        }
        for message in ["已複製文字・可手動貼上", "已插入・剪貼簿忙碌，結果可取回", "已插入・剪貼簿已變更，結果保留預覽", "已送出貼上鍵", "無法確認已完整輸入", "辨識完成"] {
            assert!(!typed_in(message), "{message}");
        }
    }

    #[test]
    fn the_draft_shortcut_is_held_only_while_text_waits() {
        use super::{wants_draft_keys, Phase};
        assert!(wants_draft_keys(Phase::Done, "草稿"));
        assert!(!wants_draft_keys(Phase::Done, ""));
        for phase in [Phase::Idle, Phase::Recording, Phase::Working, Phase::Sent, Phase::Retry, Phase::Error] {
            assert!(!wants_draft_keys(phase, "草稿"), "{phase:?}");
        }
    }

    #[test]
    fn disabling_rewrite_leaves_an_assigned_recording_key_in_place() {
        let keys = Keys::new();
        let chord = rewrite_keys();
        let held = std::cell::Cell::new(false);
        let change = |key, on| {
            assert_eq!(key, chord);
            held.replace(on) != on
        };
        assert!(keys.bind_recording(Some((chord, hotkey::REWRITE.label())), false, change));
        assert!(keys.sync_rewrite(false, change));
        assert!(held.get(), "Ctrl+Alt+E is the recording key");
        assert!(keys.owns_recording(chord));
        assert!(!keys.rewrite_bound.load(Ordering::SeqCst));
        assert!(keys.bind_recording(None, false, change));
        assert!(!held.get());
    }

    #[test]
    fn recording_and_rewrite_transfer_the_key_in_place_and_can_roll_back() {
        let keys = Keys::new();
        let record = || Some((rewrite_keys(), hotkey::REWRITE.label()));
        assert!(keys.sync_rewrite(true, |key, on| key == rewrite_keys() && on));
        let unchanged = |_, _| panic!("the chord should stay registered");
        assert!(!keys.bind_recording(record(), true, unchanged));
        assert!(keys.bind_recording(record(), false, unchanged));
        assert!(keys.sync_rewrite(false, unchanged));
        assert!(keys.owns_recording(rewrite_keys()));
        assert!(!keys.rewrite_bound.load(Ordering::SeqCst));
        assert!(keys.bind_recording(None, true, unchanged));
        assert!(!keys.owns_recording(rewrite_keys()));
        assert!(keys.sync_rewrite(true, unchanged));
        assert!(keys.rewrite_bound.load(Ordering::SeqCst));
        assert!(!keys.sync_rewrite(false, |_, _| false));
        assert!(keys.rewrite_bound.load(Ordering::SeqCst));
        assert!(keys.sync_rewrite(false, |key, on| key == rewrite_keys() && !on));
    }

    #[test]
    fn an_occupied_rewrite_chord_keeps_the_previous_recording_key() {
        let keys = Keys::new();
        let old = hotkey::DEFAULT;
        assert!(keys.bind_recording(Some((old.shortcut_unchecked(), old.label())), false, |_, on| on));
        assert!(!keys.bind_recording(Some((rewrite_keys(), hotkey::REWRITE.label())), false, |_, _| false));
        assert!(!keys.sync_rewrite(true, |_, _| false));
        assert_eq!(keys.label(), old.label());
        assert!(keys.bound());
        assert!(!keys.rewrite_bound.load(Ordering::SeqCst));
        // A refusal to release the previous key also leaves it as the only recording key.
        let held = std::cell::Cell::new(false);
        assert!(!keys.bind_recording(Some((rewrite_keys(), hotkey::REWRITE.label())), false, |key, on| {
            if key != rewrite_keys() { return false; }
            held.replace(on) != on
        }));
        assert!(!held.get());
        assert_eq!(keys.label(), old.label());
    }

    #[test]
    fn failed_unregistration_cannot_route_a_stray_shortcut_to_the_microphone() {
        let keys = Keys::new();
        let old = hotkey::DEFAULT.shortcut_unchecked();
        let other = rewrite_keys();
        assert!(keys.bind_recording(Some((old, hotkey::DEFAULT.label())), false, |_, on| on));
        // Registering E succeeds, but releasing the old key and rolling back E both fail.
        assert!(!keys.bind_recording(Some((other, hotkey::REWRITE.label())), false, |_, on| on));
        assert!(keys.owns_recording(old));
        assert!(!keys.owns_recording(other));
        assert!(!keys.owns_recording(script_keys()));
        assert!(keys.bind_recording(None, false, |_, _| true));
        assert!(!keys.owns_recording(old));
        assert!(!keys.owns_recording(other));
    }

    #[test]
    fn saving_another_option_during_key_capture_cannot_start_a_recording() {
        let keys = Keys::new();
        let chord = hotkey::DEFAULT.shortcut_unchecked();
        keys.capturing.store(true, Ordering::SeqCst);
        assert!(keys.bind_recording(Some((chord, hotkey::DEFAULT.label())), false, |_, on| on));
        assert!(!keys.owns_recording(chord));
        keys.finish_capture(true);
        assert!(keys.owns_recording(chord));
        keys.finish_capture(false);
        assert!(!keys.owns_recording(chord));
        assert!(keys.bind_recording(Some((chord, hotkey::DEFAULT.label())), false, |_, _| panic!()));
        assert!(keys.owns_recording(chord));
    }
    #[test]
    fn a_busy_meter_keeps_one_wakeup_and_preserves_the_loudest_buffer() {
        let pending = super::PendingPeak::default();
        assert!(pending.record(0.0));
        for sample in [0.2, 1.0, 0.3, 0.0] { assert!(!pending.record(sample)); }
        assert_eq!(pending.take(), 1.0);
        assert!(pending.record(0.0));
        assert_eq!(pending.take(), 0.0);
    }

    use super::*;

    const PHASES: [Phase; 7] = [Phase::Idle, Phase::Recording, Phase::Working, Phase::Done, Phase::Sent, Phase::Retry, Phase::Error];

    #[test]
    fn profile_cue_never_replaces_work_or_a_preview() {
        assert!(profile_cue_allowed(Phase::Idle, false, false));
        // Inserted text kept for the paste shortcut does not hold the cue back.
        assert!(profile_cue_allowed(Phase::Sent, false, false));
        for phase in [Phase::Working, Phase::Recording, Phase::Done, Phase::Retry, Phase::Error] {
            assert!(!profile_cue_allowed(phase, false, false), "{phase:?}");
        }
        assert!(!profile_cue_allowed(Phase::Idle, true, false));
        assert!(!profile_cue_allowed(Phase::Idle, false, true));
    }

    #[test]
    fn standby_means_nothing_runs_and_nothing_waits_for_the_user() {
        let standby: Vec<Phase> = PHASES.into_iter().filter(|phase| super::standby(*phase, false)).collect();
        assert_eq!(standby, [Phase::Idle, Phase::Sent]);
        for phase in PHASES {
            assert!(!super::standby(phase, true), "{phase:?} while busy");
            // Standby and holding the round never overlap.
            assert!(!(phase.standby() && phase.active()), "{phase:?}");
        }
    }

    #[test]
    fn a_round_without_text_leaves_nothing_pending() {
        assert_eq!(Phase::Done.settled(""), Phase::Sent);
        assert_eq!(Phase::Done.settled("文字"), Phase::Done);
        for phase in [Phase::Idle, Phase::Recording, Phase::Working, Phase::Sent, Phase::Retry, Phase::Error] {
            assert_eq!(phase.settled(""), phase);
        }
    }

    #[test]
    fn the_page_and_rust_name_each_state_alike() {
        for phase in PHASES {
            assert_eq!(serde_json::to_value(phase).unwrap(), serde_json::Value::from(phase.name()), "{phase:?}");
        }
    }

    #[test]
    fn a_late_put_away_cannot_clear_a_newer_round_or_state() {
        // The alert's own round and state, or a request that names no round, still put the window away.
        assert!(away_still_meant(7, Phase::Retry, Some(7), Some("retry")));
        assert!(away_still_meant(7, Phase::Done, Some(7), None));
        assert!(away_still_meant(7, Phase::Retry, None, None));
        // A timer from round 7 fires while round 8 waits for its own retry or shows its own text.
        assert!(!away_still_meant(8, Phase::Retry, Some(7), Some("retry")));
        assert!(!away_still_meant(8, Phase::Done, Some(7), None));
        // The same round has moved on, for example from a retry to an error.
        assert!(!away_still_meant(7, Phase::Error, Some(7), Some("retry")));
        assert!(!away_still_meant(7, Phase::Recording, Some(7), Some("retry")));
    }

    #[test]
    fn only_an_alert_on_screen_keeps_a_problem_past_its_four_seconds() {
        assert_eq!(unseen_alert(true, true), AlertCheck::Wait);
        // Hidden by the user's choice, or put out of sight: the kept recording goes, and so does the window.
        assert_eq!(unseen_alert(false, false), AlertCheck::PutAway { rest: true });
        // Opened from the tray as the bar, with no alert and so no page timer: the recording goes, the window stays.
        assert_eq!(unseen_alert(true, false), AlertCheck::PutAway { rest: false });
    }

    #[test]
    fn dismissing_retry_or_error_returns_to_idle() {
        let cleared: Vec<Phase> = PHASES.into_iter().filter(|phase| phase.clears_on_dismiss()).collect();
        assert_eq!(cleared, [Phase::Retry, Phase::Error]);
    }

    #[test]
    fn sent_text_only_follows_a_round_or_pending_text() {
        for from in [Phase::Recording, Phase::Working, Phase::Done, Phase::Sent] {
            assert!(from.may_become(Phase::Sent), "{from:?} -> Sent");
        }
        for from in [Phase::Idle, Phase::Retry, Phase::Error] {
            assert!(!from.may_become(Phase::Sent), "{from:?} -> Sent");
        }
        // A new recording may start while inserted text is kept for the paste shortcut.
        assert!(Phase::Sent.may_become(Phase::Recording));
    }

    #[test]
    fn the_window_receives_the_same_state_names_as_before() {
        let names: Vec<String> = PHASES.iter().map(|phase| serde_json::to_string(phase).unwrap()).collect();
        // Sent text is drawn like any finished round; only Rust tells pending text from sent text.
        assert_eq!(names, ["\"idle\"", "\"recording\"", "\"working\"", "\"done\"", "\"done\"", "\"retry\"", "\"error\""]);
        assert_eq!(Phase::default(), Phase::Idle);
    }

    #[test]
    fn a_round_can_always_be_cancelled_or_fail() {
        for from in PHASES {
            assert!(from.may_become(Phase::Idle), "{from:?} -> Idle");
            assert!(from.may_become(Phase::Error), "{from:?} -> Error");
        }
    }

    #[test]
    fn the_usual_round_is_allowed() {
        let round = [Phase::Idle, Phase::Recording, Phase::Working, Phase::Done, Phase::Recording, Phase::Working, Phase::Retry, Phase::Working, Phase::Done, Phase::Sent, Phase::Recording, Phase::Working, Phase::Sent, Phase::Idle];
        for pair in round.windows(2) {
            assert!(pair[0].may_become(pair[1]), "{:?} -> {:?}", pair[0], pair[1]);
        }
        // Importing a file or recalling history starts from rest.
        assert!(Phase::Idle.may_become(Phase::Working));
        assert!(Phase::Idle.may_become(Phase::Done));
    }

    #[test]
    fn a_new_recording_never_starts_over_a_round_being_recognised() {
        assert!(!Phase::Working.may_become(Phase::Recording));
        for from in [Phase::Idle, Phase::Done, Phase::Error, Phase::Retry, Phase::Recording] {
            assert!(from.may_become(Phase::Recording), "{from:?} -> Recording");
        }
    }

    #[test]
    fn a_kept_recording_only_follows_a_round() {
        for from in [Phase::Idle, Phase::Done, Phase::Error] {
            assert!(!from.may_become(Phase::Retry), "{from:?} -> Retry");
        }
    }

    #[test]
    fn only_recording_and_working_hold_the_round() {
        let active: Vec<Phase> = PHASES.into_iter().filter(|phase| phase.active()).collect();
        assert_eq!(active, [Phase::Recording, Phase::Working]);
    }

    #[test]
    fn only_explicit_file_input_without_a_target_can_use_global_consent() {
        assert!(matches!(RoundApp::capture(None), RoundApp::Global));
        assert!(RoundApp::capture(None).read_rule().unwrap().is_none());
        assert!(matches!(RoundApp::capture(Some(Spot::default())), RoundApp::Unknown));
        assert!(RoundApp::Unknown.read_rule().is_err());
    }

    #[test]
    fn recording_deadline_ends_with_its_owner_or_fires_once() {
        let (tx, rx) = mpsc::channel();
        let owner = recording_deadline(Duration::from_secs(60), move || { let _ = tx.send(()); });
        drop(owner);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));

        let (tx, rx) = mpsc::channel();
        let _owner = recording_deadline(Duration::from_millis(10), move || { let _ = tx.send(()); });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn wav_import_reserves_before_dispatch_and_releases_on_abandoned_handoff() {
        let slot = Arc::<AtomicBool>::default();
        let permit = ImportPermit::acquire(&slot).unwrap();
        assert!(ImportPermit::acquire(&slot).is_none());
        let callback = move || drop(permit);
        assert!(ImportPermit::acquire(&slot).is_none());
        drop(callback); // e.g. window closed before the prepared WAV reached the main thread
        assert!(ImportPermit::acquire(&slot).is_some());
    }

    #[test]
    fn shortcut_follows_saved_preferences() {
        std::env::remove_var("TINGZI_RECORD_KEY");
        let (_, name) = shortcut(&Settings { modifiers: 6, record_key: u32::from(b'T'), ..Settings::default() }).unwrap();
        let [control, _, shift, _] = sys::MODIFIER_KEYS;
        assert_eq!(name, format!("{control}+{shift}+T"));
        let (_, name) = shortcut(&Settings { hotkey: Some(hotkey::Hotkey { modifiers: 0, key: 0x78 }), ..Settings::default() }).unwrap();
        assert_eq!(name, "F9");
        assert!(shortcut(&Settings { record_key: 0, ..Settings::default() }).is_none());
    }

    #[test]
    fn tray_tooltip_uses_fixed_labels_and_never_echoes_a_payload() {
        for (state, label) in [
            (Phase::Idle, "待命"),
            (Phase::Recording, "錄音中"),
            (Phase::Working, "處理中"),
            (Phase::Done, "文字已就緒"),
            (Phase::Sent, "待命"),
            (Phase::Retry, "等待重試"),
            (Phase::Error, "需要處理"),
        ] {
            let tooltip = tray_tooltip(state);
            assert_eq!(tooltip, format!("{}｜{label}", sys::TITLE));
            assert!(tooltip.encode_utf16().count() < 64);
        }
        // The tooltip takes a Phase, so a message or transcript cannot reach it at all.
    }

    #[test]
    fn recognised_text_follows_the_script_choice() {
        let traditional = Settings { use_phrases: false, learn_fixes: false, use_replacements: false, ..Settings::default() };
        assert_eq!(finish_voice_text(&clean(" 语音输入 \n", &traditional), &traditional, None), "語音輸入");
        let simplified = Settings { simplified: true, ..traditional };
        assert_eq!(finish_voice_text(&clean("語音輸入", &simplified), &simplified, None), "语音输入");
    }
}
