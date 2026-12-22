//! The settings window: what it shows, and what saving changes.

use crate::apps::{self, AppRule};
use crate::dialogs::{self, Kind};
use crate::replace::{self, Replacement};
use crate::settings::Settings;
use crate::sys::{set_login_start, starts_at_login};
use crate::words::{self, Entry};
use crate::{audio, paths, report};
use std::ffi::OsStr;
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
/// Zhuyin choices the Windows text service reads when an application loads it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Zhuyin {
    /// 0 is the standard layout, 1 is ETen.
    layout: u32,
    /// True settles long words first; false compares whole sentences.
    staged: bool,
    candidate_size: u32,
    /// 0 turns the large composition line off.
    line_size: u32,
    /// 0 hides it, 1 is the status bar, 2 shows 中／英 全／半 briefly after each switch. The taskbar
    /// indicator and the status bar's menu change it too, so a save leaves it alone unless it is None.
    status_hint: Option<u32>,
}

impl Zhuyin {
    fn load() -> Self {
        let [layout, staged, candidate_size, line_size, status_hint] = crate::sys::zhuyin_choices();
        Self {
            layout: layout.filter(|layout| *layout == 1).unwrap_or(0),
            staged: staged == Some(1),
            candidate_size: candidate_size.filter(|size| [20, 24, 32].contains(size)).unwrap_or(24),
            line_size: line_size.filter(|size| [0, 36, 44, 52].contains(size)).unwrap_or(44),
            // Unset is the brief hint; like the text service, any value but 0 and 2 is the bar.
            status_hint: Some(status_hint.map_or(2, |hint| if hint == 0 || hint == 2 { hint } else { 1 })),
        }
    }

    fn valid(&self) -> bool {
        self.layout <= 1 && [20, 24, 32].contains(&self.candidate_size) && [0, 36, 44, 52].contains(&self.line_size) && self.status_hint.map_or(true, |hint| hint <= 2)
    }

    fn save(&self) -> std::io::Result<()> {
        crate::sys::store_zhuyin_choices(self.layout, u32::from(self.staged), self.candidate_size, self.line_size, self.status_hint)
    }
}

/// An upgrade installs the program in a new folder; keeps the login entry pointing at the installed copy that is running.
pub fn follow_upgrade() {
    // A side-by-side preview can have the identical executable name. Only the currently
    // registered installation may migrate an existing login entry.
    if starts_at_login() && crate::sys::is_registered_float() {
        let _ = set_login_start(true);
    }
}

/// The colours and sizes every window follows.
#[derive(Clone, Serialize)]
pub struct Look {
    shortcut: String,
    text_size: u32,
    float_captions: bool,
    /// 0 follows the system, 1 is light, 2 is dark.
    appearance: u32,
    /// The system's accent colour and a readable colour on top of it, when the user chose to follow it.
    accent: Option<(String, String)>,
}

pub fn look(prefs: &Settings, shortcut: String) -> Look {
    let accent = prefs.system_accent.then(crate::sys::accent).flatten().map(|(red, green, blue)| accent_pair(red, green, blue));
    Look { shortcut, text_size: prefs.text_size, appearance: prefs.appearance, float_captions: prefs.float_captions, accent }
}

/// The accent as a CSS colour, with dark text on light accents and white on dark ones.
fn accent_pair(red: u32, green: u32, blue: u32) -> (String, String) {
    let brightness = (0.299 * f64::from(red) + 0.587 * f64::from(green) + 0.114 * f64::from(blue)) / 255.0;
    (format!("#{red:02x}{green:02x}{blue:02x}"), if brightness > 0.55 { "#181b3c" } else { "#ffffff" }.to_string())
}

