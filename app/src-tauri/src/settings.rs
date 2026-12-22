//! The user's preferences, in the same file the earlier voice window used, so an upgrade keeps them.

use crate::deliver::Mode;
use crate::hotkey::Hotkey;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::io;

// Scoped engine/provider patches and full form writes share one read-modify-write lock.
static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Local preferences only. Keeping a choice never connects a provider, selects an engine,
/// or sends a word list. `use_claude_login` is the user's consent for one engine to read this
/// computer's Claude Code sign-in; even that connects nothing until a recording starts.
/// Provider support must be checked separately before use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeDictation {
    pub language: String,
    pub keyterms: Vec<String>,
    /// Claudio's "Play sound when recording starts/stops" (`soundFeedback`, on by default).
    pub sound: bool,
    /// Claudio's trigger key. None keeps the app's own recording shortcut, which is the default.
    pub trigger_key: Option<crate::claudio_trigger::Key>,
    /// Claudio's "Hold to talk" or "Press to toggle".
    pub trigger_mode: crate::claudio_trigger::Mode,
    /// Claudio's hold delay before a held key records, 50-600 ms.
    pub hold_delay_ms: u32,
    /// The user's consent to this unofficial integration: lets a round sign in with the
    /// Claude Code login on this computer. Off until turned on, and saving the engine choice
    /// is not this consent.
    pub use_claude_login: bool,
}

impl Default for ClaudeDictation {
    fn default() -> Self {
        Self {
            language: String::new(),
            keyterms: Vec::new(),
            sound: true,
            trigger_key: None,
            trigger_mode: crate::claudio_trigger::Mode::Hold,
            hold_delay_ms: crate::claudio_trigger::DEFAULT_DELAY_MS,
            use_claude_login: false,
        }
    }
}

impl ClaudeDictation {
    pub fn checked(self) -> Result<Self, &'static str> {
        if !matches!(self.language.as_str(), "" | "zh-TW" | "en") {
            return Err("請選擇清單中的辨識語言。");
        }
        let mut result = Vec::new();
        let mut bytes = 0;
        for line in &self.keyterms {
            let term = line.trim();
            if term.is_empty() { continue; }
            if term.chars().any(char::is_control) || term.chars().count() > 80 {
                return Err("每個詞彙請寫在一行，最多 80 個字。");
            }
            if result.iter().any(|saved| saved == term) { continue; }
            bytes += term.len();
            if result.len() == 32 || bytes > 4096 {
                return Err("最多可儲存 32 個詞彙，合計不超過 4 KiB。");
            }
            result.push(term.to_owned());
        }
        Ok(Self {
            language: self.language,
            keyterms: result,
            hold_delay_ms: crate::claudio_trigger::clamp_delay(self.hold_delay_ms),
            ..self
        })
    }
}

// A future or malformed optional preference must not reset the rest of the installed user's settings.
fn read_claude_dictation<'de, D: Deserializer<'de>>(source: D) -> Result<ClaudeDictation, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(serde_json::from_value::<ClaudeDictation>(value).ok().and_then(|saved| saved.checked().ok()).unwrap_or_default())
}

/// Where recordings are recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// The Whisper program on this computer; nothing is uploaded.
    Local,
    /// Codex's built-in recogniser, through the user's Codex login.
    Codex,
    /// A transcription service that speaks the OpenAI API, with the user's own key.
    Api,
    /// Direct Claude dictation; selecting or storing a preference does not establish availability.
    Claude,
}

/// The engine to run in place of a saved one that this version does not offer. A Claude choice kept
/// from a test build, or from before an upgrade, would otherwise turn every recording into an error;
/// Codex is the usual online engine. The file keeps the saved choice until the user saves another.
fn usable_engine(engine: Engine, claude_available: bool) -> Engine {
    if engine == Engine::Claude && !claude_available { Engine::Codex } else { engine }
}

/// The engine a saved choice runs as in this version.
pub(crate) fn offered_engine(engine: Engine) -> Engine {
    usable_engine(engine, crate::recognise::claude::product_available())
}

/// An engine this version does not know, from a newer version's file, is read as unset
/// so the rest of the user's choices still load.
fn lenient_engine<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Engine>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(source)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

pub const DEFAULT_API_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_API_MODEL: &str = "whisper-1";
pub const DEFAULT_REFINE_URL: &str = "https://api.openai.com/v1";
/// The most characters the user's note to the refinement service may have; the rest is cut off.
pub const LONGEST_REFINE_NOTE: usize = 500;

/// The first 500 characters of a note to the refinement service.
pub fn short_note(note: &str) -> String {
    note.chars().take(LONGEST_REFINE_NOTE).collect()
}

/// A note that is not text reads as empty, and a long one is cut to size, from the file and from the page alike.
fn lenient_note<'de, D: Deserializer<'de>>(source: D) -> Result<String, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(source)?;
    Ok(value.as_ref().and_then(serde_json::Value::as_str).map(short_note).unwrap_or_default())
}

/// The languages refined text may come out in; anything else reads as "as spoken".
pub const REFINE_LANGUAGES: [&str; 3] = ["", "en", "zh-TW"];

fn lenient_language<'de, D: Deserializer<'de>>(source: D) -> Result<String, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(source)?;
    let code = value.as_ref().and_then(serde_json::Value::as_str).unwrap_or_default();
    Ok(if REFINE_LANGUAGES.contains(&code) { code.to_string() } else { String::new() })
}