/// Everything the settings window shows when it opens.
#[derive(Serialize)]
pub struct Panel {
    engine_busy: bool,
    claude_product_available: bool,
    claude_problem: Option<String>,
    prefs: Settings,
    zhuyin: Zhuyin,
    startup: bool,
    microphones: Vec<String>,
    /// False when another program holds the recording shortcut.
    shortcut_bound: bool,
    /// Whether a key for the user's own service is stored; the key itself never reaches the page.
    api_key_set: bool,
    /// Whether a key for the refinement service is stored; that key never reaches the page either.
    refine_key_set: bool,
    version: &'static str,
    source_sha: Option<&'static str>,
    executable: Option<std::path::PathBuf>,
    has_keyboard: bool,
    has_learning: bool,
    has_word_list: bool,
    /// "windows" or "macos", so the page can word itself for this system.
    platform: &'static str,
    /// Control, Alt, Shift and the Windows key as this system names them, for the shortcut the page is recording.
    modifier_keys: [&'static str; 4],
    look: Look,
}

#[tauri::command(async)]
pub fn load_settings(app: AppHandle) -> Panel {
    let prefs = Settings::load();
    let keys = app.state::<crate::Keys>();
    Panel {
        claude_product_available: crate::recognise::claude::product_available(),
        claude_problem: crate::recognise::problem(crate::settings::Engine::Claude, &prefs),
        engine_busy: matches!(*app.state::<crate::Session>().state.lock().unwrap(), crate::Phase::Recording | crate::Phase::Working),
        zhuyin: Zhuyin::load(),
        startup: starts_at_login(),
        microphones: audio::microphones(),
        shortcut_bound: crate::shortcut(&prefs).is_none_or(|(key, _)| keys.owns_recording(key)),
        api_key_set: crate::secret::exists(),
        refine_key_set: crate::secret::refine_exists(),
        version: env!("CARGO_PKG_VERSION"),
        // CI attests SOURCE_SHA against the checkout; local/source-only builds may not supply it.
        source_sha: option_env!("SOURCE_SHA").filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())),
        executable: std::env::current_exe().ok(),
        has_keyboard: paths::tool("TingziKeyboard.exe").is_some(),
        has_learning: paths::tool("TingziLearning.exe").is_some(),
        has_word_list: paths::word_list().is_some(),
        platform: crate::sys::PLATFORM,
        modifier_keys: crate::sys::MODIFIER_KEYS,
        look: look(&prefs, keys.label()),
        prefs,
    }
}

// Hold-to-talk still needs the key-up event to stop the microphone.
fn require_released(app: &AppHandle) -> Result<(), String> {
    let held = app.state::<crate::Session>().held_since.lock().unwrap().is_some();
    if held && crate::busy(app) {
        return Err("請先放開錄音快捷鍵，再變更或停用。".into());
    }
    Ok(())
}

/// While the page waits for the user to press new keys, the current shortcut is let go so it reaches the page; `on` false takes it back.
#[tauri::command]
pub fn capture_shortcut(app: AppHandle, on: bool) -> Result<(), String> {
    let keys = app.state::<crate::Keys>();
    if on {
        require_released(&app)?;
        if !keys.suspend(&app) { return Err("無法暫停錄音快捷鍵，請稍後再試。".into()); }
    } else if !keys.resume(&app) {
        return Err("錄音快捷鍵未能註冊，請按「變更」換一組。".into());
    }
    Ok(())
}

fn check_engine_change(app: &AppHandle, engine: crate::settings::Engine, prefs: &Settings) -> Result<(),String> {
    if crate::busy(app) { return Err("錄音或辨識中，請在完成後切換。".into()); }
    if let Some(reason)=crate::recognise::problem(engine,prefs) { return Err(reason); }
    if engine==crate::settings::Engine::Codex && !crate::recognise::codex_sign_in_present() {
        return Err("請先在 Codex 登入，再重新選擇。".into());
    }
    Ok(())
}

/// Store B2 dictation preferences without touching the active engine, microphone, keys, or TSF.
#[tauri::command]
pub fn save_claude_dictation(app: AppHandle, choices: crate::settings::ClaudeDictation) -> Result<crate::settings::ClaudeDictation, String> {
    if choices.use_claude_login && !crate::recognise::claude::product_available() {
        return Err(crate::recognise::claude::PRODUCT_UNAVAILABLE.into());
    }
    let saved = Settings::store_claude_dictation(choices)?;
    crate::claudio_hotkey::configure(&app);
    Ok(saved)
}

#[tauri::command]
pub fn choose_engine(app: AppHandle, engine: crate::settings::Engine) -> Result<Settings,String> {
    let before=Settings::load();
    check_engine_change(&app,engine,&before)?;
    let saved = Settings::store_engine(engine).map_err(|_| "無法儲存辨識方式；其他選擇未變更。".to_string())?;
    crate::claudio_hotkey::configure(&app);
    Ok(saved)
}

/// A file-write failure is returned as an error. Once replaced, retain the saved
/// shortcut and report any unverified file or OS step separately.
#[derive(Serialize)]
pub struct SaveReceipt {
    file_verified: bool,
    unconfirmed: Vec<&'static str>,
    zhuyin: [Option<u32>; 5],
    /// The stored 輸出文字, which the page follows when it did not send one.
    simplified: bool,
    startup: Option<bool>,
}

impl SaveReceipt {
    fn verify(&mut self, label: &'static str, write: std::io::Result<()>, matches: bool) {
        if write.is_err() || !matches { self.unconfirmed.push(label); }
    }
}

/// The current 輸出文字, for a settings page that stayed open while the Zhuyin status bar changed it.
#[tauri::command]
pub fn output_script() -> bool {
    Settings::load().simplified
}