/// Keys that are not a shortcut this version understands are read as unset, so the rest of the user's choices still load.
fn lenient_hotkey<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Hotkey>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(source)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// Automatic presentation only. The tray can still explicitly retrieve a pending result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FloatVisibility {
    Hidden,
    Always,
    Follow,
    #[default]
    #[serde(other)]
    Brief,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    /// What earlier versions read: true sends recordings to Codex. Kept in step with `engine`
    /// so going back to an earlier version never sends audio to a service the user did not pick.
    pub online: bool,
    /// Where recordings are recognised; None in files from before there was a choice of three.
    #[serde(deserialize_with = "lenient_engine")]
    pub engine: Option<Engine>,
    #[serde(deserialize_with = "read_claude_dictation")]
    pub claude_dictation: ClaudeDictation,
    pub streaming_asr: bool,
    /// The service's address, up to and including the version, such as `https://api.openai.com/v1`.
    pub api_url: String,
    pub api_model: String,
    /// The Whisper model file chosen on this computer; None uses the one installed first.
    pub local_model: Option<String>,
    /// Whether local recognition uses the graphics card, when a program that can is in place.
    pub gpu: bool,
    /// What earlier versions read for the recording shortcut: 3 is Ctrl+Alt, 5 is Alt+Shift, 6 is Ctrl+Shift;
    /// on macOS, Control and Option take the place of Ctrl and Alt. `hotkey` takes its place when set.
    pub modifiers: u32,
    /// What earlier versions read: a Windows virtual key from A to Z, or 0 when the shortcut is off.
    pub record_key: u32,
    /// The recording shortcut, which may be any keys `Hotkey` allows; None in files from before it could.
    #[serde(deserialize_with = "lenient_hotkey")]
    pub hotkey: Option<Hotkey>,
    pub right_alt_tap: bool,
    pub next_voice_script: bool,
    /// Preview text size in points: 18, 20 or 24.
    pub text_size: u32,
    pub float_captions: bool,
    pub float_visibility: FloatVisibility,
    /// Whether a result that was typed or copied is shown briefly in the slim pill before it goes.
    /// Off, the window goes as soon as the result is dealt with. Results that need the user still open.
    pub result_notice: bool,
    pub microphone_id: Option<String>,
    pub microphone_name: Option<String>,
    pub noise_suppression: bool,
    pub auto_insert: bool,
    pub simplified: bool,
    /// Whether recognised speech is corrected with the user's own words.
    pub use_phrases: bool,
    /// Whether the user's "heard → wanted" replacement rules are applied to recognised speech.
    pub use_replacements: bool,
    /// 0 follows the system, 1 is light, 2 is dark.
    pub appearance: u32,
    pub system_accent: bool,
    /// 0 inserts and copies, 1 only copies, 2 only shows the text.
    pub delivery_mode: Option<u32>,
    /// True records while the shortcut is held and sends on release; a quick tap still latches.
    pub hold_to_talk: bool,
    /// Whether hesitation sounds are dropped and punctuation repaired.
    pub tidy: bool,
    /// Whether recent dictations are kept on this computer.
    pub keep_history: bool,
    /// Claude final transcripts require a separate opt-in, including on existing installations.
    pub keep_claude_history: bool,
    /// Whether a word typed with Zhuyin to fix a dictation is used to correct later dictations.
    pub learn_fixes: bool,
    /// Whether recognised text is sent to a language model to be tidied into written text. Off unless the user turns it on.
    pub refine: bool,
    /// The refinement service's address, up to and including the version, such as `https://api.openai.com/v1`.
    pub refine_url: String,
    pub refine_model: String,
    /// What the user adds to the instructions for the refinement service, at most 500 characters.
    #[serde(deserialize_with = "lenient_note")]
    pub refine_note: String,
    /// The language refined text comes out in: "" as spoken, "en" English, "zh-TW" Taiwanese Traditional Chinese.
    #[serde(deserialize_with = "lenient_language")]
    pub refine_language: String,
    /// What the rule for the program being dictated into adds to the instructions, such as a tone. Comes only from
    /// the rule, so it is never saved with the main settings.
    #[serde(skip)]
    pub refine_app_note: String,
    pub(crate) refine_presets: Vec<crate::refine::PromptPreset>,
    pub refine_preset: Option<String>,
    /// Whether Ctrl+Alt+E rewrites the selected text as the user says, with the refinement service. Off unless turned on,
    /// since the selected text is sent.
    pub rewrite_selection: bool,
    /// Whether GitHub is asked once a day for a newer version. Off means no request is made unless the user presses the button.
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            online: false,
            engine: None,
            claude_dictation: ClaudeDictation::default(),
            streaming_asr: false,
            api_url: DEFAULT_API_URL.into(),
            api_model: DEFAULT_API_MODEL.into(),
            local_model: None,
            gpu: false,
            modifiers: 3,
            record_key: u32::from(b'R'),
            hotkey: None,
            right_alt_tap: false,
            next_voice_script: false,
            text_size: 20,
            float_captions: false,
            float_visibility: FloatVisibility::Brief,
            result_notice: true,
            microphone_id: None,
            microphone_name: None,
            noise_suppression: false,
            auto_insert: true,
            simplified: false,
            use_phrases: true,
            use_replacements: true,
            appearance: 0,
            system_accent: false,
            delivery_mode: None,
            hold_to_talk: false,
            tidy: true,
            keep_history: true,
            keep_claude_history: false,
            learn_fixes: true,
            refine: false,
            refine_url: DEFAULT_REFINE_URL.into(),
            refine_model: String::new(),
            refine_note: String::new(),
            refine_language: String::new(),
            refine_app_note: String::new(),
            refine_presets: Vec::new(),
            refine_preset: None,
            rewrite_selection: false,
            check_updates: true,
        }
    }
}

impl Settings {
    pub fn claude_history_enabled(&self) -> bool {
        self.keep_history && self.keep_claude_history
    }

    pub fn segment_dictation(&self, rewriting: bool) -> bool {
        self.streaming_asr && self.engine() == Engine::Codex && !rewriting
    }