/// `simplified` is the page's 輸出文字 only when the user just changed it there; None keeps the stored one,
/// which the Zhuyin status bar may have changed since the page read it.
#[tauri::command]
pub fn save_settings(app: AppHandle, prefs: Settings, zhuyin: Zhuyin, simplified: Option<bool>, startup: bool) -> Result<SaveReceipt, String> {
    if let Some(problem) = prefs.problem() {
        return Err(problem.into());
    }
    if !zhuyin.valid() {
        return Err("設定內容不完整，請重新選擇。".into());
    }
    // The page stores a newly typed key before saving, so it is counted here.
    if prefs.engine() == crate::settings::Engine::Api {
        if let Some(problem) = crate::api::problem(&prefs.api_url, &prefs.api_model, crate::secret::exists()) {
            return Err(problem);
        }
    }
    // Refinement is only turned on with a service it can reach; the page stores a new key first here too.
    if prefs.refine || prefs.rewrite_selection {
        if let Some(problem) = crate::refine::problem(&prefs.refine_url, &prefs.refine_model, crate::secret::refine_exists()) {
            return Err(problem);
        }
    }
    // Do not use a default picked by the lenient runtime loader for rollback.
    // Reject unreadable and newer-format files before binding any shortcut.
    let before = Settings::load_for_edit().map_err(|_| "原設定無法讀取或使用較新格式，未變更設定或快捷鍵。".to_string())?;
    // A Claude choice this version does not offer already runs as Codex; saving Codex is no change.
    if crate::settings::offered_engine(before.engine()) != prefs.engine() {
        check_engine_change(&app,prefs.engine(),&prefs)?;
    }
    // The earlier voice window finds a microphone by its device id; keep it only while the name still matches.
    let prefs = Settings {
        microphone_id: before.microphone_id.clone().filter(|_| before.microphone_name == prefs.microphone_name),
        simplified: simplified.unwrap_or(before.simplified),
        ..prefs
    };
    let keys = app.state::<crate::Keys>();
    // The page saves after every change; a shortcut another program already held must not block the other choices.
    let same_keys = before.hotkey() == prefs.hotkey();
    if !same_keys { require_released(&app)?; }
    let registered = (same_keys && keys.capturing()) || keys.rebind(&app, &prefs);
    if !registered && !same_keys {
        let taken = prefs.hotkey();
        return Err(match crate::free_keys(&app, taken) {
            Some(free) => format!("{} 已被其他程式或系統占用，請換一組，例如 {}。", taken.label(), free.label()),
            None => format!("{} 已被其他程式或系統占用，請換一組。", taken.label()),
        });
    }
    let rollback = |mut problem: String| {
        // If the old chord has been taken, a rejected key must not start recording.
        let restored = keys.rebind(&app, &before);
        if !restored { keys.reject_recording_key(); }
        let rewrite = restored && crate::rewrite_follows(&app, &before);
        let extra = crate::extra_shortcuts_follow(&app, &before);
        if !rewrite || extra.is_err() {
            problem.push_str("無法恢復全部快捷鍵，請重新開啟設定確認。");
        }
        problem
    };
    if let Err(problem) = crate::extra_shortcuts_follow(&app, &prefs) {
        return Err(rollback(problem));
    }
    if !crate::rewrite_follows(&app, &prefs) {
        return Err(rollback(format!("無法套用 {} 的語音改寫設定。", crate::hotkey::REWRITE.label())));
    }
    let file_verified = match prefs.store_file() {
        Ok(verified) => verified,
        Err(_) => return Err(rollback("無法安全寫入設定，原檔未被取代。".into())),
    };
    let shared = crate::sys::share_with_text_service(prefs.simplified, simplified.is_some(), prefs.appearance);
    let zhuyin_write = zhuyin.save();
    let observed = crate::sys::zhuyin_choices();
    // An unrelated edit must not silently repair a login entry with a different target.
    let startup_write = if starts_at_login() == startup { Ok(()) } else { set_login_start(startup) };
    let mut receipt = SaveReceipt { file_verified, unconfirmed: Vec::new(), zhuyin: observed,
        simplified: crate::sys::shared_script().unwrap_or(prefs.simplified), startup: crate::sys::login_state().ok() };
    receipt.verify("注音的繁簡與外觀", shared, crate::sys::shared_choices_match(simplified, prefs.appearance));
    if crate::sys::PLATFORM == "windows" {
        // A hint the page did not send is whatever the text service keeps, so it is not compared.
        let expected = [Some(zhuyin.layout), Some(u32::from(zhuyin.staged)), Some(zhuyin.candidate_size), Some(zhuyin.line_size), zhuyin.status_hint.or(observed[4])];
        receipt.verify("注音選項", zhuyin_write, observed == expected);
    }
    receipt.verify("登入時啟動", startup_write, receipt.startup == Some(startup));
    if !(prefs.learn_fixes && prefs.keep_history) {
        crate::sys::forget_dictations();
    }
    let _ = app.emit("look", look(&prefs, keys.label()));
    if before.float_visibility != prefs.float_visibility {
        use crate::settings::FloatVisibility;
        crate::layout::set_visibility(&app, prefs.float_visibility);
        crate::layout::refresh_profile_presence(&app);
        if prefs.float_visibility == FloatVisibility::Hidden {
            crate::layout::hide(&app);
        } else {
            let state = *app.state::<crate::Session>().state.lock().unwrap();
            match state {
                crate::Phase::Recording | crate::Phase::Working => crate::layout::open_for_work(&app),
                crate::Phase::Done if crate::text_pending(&app) && crate::layout::current(&app) == crate::Layout::Editor =>
                    crate::layout::reshape(&app, crate::Layout::Editor),
                crate::Phase::Error | crate::Phase::Retry => crate::layout::alert(&app),
                // Folding away text the editor was not showing puts it away, as the page's own button does.
                _ => { crate::put_away(&app); crate::layout::rest(&app) }
            }
        }
    } else if before.float_captions != prefs.float_captions && !crate::busy(&app) && !crate::text_pending(&app) {
        crate::layout::rest(&app);
    }
    Ok(receipt)
}

/// Stores the key for the user's own transcription service in the system's store for secrets.
#[tauri::command]
pub fn set_api_key(key: String) -> Result<(), String> {
    crate::secret::write(&key)
}

#[tauri::command]
pub fn clear_api_key() {
    crate::secret::clear();
}

/// Stores the key for the refinement service, apart from the transcription service's key.
#[tauri::command]
pub fn set_refine_key(key: String) -> Result<(), String> {
    crate::secret::refine_write(&key)
}

/// Removes the refinement key. A service that needs one cannot be used without it, so refinement is
/// switched off as well; otherwise every later change to the settings would be refused for the missing key.
/// Returns whether refinement was switched off.
#[tauri::command]
pub fn clear_refine_key(app: AppHandle) -> bool {
    crate::secret::refine_clear();
    let prefs = Settings::load();
    let stranded = (prefs.refine || prefs.rewrite_selection) && crate::refine::problem(&prefs.refine_url, &prefs.refine_model, false).is_some();
    let disabled = Settings { refine: false, rewrite_selection: false, ..prefs };
    if !stranded || disabled.store().is_err() { return false; }
    if !crate::rewrite_follows(&app, &disabled) {
        report::note("已關閉語音改寫，但未能釋放改寫快捷鍵");
    }
    true
}

/// Refines the fixed sample with what the page has filled in and the stored key, whether or not Refine is on.
/// Saves nothing. The reason for a failure is a whole sentence that never repeats what the server sent.
#[tauri::command(async)]
pub fn refine_test(url: String, model: String, note: String, language: Option<String>) -> Result<String, String> {
    if let Some(problem) = crate::refine::problem(&url, &model, crate::secret::refine_exists()) {
        return Err(format!("{problem}。"));
    }
    // The blocking client must not run, or be dropped, on the runtime async commands use, so it gets its own thread.
    let ask = crate::refine::Ask { note, app_note: String::new(), language: crate::refine::Language::from_code(&language.unwrap_or_default()) };
    let asked = std::thread::spawn(move || crate::refine::refine(crate::refine::SAMPLE, &url, &model, &ask));
    match asked.join() {
        // A dictation turns the answer into Traditional characters, so the test shows it the same way.
        Ok(Ok(text)) => Ok(crate::deliver::convert_script(&text, false)),
        Ok(Err(failure)) => Err(failure.sentence().into()),
        Err(_) => Err("潤稿測試沒有完成，請再試一次。".into()),
    }
}

pub fn open(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    // Creating a window from an event handler can stall on Windows, so it happens on its own thread.
    let app = app.clone();
    std::thread::spawn(move || {
        let _ = WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App("settings.html".into()))
            .title(format!("{} · 設定", crate::sys::TITLE))
            .inner_size(860.0, 660.0)
            .min_inner_size(660.0, 460.0)
            .center()
            .build();
    });
}

/// Set when the settings window should open on the first-run steps; the page takes it once.
static WELCOME: AtomicBool = AtomicBool::new(false);

/// The file that says the first-run steps were offered, so they open by themselves only once.
fn welcomed_file() -> std::path::PathBuf {
    paths::data().join("welcomed")
}

/// Whether this start should offer the first-run steps: nothing was ever set up on this computer.
/// Someone upgrading has saved choices, so they are not asked again.
fn first_run(saved: bool, welcomed: bool) -> bool {
    !saved && !welcomed
}