    /// The engine in use, reading files from before the choice of three by their `Online` flag.
    pub fn engine(&self) -> Engine {
        self.engine.unwrap_or(if self.online { Engine::Codex } else { Engine::Local })
    }

    /// The recording shortcut, reading files from before any keys could be chosen by their letter and modifier pair.
    pub fn hotkey(&self) -> Hotkey {
        self.hotkey.unwrap_or(Hotkey { modifiers: self.modifiers, key: self.record_key })
    }

    /// The choices as written: the engine named, and `Online` only for Codex. Earlier versions read
    /// the shortcut from `Modifiers` and `RecordKey`; keys they cannot use are written there as Ctrl+Alt+R.
    fn as_saved(&self) -> Self {
        let keys = self.hotkey();
        let (modifiers, record_key) = if keys.fits_earlier_versions() {
            (keys.modifiers, keys.key)
        } else if keys.off() {
            (crate::hotkey::DEFAULT.modifiers, 0)
        } else {
            (crate::hotkey::DEFAULT.modifiers, crate::hotkey::DEFAULT.key)
        };
        Self { online: self.engine() == Engine::Codex, engine: Some(self.engine()), hotkey: Some(keys), modifiers, record_key, ..self.clone() }
    }

    fn file() -> PathBuf {
        crate::paths::data().join("voice-settings.json")
    }

    /// Whether choices have ever been saved on this computer, by this version or an earlier one.
    pub fn saved() -> bool {
        Self::file().exists()
    }

    pub fn load() -> Self {
        crate::paths::storage::text(&Self::file(), crate::paths::storage::SETTINGS)
            .ok()
            .and_then(|text| Self::runtime_choices(&text))
            .unwrap_or_default()
            .with_script(crate::sys::shared_script())
    }

    /// 輸出文字 is one choice shared with the Zhuyin status bar, which stores only its own copy, so that
    /// copy wins over the file when there is one.
    fn with_script(self, shared: Option<bool>) -> Self {
        Self { simplified: shared.unwrap_or(self.simplified), ..self }
    }

    fn runtime_choices(text: &str) -> Option<Self> {
        let mut raw: serde_json::Value = serde_json::from_str(text).ok()?;
        let fields = raw.as_object_mut()?;
        // A malformed optional new field cannot reset legacy choices (notably
        // history off). The editor still rejects an unreadable original.
        for name in ["RightAltTap", "NextVoiceScript"] {
            if fields.get(name).is_some_and(|value| !value.is_boolean()) { fields.remove(name); }
        }
        if fields.get("RefinePreset").is_some_and(|value| !value.is_null()
            && !value.as_str().is_some_and(crate::words::valid_profile_id)) {
            fields.remove("RefinePreset");
        }
        if fields.get("RefinePresets").is_some_and(|value| {
            serde_json::from_value::<Vec<crate::refine::PromptPreset>>(value.clone()).ok()
                .is_none_or(|presets| crate::refine::validate_presets(&presets).is_err())
        }) {
            fields.remove("RefinePresets");
            fields.remove("RefinePreset");
        }
        let mut prefs: Self = serde_json::from_value(raw).ok()?;
        if prefs.next_voice_script && prefs.hotkey() == crate::hotkey::NEXT_SCRIPT {
            prefs.next_voice_script = false;
        }
        prefs.engine = prefs.engine.map(offered_engine);
        prefs.problem().is_none().then_some(prefs)
    }

    /// Why these choices cannot be used, in words for the settings page; None when they are fine.
    pub fn problem(&self) -> Option<String> {
        if self.next_voice_script && self.hotkey() == crate::hotkey::NEXT_SCRIPT {
            return Some("Ctrl+Shift+F12 已指定給語音繁簡快切；請更換錄音鍵。".into());
        }
        if let Err(problem) = crate::refine::validate_presets(&self.refine_presets) {
            return Some(problem);
        }
        if self.refine_preset.as_deref().is_some_and(|id| !crate::words::valid_profile_id(id)) {
            return Some("潤稿模式識別碼無效。".into());
        }
        if let Some(problem) = self.hotkey().problem() {
            return Some(problem);
        }
        if self.rewrite_selection && self.hotkey() == crate::hotkey::REWRITE {
            return Some(format!("{} 用於改寫選取文字，請選其他錄音鍵，或關閉「用語音改寫選取的文字」。", crate::hotkey::REWRITE.label()));
        }
        if !matches!(self.text_size, 18 | 20 | 24) || self.appearance > 2 || self.delivery_mode.is_some_and(|mode| mode > 2) {
            return Some("設定內容不完整，請重新選擇。".into());
        }
        None
    }

    /// A click on a recognition icon is not a settings-form submission. Preserve unknown fields,
    /// do not rebind shortcuts, publish registry settings, or clean up any history/learning data.
    pub fn store_engine(engine: Engine) -> std::io::Result<Self> {
        Self::store_engine_at(&Self::file(), engine)
    }

    fn store_engine_at(file: &std::path::Path, engine: Engine) -> std::io::Result<Self> {
        Self::patch_at(file, |object| {
            object.insert("Engine".into(), serde_json::to_value(engine)?);
            object.insert("Online".into(), (engine == Engine::Codex).into());
            Ok(())
        })
    }

    pub fn store_claude_dictation(choices: ClaudeDictation) -> Result<ClaudeDictation, String> {
        Self::store_claude_dictation_at(&Self::file(), choices)
    }

    fn store_claude_dictation_at(file: &std::path::Path, choices: ClaudeDictation) -> Result<ClaudeDictation, String> {
        let choices = choices.checked()?;
        let saved = Self::patch_at(file, |object| {
            let saved = object.entry("ClaudeDictation").or_insert_with(|| serde_json::json!({}));
            let fields = saved.as_object_mut().ok_or(io::ErrorKind::InvalidData)?;
            let known = serde_json::to_value(choices)?;
            fields.extend(known.as_object().ok_or(io::ErrorKind::InvalidData)?.clone());
            Ok(())
        }).map_err(|_| "無法儲存 Claude 辨識偏好；原有設定未變更。")?;
        Ok(saved.claude_dictation)
    }

    fn patch_at(file: &std::path::Path, patch: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> std::io::Result<()>) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind, Write};
        let bad = || Error::new(ErrorKind::InvalidData, "invalid existing settings");
        let _guard = WRITER.lock().map_err(|_| io::Error::other("settings writer unavailable"))?;
        let (mut doc, _) = Self::read_for_edit(file)?;
        patch(doc.as_object_mut().ok_or_else(bad)?)?;
        let prefs: Self = serde_json::from_value(doc.clone()).map_err(|_| bad())?;
        if prefs.problem().is_some() { return Err(bad()); }
        // This consent-only patch already requires an fsync before replacement. Keep the
        // stronger guarantee; use the same size ceiling as other preference writes.
        let parent = file.parent().ok_or_else(bad)?;
        std::fs::create_dir_all(parent)?;
        let mut draft = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut draft, &doc)?;
        draft.flush()?;
        if draft.as_file().metadata()?.len() > crate::paths::storage::SETTINGS { return Err(bad()); }
        draft.as_file().sync_all()?;
        draft.persist(file)?;
        Ok(prefs)
    }

    /// Use this strict path before changing any live shortcut. The more lenient
    /// load() is only the runtime fallback, never permission to replace a file.
    pub fn load_for_edit() -> io::Result<Self> {
        Self::read_for_edit(&Self::file()).map(|(_, prefs)| prefs.with_script(crate::sys::shared_script()))
    }

    fn read_for_edit(file: &Path) -> io::Result<(serde_json::Value, Self)> {
        use serde_json::Value;
        let raw: Value = match crate::paths::storage::read(file, crate::paths::storage::SETTINGS) {
            Ok(raw) => serde_json::from_slice(&raw)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Value::Object(Default::default()), Self::default())),
            Err(err) => return Err(err),
        };
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "unsupported or invalid stored choices");
        // A newer engine/shortcut must not be silently saved as an older
        // fallback just because this version can still display the settings.
        let fields = raw.as_object().ok_or_else(invalid)?;
        if let Some(engine) = fields.get("Engine").filter(|value| !value.is_null()) {
            serde_json::from_value::<Engine>(engine.clone()).map_err(|_| invalid())?;
        }
        if let Some(keys) = fields.get("Hotkey").filter(|value| !value.is_null()) {
            serde_json::from_value::<Hotkey>(keys.clone()).map_err(|_| invalid())?;
        }
        if let Some(value) = fields.get("ClaudeDictation") {
            serde_json::from_value::<ClaudeDictation>(value.clone()).map_err(|_| invalid())?.checked().map_err(|_| invalid())?;
        }
        let prefs: Self = serde_json::from_value(raw.clone())?;
        if prefs.problem().is_some() { return Err(invalid()); }
        Ok((raw, prefs))
    }

    /// The preference file and the OS have separate failure boundaries.
    pub fn store(&self) -> io::Result<()> {
        if !self.write_file(false)? {
            return Err(io::Error::other("settings readback failed"));
        }
        // An unrelated operation never replaces the script; the status bar may have changed it since.
        crate::sys::share_with_text_service(self.simplified, false, self.appearance)
    }

    /// Err means the replace did not happen; false means it happened but could not be verified.
    pub fn store_file(&self) -> io::Result<bool> {
        self.write_file(true)
    }

    fn write_file(&self, from_settings_page: bool) -> io::Result<bool> {
        let _guard = WRITER.lock().map_err(|_| io::Error::other("settings writer unavailable"))?;
        self.store_file_at(&Self::file(), from_settings_page)
    }

    fn store_file_at(&self, file: &Path, from_settings_page: bool) -> io::Result<bool> {
        use serde_json::Value;
        let (mut stored, before) = Self::read_for_edit(file)?;
        let mut form = self.as_saved();
        // The form is not a provider-consent change: only save_claude_dictation owns those keys.
        form.claude_dictation = before.claude_dictation.clone();
        if !from_settings_page {
            // An unrelated operation (e.g. deleting a model) may hold an older settings snapshot.
            form.simplified = before.simplified;
            form.keep_history = before.keep_history;
            form.keep_claude_history = before.keep_claude_history;
            form.right_alt_tap = before.right_alt_tap;
            form.next_voice_script = before.next_voice_script;
            form.float_visibility = before.float_visibility;
            form.refine_presets = before.refine_presets.clone();
            form.refine_preset = before.refine_preset.clone();
        }
        if before.claude_history_enabled() != form.claude_history_enabled() {
            crate::history::invalidate_claude();
        }
        // Patch known fields into the file; never expose additional on-disk fields to the webview.
        fn update(old: &mut Value, value: Value) {
            match (old, value) {
                (Value::Object(old), Value::Object(next)) => {
                    for (key, value) in next { update(old.entry(key).or_insert(Value::Null), value); }
                }
                (slot, value) => *slot = value,
            }
        }
        update(&mut stored, serde_json::to_value(form)?);
        use crate::paths::storage;
        storage::replace(file, storage::SETTINGS, |out| Ok(serde_json::to_writer(out, &stored)?))?;
        Ok(storage::read(file, storage::SETTINGS).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok()).as_ref() == Some(&stored))
    }

    pub fn mode(&self) -> Mode {
        match self.delivery_mode {
            Some(0) => Mode::Insert,
            Some(1) => Mode::Copy,
            Some(_) => Mode::Preview,
            None if self.auto_insert => Mode::Insert,
            None => Mode::Preview,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_policy_upgrades_without_changing_captions_or_allowing_a_stale_write() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"FloatCaptions":true}"#).unwrap();
        let stale = Settings::read_for_edit(&file).unwrap().1;
        assert_eq!(stale.float_visibility, FloatVisibility::Brief);
        for mode in [FloatVisibility::Hidden, FloatVisibility::Always, FloatVisibility::Brief, FloatVisibility::Follow] {
            assert!(Settings { float_visibility: mode, ..stale.clone() }.store_file_at(&file, true).unwrap());
            assert!(stale.store_file_at(&file, false).unwrap());
            let prefs = Settings::read_for_edit(&file).unwrap().1;
            assert_eq!(prefs.float_visibility, mode);
            assert!(prefs.float_captions);
        }
    }

    #[test]
    fn the_script_chosen_on_the_status_bar_wins_over_the_file() {
        let file = Settings::default();
        assert!(!file.clone().with_script(None).simplified);
        assert!(file.with_script(Some(true)).simplified);
        let file = Settings { simplified: true, ..Settings::default() };
        assert!(file.clone().with_script(None).simplified);
        assert!(!file.with_script(Some(false)).simplified);
    }

    #[test]
    fn only_the_settings_page_changes_the_stored_script() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let stale = Settings::default();
        assert!(Settings { simplified: true, ..stale.clone() }.store_file_at(&file, true).unwrap());
        assert!(stale.store_file_at(&file, false).unwrap());
        assert!(Settings::read_for_edit(&file).unwrap().1.simplified);
        assert!(stale.store_file_at(&file, true).unwrap());
        assert!(!Settings::read_for_edit(&file).unwrap().1.simplified);
    }

    #[test]
    fn scoped_and_general_saves_preserve_unknown_claude_fields_and_consent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let raw = serde_json::json!({"Engine":"codex","KeepHistory":true,"KeepClaudeHistory":false,
            "ClaudeDictation":{"language":"en","Future":17,"use_claude_login":false}});
        std::fs::write(&file, raw.to_string()).unwrap();
        let stale = Settings::read_for_edit(&file).unwrap().1;
        let choice = ClaudeDictation { use_claude_login: true, language: "zh-TW".into(), ..Default::default() };
        Settings::store_claude_dictation_at(&file, choice).unwrap();
        let prefs = Settings { keep_claude_history: true, ..stale.clone() };
        assert!(prefs.store_file_at(&file, true).unwrap());
        assert!(stale.store_file_at(&file, false).unwrap());
        let (raw, final_prefs) = Settings::read_for_edit(&file).unwrap();
        assert_eq!(raw["ClaudeDictation"]["Future"], 17);
        assert!(final_prefs.claude_dictation.use_claude_login && final_prefs.claude_history_enabled());
        assert_eq!(final_prefs.claude_dictation.language, "zh-TW");
        let damaged = r#"{"ClaudeDictation":{"trigger_key":"new-unknown-key"}}"#;
        std::fs::write(&file, damaged).unwrap();
        assert!(Settings::store_engine_at(&file, Engine::Local).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged);
    }

    #[test]
    fn old_history_preference_is_not_consent_for_claude() {
        let legacy: Settings = serde_json::from_str(r#"{"KeepHistory":true}"#).unwrap();
        assert!(legacy.keep_history);
        assert!(!legacy.claude_history_enabled());
        let yes = Settings { keep_claude_history: true, ..legacy };
        assert!(yes.claude_history_enabled());
        assert!(!Settings { keep_history: false, ..yes }.claude_history_enabled());
    }

    #[test]
    fn r05_oversize_settings_remain_untouched_instead_of_becoming_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        // The Windows append-only handle cannot resize an existing file.
        // Build an oversized but otherwise valid JSON fixture and close it before editing.
        let mut oversized = vec![b' '; crate::paths::storage::SETTINGS as usize + 1];
        oversized[..2].copy_from_slice(b"{}");
        std::fs::write(&file, &oversized).unwrap();
        assert_eq!(Settings::read_for_edit(&file).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(Settings::default().store_file_at(&file, true).is_err());
        assert_eq!(std::fs::metadata(&file).unwrap().len(), crate::paths::storage::SETTINGS + 1);
    }

    #[test]
    fn save_preserves_future_fields_and_refuses_damaged_settings() {
        let dir = std::env::temp_dir().join(format!("tingzi-save-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("voice.json");
        std::fs::write(&file, r#"{"Future":[1,{"name":"甲"}],"Hotkey":{"Modifiers":3,"Key":82,"FutureKey":5}}"#).unwrap();
        assert!(Settings::default().store_file_at(&file, true).unwrap());
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["Future"][1]["name"], "甲");
        assert_eq!(saved["Hotkey"]["FutureKey"], 5);
        for broken in ["{", "[]", r#"{"KeepHistory":"yes"}"#, r#"{"Engine":"future-provider"}"#, r#"{"Hotkey":{"FutureChord":[1,2]}}"#] {
            std::fs::write(&file, broken).unwrap();
            assert!(Settings::read_for_edit(&file).is_err());
            assert!(Settings::default().store_file_at(&file, true).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        }
        std::fs::remove_file(file).unwrap();
        assert!(Settings::default().store_file_at(&dir, true).is_err());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn noise_suppression_defaults_off_and_survives_saving() {
        let older: Settings = serde_json::from_str(r#"{"Online":true}"#).unwrap();
        assert!(!older.noise_suppression);
        let enabled = Settings { noise_suppression: true, ..older };
        let saved = serde_json::to_string(&enabled.as_saved()).unwrap();
        assert!(serde_json::from_str::<Settings>(&saved).unwrap().noise_suppression);
    }

    #[test]
    fn streaming_asr_is_opt_in_for_codex_dictation_only() {
        let older: Settings = serde_json::from_str(r#"{"Online":true}"#).unwrap();
        assert!(!older.streaming_asr);
        assert!(!older.segment_dictation(false));
        let enabled: Settings = serde_json::from_str(r#"{"StreamingAsr":true,"Engine":"codex"}"#).unwrap();
        assert!(enabled.segment_dictation(false));
        assert!(!enabled.segment_dictation(true));
        assert_eq!(serde_json::to_value(enabled.as_saved()).unwrap()["StreamingAsr"], true);
        for engine in [Engine::Local, Engine::Api] {
            assert!(!Settings { engine: Some(engine), ..enabled.clone() }.segment_dictation(false));
        }
    }

    #[test]
    fn saved_file_is_understood() {
        let saved: Settings = serde_json::from_str(
            r#"{"Online":true,"Modifiers":6,"RecordKey":84,"TextSize":24,"MicrophoneName":"耳機","Simplified":true,"DeliveryMode":1,"Valid":true,"Gesture":"Ctrl+Shift+T"}"#,
        )
        .unwrap();
        assert_eq!((saved.modifiers, saved.record_key, saved.simplified, saved.online), (6, 84, true, true));
        assert_eq!(saved.mode(), Mode::Copy);
        let [control, _, shift, _] = crate::sys::MODIFIER_KEYS;
        assert_eq!(saved.hotkey().label(), format!("{control}+{shift}+T"));
        assert_eq!(saved.problem(), None);
        assert!(saved.use_phrases);
        assert_eq!(saved.engine(), Engine::Codex);
    }

    #[test]
    fn a_saved_claude_choice_runs_codex_while_claude_is_not_offered() {
        assert_eq!(usable_engine(Engine::Claude, false), Engine::Codex);
        assert_eq!(usable_engine(Engine::Claude, true), Engine::Claude);
        for engine in [Engine::Local, Engine::Codex, Engine::Api] {
            assert_eq!(usable_engine(engine, false), engine);
        }
        // An upgrade from a Claude test build: the file says Claude, the recording uses Codex,
        // and the rest of the user's choices load unchanged.
        let prefs = Settings::runtime_choices(r#"{"Engine":"claude","Online":false,"KeepHistory":false}"#).unwrap();
        assert!(!crate::recognise::claude::product_available());
        assert_eq!(prefs.engine(), Engine::Codex);
        assert!(!prefs.keep_history);
        assert_eq!(Settings::runtime_choices(r#"{"Engine":"local"}"#).unwrap().engine(), Engine::Local);
    }

    #[test]
    fn engine_icon_persists_only_the_choice_and_never_overwrites_invalid_state() {
        let t=tempfile::tempdir().unwrap();
        let file=t.path().join("settings.json");
        std::fs::write(&file, br#"{"Engine":"codex","Online":true,"KeepHistory":false,"FutureChoice":{"value":7}}"#).unwrap();
        let prefs=Settings::store_engine_at(&file, Engine::Claude).unwrap();
        assert_eq!(prefs.engine(),Engine::Claude);
        let raw:serde_json::Value=serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(raw,serde_json::json!({"Engine":"claude","Online":false,"KeepHistory":false,"FutureChoice":{"value":7}}));
        std::fs::write(&file,b"broken").unwrap();
        assert!(Settings::store_engine_at(&file,Engine::Codex).is_err());
        assert_eq!(std::fs::read(&file).unwrap(),b"broken");
    }

    #[test]
    fn saving_claude_preferences_preserves_other_settings_and_the_current_engine() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let old = serde_json::json!({"Engine":"codex","Online":true,"FutureKey":[3],"RefineLanguage":"en"});
        std::fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
        let choices = ClaudeDictation { language: "zh-TW".into(), keyterms: [" 台大醫院 ", "TNF-α inhibitor", "台大醫院", "", "🧪"]
            .into_iter().map(str::to_owned).collect(), sound: false, ..Default::default() };
        let saved = Settings::store_claude_dictation_at(&file, choices).unwrap();
        assert_eq!(saved.keyterms, ["台大醫院", "TNF-α inhibitor", "🧪"]);
        let mut raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(serde_json::from_value::<Settings>(raw.clone()).unwrap().claude_dictation, saved);
        raw.as_object_mut().unwrap().remove("ClaudeDictation");
        assert_eq!(raw, old);
    }

    #[test]
    fn damaged_new_choices_do_not_reenable_legacy_history_or_overwrite_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("voice-settings.json");
        let bytes = r#"{"KeepHistory":false,"RefinePreset":{},"RightAltTap":"unexpected","RefinePresets":[{"Id":"shared","Name":"one","Note":"","Language":""},{"Id":"shared","Name":"two","Note":"","Language":""}]}"#;
        std::fs::write(&file, bytes).unwrap();
        let effective = Settings::runtime_choices(bytes).unwrap();
        assert!(!effective.keep_history && !effective.right_alt_tap);
        assert!(effective.refine_preset.is_none() && effective.refine_presets.is_empty());
        assert!(Settings::read_for_edit(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes);
    }

    #[test]
    fn earlier_preferences_keep_optional_shortcuts_off() {
        let prefs: Settings = serde_json::from_str(r#"{"RecordKey":82,"Modifiers":3}"#).unwrap();
        assert!(!prefs.right_alt_tap && !prefs.next_voice_script);
        assert!(prefs.refine_presets.is_empty() && prefs.refine_preset.is_none());
        let reserved = Settings { hotkey: Some(crate::hotkey::NEXT_SCRIPT), ..prefs };
        assert_eq!(reserved.problem(), None);
        assert!(Settings { next_voice_script: true, ..reserved }.problem().is_some());
    }

    #[test]
    fn the_consent_to_use_claude_code_s_login_is_stored_like_the_other_choices() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, br#"{"Engine":"codex","Online":true}"#).unwrap();
        let saved = Settings::store_claude_dictation_at(
            &file,
            ClaudeDictation { use_claude_login: true, ..Default::default() },
        )
        .unwrap();
        assert!(saved.use_claude_login);
        let read = serde_json::from_slice::<Settings>(&std::fs::read(&file).unwrap()).unwrap();
        assert!(read.claude_dictation.use_claude_login);
        // Turning it back off is stored too; nothing remembers the first yes.
        Settings::store_claude_dictation_at(
            &file,
            ClaudeDictation { use_claude_login: false, ..saved },
        )
        .unwrap();
        let off = serde_json::from_slice::<Settings>(&std::fs::read(&file).unwrap()).unwrap();
        assert!(!off.claude_dictation.use_claude_login);
    }

    #[test]
    fn claudio_choices_default_like_claudio_and_keep_the_delay_on_its_slider() {
        let saved: Settings = serde_json::from_str(r#"{"ClaudeDictation":{"language":"en"}}"#).unwrap();
        let claude = &saved.claude_dictation;
        assert!(claude.sound);
        assert_eq!((claude.trigger_key, claude.trigger_mode, claude.hold_delay_ms), (None, crate::claudio_trigger::Mode::Hold, 200));
        // An install from before the consent switch has no key for it, and stays off: nothing
        // already saved, least of all the engine choice, can stand in for that consent.
        assert!(!claude.use_claude_login);
        let read: Settings = serde_json::from_str(
            r#"{"ClaudeDictation":{"sound":false,"trigger_key":"f13","trigger_mode":"toggle","hold_delay_ms":5}}"#,
        ).unwrap();
        let claude = &read.claude_dictation;
        assert_eq!(
            (claude.sound, claude.trigger_key, claude.trigger_mode, claude.hold_delay_ms),
            (false, Some(crate::claudio_trigger::Key::F13), crate::claudio_trigger::Mode::Toggle, 50)
        );
    }

    #[test]
    fn invalid_claude_preferences_do_not_change_the_file_or_reset_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let old = br#"{"Engine":"codex","ClaudeDictation":{"keyterms":false}}"#;
        std::fs::write(&file, old).unwrap();
        let prefs: Settings = serde_json::from_slice(old).unwrap();
        assert_eq!(prefs.engine(), Engine::Codex);
        assert_eq!(prefs.claude_dictation, ClaudeDictation::default());
        for (lang, terms) in [
            ("auto?", vec![]), ("", vec!["ab\ncd".into()]),
            ("", vec!["字".repeat(81)]), ("", (0..33).map(|n| n.to_string()).collect()),
            ("", (0..20).map(|n| format!("{n}{}", "字".repeat(78))).collect()),
        ] {
            assert!(Settings::store_claude_dictation_at(&file, ClaudeDictation { language: lang.into(), keyterms: terms, ..Default::default() }).is_err());
            assert_eq!(std::fs::read(&file).unwrap(), old);
        }
    }

    #[test]
    fn the_engine_follows_older_files_and_survives_newer_ones() {
        let local: Settings = serde_json::from_str(r#"{"Online":false,"RecordKey":84}"#).unwrap();
        assert_eq!(local.engine(), Engine::Local);
        let chosen: Settings = serde_json::from_str(r#"{"Online":false,"Engine":"api","ApiModel":"m"}"#).unwrap();
        assert_eq!((chosen.engine(), chosen.api_model.as_str()), (Engine::Api, "m"));
        // An engine from a newer version leaves the other choices in place.
        let newer: Settings = serde_json::from_str(r#"{"Online":true,"Engine":"someday","RecordKey":84}"#).unwrap();
        assert_eq!((newer.engine(), newer.record_key), (Engine::Codex, 84));
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!((defaults.api_url.as_str(), defaults.engine()), (DEFAULT_API_URL, Engine::Local));
    }

    #[test]
    fn only_codex_is_written_as_online() {
        for (engine, online) in [(Engine::Api, false), (Engine::Codex, true), (Engine::Local, false)] {
            let prefs = Settings { engine: Some(engine), online: !online, ..Settings::default() };
            let back: Settings = serde_json::from_str(&serde_json::to_string(&prefs.as_saved()).unwrap()).unwrap();
            assert_eq!((back.online, back.engine()), (online, engine));
        }
    }

    #[test]
    fn older_file_keeps_inserting() {
        let saved: Settings = serde_json::from_str(r#"{"Online":false,"Modifiers":3,"RecordKey":82,"TextSize":20}"#).unwrap();
        assert_eq!(saved.mode(), Mode::Insert);
        // Files saved before replacement rules existed turn them on.
        assert!(saved.use_replacements);
        let preview: Settings = serde_json::from_str(r#"{"AutoInsert":false}"#).unwrap();
        assert_eq!(preview.mode(), Mode::Preview);
    }

    #[test]
    fn the_output_language_is_kept_and_an_unknown_one_reads_as_spoken() {
        let english: Settings = serde_json::from_str(r#"{"RefineLanguage":"en"}"#).unwrap();
        assert_eq!(english.refine_language, "en");
        let odd: Settings = serde_json::from_str(r#"{"RefineLanguage":"klingon"}"#).unwrap();
        assert_eq!(odd.refine_language, "");
        let older: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(older.refine_language, "");
        // A program's note is never written to the settings file.
        let with_note = Settings { refine_app_note: "口語".into(), ..Settings::default() };
        assert!(!serde_json::to_string(&with_note).unwrap().contains("口語"));
    }

    #[test]
    fn refinement_choices_survive_saving_and_older_files_leave_it_off() {
        let older: Settings = serde_json::from_str(r#"{"Online":false,"RecordKey":82,"Tidy":true}"#).unwrap();
        assert_eq!((older.refine, older.refine_url.as_str(), older.refine_model.as_str(), older.refine_note.as_str()), (false, DEFAULT_REFINE_URL, "", ""));
        let chosen = Settings { refine: true, refine_url: "http://localhost:11434/v1".into(), refine_model: "qwen2.5".into(), refine_note: "用詞正式".into(), ..Settings::default() };
        let written = serde_json::to_string(&chosen.as_saved()).unwrap();
        assert!(written.contains(r#""Refine":true"#) && written.contains(r#""RefineUrl":"http://localhost:11434/v1""#));
        assert!(written.contains(r#""RefineModel":"qwen2.5""#) && written.contains(r#""RefineNote":"用詞正式""#));
        let back: Settings = serde_json::from_str(&written).unwrap();
        assert_eq!(back, chosen.as_saved());
        assert_eq!(back.problem(), None);
    }

    #[test]
    fn a_long_note_is_cut_and_a_strange_one_is_dropped() {
        let long = "字".repeat(LONGEST_REFINE_NOTE + 20);
        let saved: Settings = serde_json::from_str(&format!(r#"{{"RefineNote":"{long}","RecordKey":84}}"#)).unwrap();
        assert_eq!((saved.refine_note.chars().count(), saved.record_key), (LONGEST_REFINE_NOTE, 84));
        let odd: Settings = serde_json::from_str(r#"{"RefineNote":7,"RecordKey":84}"#).unwrap();
        assert_eq!((odd.refine_note.as_str(), odd.record_key), ("", 84));
        let empty: Settings = serde_json::from_str(r#"{"RefineNote":null}"#).unwrap();
        assert_eq!(empty.refine_note, "");
    }

    #[test]
    fn files_from_before_the_update_check_have_it_on() {
        let earlier: Settings = serde_json::from_str(r#"{"RecordKey":84}"#).unwrap();
        assert!(earlier.check_updates);
        let off: Settings = serde_json::from_str(r#"{"CheckUpdates":false}"#).unwrap();
        assert!(!off.check_updates);
    }

    #[test]
    fn any_keys_are_kept_and_earlier_versions_still_get_a_shortcut() {
        use crate::hotkey::{Hotkey, SHIFT};
        let f9 = Hotkey { modifiers: 0, key: 0x78 };
        let written = serde_json::to_string(&Settings { hotkey: Some(f9), ..Settings::default() }.as_saved()).unwrap();
        assert!(written.contains(r#""Hotkey":{"Modifiers":0,"Key":120}"#) && written.contains(r#""Modifiers":3,"RecordKey":82"#));
        let back: Settings = serde_json::from_str(&written).unwrap();
        assert_eq!((back.hotkey(), back.problem()), (f9, None));
        // A shortcut earlier versions can use is written for them as it is.
        let letter = Hotkey { modifiers: 6, key: u32::from(b'T') };
        let written = serde_json::to_string(&Settings { hotkey: Some(letter), ..Settings::default() }.as_saved()).unwrap();
        assert!(written.contains(r#""Modifiers":6,"RecordKey":84"#));
        // Turned off stays off for them too.
        let off = Settings { hotkey: Some(Hotkey { modifiers: 0, key: 0 }), ..Settings::default() }.as_saved();
        assert_eq!((off.modifiers, off.record_key), (3, 0));
        // Keys this version cannot use are ignored, keeping the earlier choice and everything else.
        let odd: Settings = serde_json::from_str(r#"{"Hotkey":"F9","Modifiers":5,"RecordKey":81,"Tidy":false}"#).unwrap();
        assert_eq!((odd.hotkey(), odd.tidy), (Hotkey { modifiers: 5, key: 81 }, false));
        let letter_alone = Settings { hotkey: Some(Hotkey { modifiers: SHIFT, key: u32::from(b'R') }), ..Settings::default() };
        assert!(letter_alone.problem().is_some());
    }

    #[test]
    fn the_draft_shortcut_cannot_be_the_record_key() {
        let clash = Settings { modifiers: 3, record_key: u32::from(b'V'), ..Settings::default() };
        assert!(clash.problem().is_some());
        assert_eq!(Settings { modifiers: 6, record_key: u32::from(b'V'), ..Settings::default() }.problem(), None);
        assert_eq!(Settings { record_key: 0, ..Settings::default() }.hotkey().label(), "停用");
        assert!(Settings { modifiers: 5, record_key: u32::from(b'Z'), ..Settings::default() }.problem().is_some());
    }
}

/// Windows can hold the settings file open while another process renames onto it. That is the
/// one platform where the replacement is denied instead of silently truncating, so the guard is
/// only provable there.
#[cfg(all(test, windows))]
mod windows_locked_file {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_locked_settings_file_is_refused_then_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let initial = r#"{"RecordKey":84,"Engine":"local","Future":"保留"}"#;
        std::fs::write(&file, initial).unwrap();
        let next = Settings { record_key: 82, ..Settings::default() };
        // FILE_SHARE_READ alone: the preflight read still works, the rename onto it does not.
        let lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert_eq!(Settings::read_for_edit(&file).unwrap().1.record_key, 84);
        let failure = next.store_file_at(&file, true).expect_err("a locked destination must refuse replacement");
        assert!(matches!(failure.raw_os_error(), Some(5 | 32)), "expected a Windows lock denial, got {failure}");
        assert_eq!(std::fs::read(&file).unwrap(), initial.as_bytes());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "the failed draft must be gone");
        drop(lock);

        assert!(next.store_file_at(&file, true).unwrap());
        let (raw, reread) = Settings::read_for_edit(&file).unwrap();
        assert_eq!(reread.record_key, 82);
        assert_eq!(raw["Future"], "保留");
    }
}