/// On a computer where Tingzi was never set up, opens the settings window on the first-run steps.
pub fn welcome_first_run(app: &AppHandle) {
    if !first_run(Settings::saved(), welcomed_file().exists()) {
        return;
    }
    // Marked before showing, so closing the window, or a crash, does not bring the steps back at every start.
    if std::fs::create_dir_all(paths::data()).and_then(|_| std::fs::write(welcomed_file(), b"")).is_err() {
        return;
    }
    // The installer registers the input method for the whole computer, but Windows lists it only for
    // users who have it among their keyboards, so it is added for each new user here, once.
    if let Some(tool) = paths::tool("TingziKeyboard.exe") {
        let _ = crate::sys::quiet(Command::new(tool).arg("enable")).spawn();
    }
    WELCOME.store(true, Ordering::SeqCst);
    open(app);
}

/// Whether the settings page should start with the first-run steps. True at most once per request.
#[tauri::command]
pub fn take_welcome() -> bool {
    WELCOME.swap(false, Ordering::SeqCst)
}

/// Set when the settings window should open on the problem report; the page takes it once.
static REPORT: AtomicBool = AtomicBool::new(false);

/// Opens the settings window on the problem report, from the tray menu.
pub fn ask_report(app: &AppHandle) {
    REPORT.store(true, Ordering::SeqCst);
    // A window that is open already hears it now; a new one takes the flag when it loads.
    let _ = app.emit_to("settings", "report", ());
    open(app);
}

/// Whether the settings page should start with the problem report. True at most once per request.
#[tauri::command]
pub fn take_report() -> bool {
    REPORT.swap(false, Ordering::SeqCst)
}

/// The problem report for the user to read and edit before anything leaves this computer.
#[tauri::command(async)]
pub fn report_build() -> String {
    report::build(&Settings::load())
}

/// Copies the report, as the user left it, and opens a new GitHub issue with it filled in.
/// Nothing is sent by the app; the user sees the issue in the browser and decides whether to submit it.
#[tauri::command(async)]
pub fn report_send(text: String) -> bool {
    report::note("開啟 GitHub 問題回報頁");
    let _ = crate::deliver::copy(&text);
    dialogs::open(&report::issue_address(&text, &report::version_line()))
}

#[tauri::command(async)]
pub fn report_copy(text: String) -> bool {
    crate::deliver::copy(&text)
}

/// Saves the report to a file the user names, to send some other way. None means the user closed the dialog.
#[tauri::command(async)]
pub fn report_save(app: AppHandle, text: String) -> Option<bool> {
    dialogs::pick(owner(&app), Kind::Text, Some("tingzi-report.txt")).map(|file| std::fs::write(file, text).is_ok())
}

#[tauri::command]
pub fn open_settings(app: AppHandle) {
    open(&app);
}

#[tauri::command]
pub fn close_settings(app: AppHandle, test: State<'_, MicTest>) {
    test.stop();
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.close();
    }
}

/// The generation survives manual stop and window close so an old timer cannot end a new test.
struct MicRounds<T> {
    generation: u64,
    running: Option<(u64, T)>,
}

impl<T> MicRounds<T> {
    fn next(&mut self) -> u64 {
        self.running.take();
        self.generation += 1;
        self.generation
    }

    fn install(&mut self, id: u64, recorder: T) -> bool {
        if self.generation != id {
            return false; // Stopped, closed or replaced while the native device was opening.
        }
        self.running = Some((id, recorder));
        true
    }

    fn expire(&mut self, id: u64) -> bool {
        if self.running.as_ref().is_some_and(|(current, _)| *current == id) {
            self.running.take();
            true
        } else {
            false
        }
    }
}

pub struct MicTest(Mutex<MicRounds<audio::Recorder>>);

impl Default for MicTest {
    fn default() -> Self {
        Self(Mutex::new(MicRounds { generation: 0, running: None }))
    }
}

impl MicTest {
    pub fn stop(&self) {
        self.0.lock().unwrap().next();
    }
}

/// Starts or stops listening to a microphone so the page can show its level. Stops by itself after ten seconds.
#[tauri::command]
pub async fn test_microphone(app: AppHandle, test: State<'_, MicTest>, name: Option<String>, on: bool) -> Result<Option<u64>, String> {
    let number = test.0.lock().unwrap().next();
    if !on {
        return Ok(None);
    }
    let meter = app.clone();
    let opening = app.clone();
    let opened = tauri::async_runtime::spawn_blocking(move || audio::Recorder::start(
        name,
        move || opening.state::<MicTest>().0.lock().unwrap().generation == number,
        move |peak| { let _ = meter.emit_to("settings", "mic-level", (number, peak)); },
    )).await.map_err(|_| "無法啟動麥克風測試。".to_string())?;
    {
        let mut rounds = test.0.lock().unwrap();
        match opened {
            Ok(recorder) => if !rounds.install(number, recorder) { return Ok(None); },
            Err(_) if rounds.generation != number => return Ok(None),
            Err(reason) => return Err(reason),
        }
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        let test = app.state::<MicTest>();
        if test.0.lock().unwrap().expire(number) {
            let _ = app.emit_to("settings", "mic-test-ended", number);
        }
    });
    Ok(Some(number))
}

#[cfg(test)]
mod mic_round_tests {
    use super::MicRounds;

    #[test]
    fn late_device_open_cannot_restore_a_closed_or_replaced_meter() {
        let mut rounds = MicRounds { generation: 0, running: None };
        let old = rounds.next();
        let current = rounds.next();
        assert!(!rounds.install(old, "old"));
        assert!(rounds.install(current, "current"));
        assert!(!rounds.install(old, "stale"));
        assert_eq!(rounds.running, Some((current, "current")));
        rounds.next(); // closing the settings window
        assert!(!rounds.install(current, "late"));
        assert_eq!(rounds.running, None);
    }

    #[test]
    fn a_timer_cannot_end_a_later_test_after_stop_or_close() {
        let mut rounds = MicRounds { generation: 0, running: None };
        for _ in 0..3 {
            let old = rounds.next();
            rounds.running = Some((old, ()));
            rounds.running.take();
            let fresh = rounds.next();
            rounds.running = Some((fresh, ()));
            assert!(!rounds.expire(old));
            assert_eq!(rounds.running, Some((fresh, ())));
            assert!(rounds.expire(fresh));
            assert!(!rounds.expire(fresh));
        }
    }
}

/// Runs the learning tool and returns whether it succeeded, with what it printed.
fn learning_tool(arguments: &[&std::ffi::OsStr]) -> Option<(bool, String)> {
    let tool = paths::tool("TingziLearning.exe")?;
    let mut command = Command::new(tool);
    command.args(arguments).stdin(Stdio::null()).stderr(Stdio::null());
    let output = crate::sys::quiet(&mut command).output().ok()?;
    Some((output.status.success(), String::from_utf8_lossy(&output.stdout).trim().to_string()))
}

/// Whether local learning is on; None when the tool is missing or its answer is not understood.
#[tauri::command(async)]
pub fn learning_state() -> Option<bool> {
    match learning_tool(&["status".as_ref()])? {
        (true, answer) if answer == "Local learning: on" => Some(true),
        (true, answer) if answer == "Local learning: off" => Some(false),
        _ => None,
    }
}

#[tauri::command(async)]
pub fn set_learning(on: bool) -> bool {
    learning_tool(&[if on { "on" } else { "off" }.as_ref()]).is_some_and(|(done, _)| done)
}

/// A word the Zhuyin engine learned from the user's typing. `reading` has its syllables joined with hyphens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Learned {
    reading: String,
    text: String,
    /// How many times it was typed; a word seen once is only kept provisionally.
    hits: u32,
}

/// Reads the learning tool's word list, `reading TAB text TAB hits` per line. Lines it cannot read are skipped.
fn parse_learned(output: &str) -> Vec<Learned> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').map(str::trim).collect();
            let [reading, text, hits] = fields[..] else { return None };
            let hits = hits.parse::<u32>().ok().filter(|hits| *hits >= 1)?;
            (!reading.is_empty() && !text.is_empty()).then(|| Learned { reading: reading.to_string(), text: text.to_string(), hits })
        })
        .collect()
}

/// The words local learning has picked up. None when the tool is missing or fails.
#[tauri::command(async)]
pub fn learned_words() -> Option<Vec<Learned>> {
    match learning_tool(&["words".as_ref()])? {
        (true, output) => Some(parse_learned(&output)),
        _ => None,
    }
}

/// The words learned from fixes to dictations, newest last.
#[tauri::command(async)]
pub fn voice_learned() -> Vec<Entry> {
    crate::learn::learned()
}

/// Takes one of them off the list; it is not learned again. False when it could not be removed.
#[tauri::command(async)]
pub fn forget_voice_learned(reading: String, word: String) -> bool {
    crate::learn::forget(&reading, &word)
}

/// Removes one learned word. False when the tool is missing or did not remove it.
#[tauri::command(async)]
pub fn forget_learned_word(reading: String, text: String) -> bool {
    learning_tool(&["forget-word".as_ref(), OsStr::new(&reading), OsStr::new(&text)]).is_some_and(|(done, _)| done)
}

fn owner(app: &AppHandle) -> isize {
    crate::sys::owner(app.get_webview_window("settings"))
}

/// Imports, exports or clears the learning data. None means the user closed the dialog.
#[tauri::command(async)]
pub fn learning_data(app: AppHandle, action: String) -> Option<bool> {
    legacy_learning_result(learning_data_result(app, &action))
}

#[cfg(test)]
#[test]
fn learning_data_legacy_result_preserves_boolean_contract() {
    assert_eq!(legacy_learning_result(None), None);
    assert_eq!(legacy_learning_result(Some("done")), Some(true));
    for status in ["failed", "typing_clear_failed", "dictation_clear_partial"] {
        assert_eq!(legacy_learning_result(Some(status)), Some(false));
    }
}

fn legacy_learning_result(result: Option<&str>) -> Option<bool> {
    result.map(|status| status == "done")
}

#[tauri::command(async)]
pub fn learning_clear_v1(app: AppHandle) -> Option<&'static str> {
    learning_data_result(app, "clear")
}

fn learning_data_result(app: AppHandle, action: &str) -> Option<&'static str> {
    let owner = owner(&app);
    let done = match action {
        "import" => {
            let file = dialogs::pick(owner, Kind::Table, None)?;
            learning_tool(&["import".as_ref(), file.as_os_str()])
        }
        "export" => {
            let file = dialogs::pick(owner, Kind::Table, Some("tingzi-learning.tsv"))?;
            // The tool writes only to a new file, and the dialog has already asked about replacing this one.
            let _ = std::fs::remove_file(&file);
            learning_tool(&["export".as_ref(), file.as_os_str()])
        }
        "clear" => {
            if !dialogs::confirm(owner, "會刪除所有記住的改字習慣，無法復原。要繼續嗎？") {
                return None;
            }
            if !learning_tool(&["clear".as_ref(), "--confirm".as_ref()]).is_some_and(|(done, _)| done) {
                return Some("typing_clear_failed");
            }
            // This is a separate store; failure cannot undo the completed Windows SQLite clear.
            return Some(if crate::learn::clear() { "done" } else { "dictation_clear_partial" });
        }
        _ => None,
    };
    Some(if done.is_some_and(|(done, _)| done) { "done" } else { "failed" })
}

#[tauri::command(async)]
pub fn words_load(templates: bool) -> Option<Vec<Entry>> {
    words::editable(&words::own_file(templates), templates).ok()
}

#[tauri::command(async)]
pub fn words_save(templates: bool, entries: Vec<Entry>) -> bool {
    words::save_editable(&words::own_file(templates), &entries, templates).is_ok()
}

#[tauri::command(async)]
pub(crate) fn word_categories_load() -> Result<words::WordCategories, String> {
    words::categories().map_err(|_| "無法安全讀取語音熱詞分類；原檔未變更。".to_string())
}

#[tauri::command(async)]
pub(crate) fn word_categories_save(categories: words::WordCategories) -> Result<words::WordCategories, String> {
    words::save_categories(&categories)
        .map_err(|_| "無法儲存語音熱詞分類。請檢查重複名稱、上限或檔案狀態。".to_string())?;
    Ok(categories)
}

/// The readings of each character in `word`, most common first. None when the word list is missing;
/// an empty list for a character means the word list does not know it.
#[tauri::command(async)]
pub fn word_readings(word: String) -> Option<Vec<Vec<String>>> {
    let lexicon = words::lexicon()?;
    Some(word.chars().map(|character| lexicon.readings(character)).collect())
}

/// Reads words or templates from a file the user picks. None means the user closed the dialog.
#[tauri::command(async)]
pub fn words_import(app: AppHandle, templates: bool) -> Option<Vec<Entry>> {
    dialogs::pick(owner(&app), Kind::Text, None).map(|file| words::load(&file, templates))
}

/// Writes words or templates to a file the user names. None means the user closed the dialog.
#[tauri::command(async)]
pub fn words_export(app: AppHandle, templates: bool, entries: Vec<Entry>) -> Option<bool> {
    let name = if templates { "tingzi-templates.txt" } else { "tingzi-words.txt" };
    dialogs::pick(owner(&app), Kind::Text, Some(name)).map(|file| words::save(&file, &entries, templates).is_ok())
}

#[tauri::command(async)]
pub fn replacements_load() -> Vec<Replacement> {
    replace::load(&replace::own_file())
}

#[tauri::command(async)]
pub fn replacements_save(rules: Vec<Replacement>) -> bool {
    replace::save(&replace::own_file(), &rules).is_ok()
}

/// Reads replacement rules from a file the user picks. None means the user closed the dialog.
#[tauri::command(async)]
pub fn replacements_import(app: AppHandle) -> Option<Vec<Replacement>> {
    dialogs::pick(owner(&app), Kind::Text, None).map(|file| replace::load(&file))
}

/// Writes replacement rules to a file the user names. None means the user closed the dialog.
#[tauri::command(async)]
pub fn replacements_export(app: AppHandle, rules: Vec<Replacement>) -> Option<bool> {
    dialogs::pick(owner(&app), Kind::Text, Some("tingzi-replacements.txt")).map(|file| replace::save(&file, &rules).is_ok())
}

#[tauri::command(async)]
pub fn app_rules_load() -> Result<Vec<AppRule>, String> {
    apps::editable(&apps::own_file()).map_err(|_| "無法安全讀取依程式設定，原檔未變更。".into())
}

#[tauri::command(async)]
pub fn app_rules_save(rules: Vec<AppRule>) -> Result<(), String> {
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _writing = WRITE.lock().map_err(|_| "依程式設定無法儲存。".to_string())?;
    apps::validate_profiles(&rules)?;
    let rules = apps::cleaned(rules);
    let file = apps::own_file();
    let before = apps::editable(&file).map_err(|_| "無法安全讀取依程式設定，原檔未變更。".to_string())?;
    apps::sync_english_lock(&rules).map_err(|_| "無法套用英文鎖定。請用有效的 .exe 檔名，最多 32 個。".to_string())?;
    if apps::save(&file, &rules).is_err() {
        return if apps::sync_english_lock(&before).is_ok() {
            Err("無法寫入依程式設定，原選擇未變更。".into())
        } else {
            Err("無法寫入依程式設定，英文鎖定亦未能還原；請重開聽字後確認。".into())
        };
    }
    Ok(())
}

/// The programs with a window on screen, offered as names when the user adds a rule.
#[tauri::command(async)]
pub fn running_programs() -> Vec<String> {
    apps::running()
}

/// Opens one of the fixed places the settings page links to. Returns false when it could not be opened.
#[tauri::command(async)]
pub fn open_target(which: String) -> bool {
    let tool = |name: &str, argument: Option<&str>| {
        paths::tool(name).is_some_and(|tool| crate::sys::quiet(Command::new(tool).args(argument)).spawn().is_ok())
    };
    match which.as_str() {
        // Without an argument the tool adds Tingzi to this user's keyboards when it is missing, then switches to it.
        "keyboard" => tool("TingziKeyboard.exe", None),
        "language" => dialogs::open(crate::sys::LANGUAGE_SETTINGS),
        "home" => dialogs::open("https://github.com/skydreamer0/tingzi"),
        "issues" => dialogs::open("https://github.com/skydreamer0/tingzi/issues"),
        "folder" => std::fs::create_dir_all(paths::data()).is_ok() && dialogs::open(&paths::data().to_string_lossy()),
        "practice" => crate::sys::quiet(&mut practice_editor()).spawn().is_ok(),
        _ => false,
    }
}

/// A plain text editor that comes with the system, for practising the first dictation in a real program.
fn practice_editor() -> Command {
    if cfg!(target_os = "macos") {
        let mut open = Command::new("open");
        open.args(["-a", "TextEdit"]);
        open
    } else {
        Command::new("notepad.exe")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_file_does_not_mask_failed_or_unconfirmed_system_changes() {
        let mut receipt = SaveReceipt { file_verified: true, unconfirmed: Vec::new(), zhuyin: [None; 5], simplified: false, startup: None };
        receipt.verify("applied", Ok(()), true);
        receipt.verify("write refused", Err(std::io::ErrorKind::PermissionDenied.into()), true);
        receipt.verify("readback differs", Ok(()), false);
        assert!(receipt.file_verified);
        assert_eq!(receipt.unconfirmed, ["write refused", "readback differs"]);
    }

    #[test]
    fn the_first_run_steps_are_only_for_a_new_computer() {
        assert!(first_run(false, false));
        // Someone upgrading already has saved choices.
        assert!(!first_run(true, false));
        assert!(!first_run(false, true));
        assert!(!first_run(true, true));
    }

    #[test]
    fn accent_text_stays_readable() {
        assert_eq!(accent_pair(0, 120, 215), ("#0078d7".to_string(), "#ffffff".to_string()));
        assert_eq!(accent_pair(255, 220, 0), ("#ffdc00".to_string(), "#181b3c".to_string()));
    }

    #[test]
    fn learned_words_are_read_and_bad_lines_skipped() {
        let output = "ㄊㄧㄥ-ㄗˋ\t聽字\t3\r\nㄋㄧˇ\t你\t1\n只有一欄\nㄅㄚ\t八\t0\nㄅㄚ\t八\tmany\n\t空\t2\nㄎㄨㄥ\t\t2\nㄧ\t一\t2\t多一欄\n";
        assert_eq!(
            parse_learned(output),
            vec![
                Learned { reading: "ㄊㄧㄥ-ㄗˋ".into(), text: "聽字".into(), hits: 3 },
                Learned { reading: "ㄋㄧˇ".into(), text: "你".into(), hits: 1 },
            ]
        );
        assert!(parse_learned("").is_empty());
    }

    #[test]
    fn zhuyin_choices_are_checked() {
        let fine = Zhuyin { layout: 1, staged: true, candidate_size: 32, line_size: 0, status_hint: Some(2) };
        assert!(fine.valid());
        assert!(Zhuyin { status_hint: Some(0), ..fine }.valid());
        assert!(Zhuyin { status_hint: None, ..fine }.valid());
        assert!(!Zhuyin { status_hint: Some(3), ..fine }.valid());
        assert!(!Zhuyin { candidate_size: 25, ..fine }.valid());
        assert!(!Zhuyin { layout: 2, ..fine }.valid());
    }
}
