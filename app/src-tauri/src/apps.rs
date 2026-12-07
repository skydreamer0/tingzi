//! Per-program rules: a terminal, a code editor or a chat box wants different handling than a document.
//!
//! A rule names a program by its file name and overrides some of the main choices while dictating into it.
//! Anything a rule leaves out follows the main settings.

use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use std::{io, path::{Path, PathBuf}};
use crate::paths::storage;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct AppRule {
    /// The program's file name, such as Code.exe, or Safari.app on macOS; compared without regard to case.
    pub program: String,
    pub tidy: Option<bool>,
    pub simplified: Option<bool>,
    /// 0 inserts and copies, 1 only copies, 2 only shows the text.
    pub delivery_mode: Option<u32>,
    /// Chat boxes and search fields do not want a sentence's closing 「。」.
    pub drop_final_stop: bool,
    /// Whether text is refined here: false keeps a terminal's or code editor's text away from the service;
    /// true refines here only when the main settings have the service filled in.
    pub refine: Option<bool>,
    /// What refinement is asked to do here besides tidying, such as the tone: casual for a chat, formal for mail.
    pub refine_note: String,
    /// The language refined text comes out in here; None follows the main settings. Codes as in the main settings.
    pub refine_language: Option<String>,
    pub refine_preset: Option<String>,
    /// None follows the full list of enabled categories; Some([]) selects only ungrouped terms.
    pub voice_word_categories: Option<Vec<String>>,
    /// Only the installed Windows Zhuyin service consumes this field.
    pub english_lock: bool,
}

/// The most characters a program's note may have.
pub const LONGEST_NOTE: usize = 200;

pub fn own_file() -> PathBuf {
    crate::paths::data().join("app-rules.json")
}

/// Rules without a program are dropped, and an unknown delivery mode falls back to the main setting.
pub(crate) fn cleaned(rules: Vec<AppRule>) -> Vec<AppRule> {
    let mut kept: Vec<AppRule> = Vec::new();
    for mut rule in rules {
        rule.program = rule.program.trim().to_string();
        rule.delivery_mode = rule.delivery_mode.filter(|mode| *mode <= 2);
        rule.refine_note = rule.refine_note.trim().chars().take(LONGEST_NOTE).collect();
        rule.refine_language = rule.refine_language.filter(|code| crate::settings::REFINE_LANGUAGES.contains(&code.as_str()));
        if rule.program.is_empty() {
            continue;
        }
        // One rule per program; the later one wins.
        kept.retain(|have| have.program.to_lowercase() != rule.program.to_lowercase());
        kept.push(rule);
    }
    kept
}

#[cfg(test)]
fn load(file: &Path) -> Vec<AppRule> {
    editable(file).unwrap_or_default()
}

pub(crate) fn editable(file: &Path) -> io::Result<Vec<AppRule>> {
    match storage::read(file, storage::SETTINGS) {
        Ok(bytes) => Ok(cleaned(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Replaces the file in one step, so a crash never leaves half a list.
pub fn save(file: &Path, rules: &[AppRule]) -> std::io::Result<()> {
    editable(file)?;
    storage::replace(file, storage::SETTINGS, |out| {
        serde_json::to_writer_pretty(out, &cleaned(rules.to_vec())).map_err(io::Error::from)
    })
}

pub(crate) fn sync_english_lock(rules: &[AppRule]) -> io::Result<()> {
    if crate::sys::PLATFORM != "windows" { return Ok(()); }
    crate::sys::set_english_lock_programs(&english_lock_programs(rules))
}

fn english_lock_programs(rules: &[AppRule]) -> Vec<String> {
    rules.iter().filter(|rule| rule.english_lock).map(|rule| rule.program.clone()).collect()
}

/// Delivery may keep an old Prompt, but not an old consent or an old destination.
pub(crate) fn permits_text_request(captured: &Settings, latest: &Settings, rule: Option<&AppRule>, rewriting: bool) -> bool {
    let opt_in = if rewriting { latest.rewrite_selection } else { rule.and_then(|rule| rule.refine).unwrap_or(latest.refine) };
    opt_in && captured.refine_url == latest.refine_url && captured.refine_model == latest.refine_model
}

pub(crate) fn validate_profiles(rules: &[AppRule]) -> Result<(), String> {
    if rules.iter().any(|rule| rule.refine_preset.as_deref().is_some_and(|id| !crate::words::valid_profile_id(id))
        || rule.voice_word_categories.as_ref().is_some_and(|ids| ids.len() > 32
            || ids.iter().any(|id| !crate::words::valid_profile_id(id)))) {
        return Err("選用的潤稿模式或語音熱詞分類無效。".into());
    }
    Ok(())
}

/// The rule for a program file name, if the user made one.
pub fn find<'a>(rules: &'a [AppRule], program: &str) -> Option<&'a AppRule> {
    let program = program.to_lowercase();
    rules.iter().find(|rule| rule.program.to_lowercase() == program)
}

/// The main choices with the rule's overrides on top.
pub fn effective(prefs: &Settings, rule: Option<&AppRule>) -> Settings {
    let mut choice = prefs.clone();
    let preset = rule.and_then(|it| it.refine_preset.as_deref()).or(prefs.refine_preset.as_deref());
    // An explicitly missing app preset uses the original global note and
    // language, not a different named preset. The app's explicit language
    // and note retain their legacy effect.
    crate::refine::apply_preset(&mut choice, &prefs.refine_presets, preset);
    let Some(rule) = rule else { return choice };
    Settings {
        tidy: rule.tidy.unwrap_or(prefs.tidy),
        simplified: rule.simplified.unwrap_or(prefs.simplified),
        delivery_mode: rule.delivery_mode.or(prefs.delivery_mode),
        refine: rule.refine.unwrap_or(prefs.refine),
        refine_language: rule.refine_language.clone().unwrap_or_else(|| choice.refine_language.clone()),
        refine_app_note: rule.refine_note.clone(),
        ..choice
    }
}

/// The last step of a dictation: takes off a closing 「。」 when the rule asks for that.
pub fn finish(text: &str, rule: Option<&AppRule>) -> String {
    match rule {
        Some(rule) if rule.drop_final_stop => {
            let text = text.trim_end();
            text.strip_suffix('。').unwrap_or(text).trim_end().to_string()
        }
        _ => text.to_string(),
    }
}

pub use crate::sys::program;

/// The programs that have a window on screen now, so the user can pick one by name. Leaves this app out.
pub fn running() -> Vec<String> {
    let mut names: Vec<String> = crate::sys::processes_on_screen().into_iter().filter(|process| *process != std::process::id()).filter_map(program).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(program: &str) -> AppRule {
        AppRule { program: program.into(), ..AppRule::default() }
    }

    #[test]
    fn a_rule_is_found_by_file_name_in_any_case() {
        let rules = [rule("Code.exe"), rule("WindowsTerminal.exe")];
        assert_eq!(find(&rules, "code.EXE").map(|found| found.program.as_str()), Some("Code.exe"));
        assert!(find(&rules, "Code").is_none());
        assert!(find(&[], "Code.exe").is_none());
    }

    #[test]
    fn overrides_replace_only_what_the_rule_sets() {
        let prefs = Settings { tidy: true, simplified: false, delivery_mode: Some(0), keep_history: false, ..Settings::default() };
        assert_eq!(effective(&prefs, None), prefs);
        assert_eq!(effective(&prefs, Some(&rule("Code.exe"))), prefs);
        let chat = AppRule { tidy: Some(false), simplified: Some(true), delivery_mode: Some(1), ..rule("LINE.exe") };
        let changed = effective(&prefs, Some(&chat));
        assert_eq!((changed.tidy, changed.simplified, changed.delivery_mode), (false, true, Some(1)));
        assert_eq!(changed.mode(), crate::deliver::Mode::Copy);
        assert!(!changed.keep_history);
    }

    #[test]
    fn a_rule_sets_the_tone_and_language_of_refinement() {
        let prefs = Settings { refine_note: "用詞正式".into(), refine_language: "".into(), ..Settings::default() };
        let chat = AppRule { refine_note: "口語、輕鬆".into(), refine_language: Some("en".into()), ..rule("LINE.exe") };
        let here = effective(&prefs, Some(&chat));
        assert_eq!((here.refine_note.as_str(), here.refine_app_note.as_str(), here.refine_language.as_str()), ("用詞正式", "口語、輕鬆", "en"));
        let english = Settings { refine_language: "en".into(), ..Settings::default() };
        assert_eq!(effective(&english, Some(&rule("Code.exe"))).refine_language, "en");
        // An unknown language follows the main settings, and a long note is cut to size.
        let odd = cleaned(vec![AppRule { refine_language: Some("klingon".into()), refine_note: "長".repeat(300), ..rule("a.exe") }]);
        assert_eq!((odd[0].refine_language.clone(), odd[0].refine_note.chars().count()), (None, LONGEST_NOTE));
    }

    #[test]
    fn named_modes_preserve_per_app_language_and_fall_back_when_missing() {
        let global = crate::refine::PromptPreset { id: "plain".into(), name: "口語".into(),
            note: "精簡".into(), language: "".into() };
        let app = crate::refine::PromptPreset { id: "business".into(), name: "商務".into(),
            note: "正式".into(), language: "en".into() };
        let prefs = Settings { refine_preset: Some(global.id.clone()), refine_presets: vec![global, app],
            refine_note: "舊說明".into(), ..Settings::default() };
        let terminal = AppRule { refine: Some(false), refine_preset: Some("business".into()),
            refine_language: Some("zh-TW".into()), ..rule("Code.exe") };
        let local = effective(&prefs, Some(&terminal));
        assert_eq!((&*local.refine_note, &*local.refine_language, local.refine), ("正式", "zh-TW", false));
        assert_eq!(effective(&prefs, None).refine_note, "精簡");
        let stale = AppRule { refine_preset: Some("missing".into()), ..terminal };
        assert_eq!(effective(&prefs, Some(&stale)).refine_note, "舊說明");
    }

    #[test]
    fn a_case_insensitive_later_rule_wins_for_english_lock_too() {
        let rules = cleaned(vec![AppRule { english_lock: true, ..rule("Code.exe") }, rule("code.exe")]);
        assert!(english_lock_programs(&rules).is_empty());
        assert_eq!(rules, vec![rule("code.exe")]);
    }

    #[test]
    fn an_older_round_cannot_send_after_text_permission_or_destination_changes() {
        let agreed = Settings { refine: true, rewrite_selection: true, refine_model: "model".into(), ..Settings::default() };
        let withdrawn = Settings { refine: false, rewrite_selection: false, ..agreed.clone() };
        assert!(!permits_text_request(&agreed, &withdrawn, None, false));
        assert!(!permits_text_request(&agreed, &withdrawn, None, true));
        assert!(!permits_text_request(&agreed, &agreed, Some(&AppRule { refine: Some(false), ..rule("Code.exe") }), false));
        assert!(!permits_text_request(&agreed, &Settings { refine_model: "other".into(), ..agreed.clone() }, None, false));
        assert!(permits_text_request(&agreed, &Settings { refine_note: "new".into(), ..agreed.clone() }, None, false));
    }

    #[test]
    fn older_app_rules_keep_new_options_off_and_corrupt_files_are_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("app-rules.json");
        std::fs::write(&file, r#"[{"Program":"Code.exe","Refine":false}]"#).unwrap();
        let loaded = editable(&file).unwrap();
        assert!(loaded[0].voice_word_categories.is_none() && loaded[0].refine_preset.is_none());
        assert!(!loaded[0].english_lock);
        std::fs::write(&file, b"{invalid").unwrap();
        assert!(save(&file, &loaded).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{invalid");
    }

    #[test]
    fn a_rule_can_turn_refinement_off_or_on() {
        let on = Settings { refine: true, refine_model: "m".into(), ..Settings::default() };
        let off = Settings { refine: false, ..on.clone() };
        let terminal = AppRule { refine: Some(false), ..rule("WindowsTerminal.exe") };
        let mail = AppRule { refine: Some(true), ..rule("OUTLOOK.EXE") };
        assert!(!effective(&on, Some(&terminal)).refine);
        assert!(effective(&off, Some(&mail)).refine);
        assert!(effective(&on, Some(&rule("Code.exe"))).refine);
        assert!(!effective(&off, Some(&rule("Code.exe"))).refine);
        // Everything else about the service still comes from the main settings.
        assert_eq!(effective(&off, Some(&mail)).refine_model, "m");
    }

    #[test]
    fn older_rules_follow_the_main_refinement_choice() {
        let older: Vec<AppRule> = serde_json::from_str(r#"[{"Program":"Code.exe","Tidy":false}]"#).unwrap();
        assert_eq!(older[0].refine, None);
        let written = serde_json::to_string(&AppRule { refine: Some(false), ..rule("Code.exe") }).unwrap();
        assert!(written.contains(r#""Refine":false"#));
        let back: AppRule = serde_json::from_str(&written).unwrap();
        assert_eq!(back.refine, Some(false));
    }

    #[test]
    fn the_closing_full_stop_goes_only_when_asked() {
        let chat = AppRule { drop_final_stop: true, ..rule("LINE.exe") };
        assert_eq!(finish("明天見。", Some(&chat)), "明天見");
        assert_eq!(finish("好，明天見。 ", Some(&chat)), "好，明天見");
        assert_eq!(finish("真的嗎？", Some(&chat)), "真的嗎？");
        assert_eq!(finish("第一句。第二句", Some(&chat)), "第一句。第二句");
        assert_eq!(finish("明天見。", Some(&rule("Code.exe"))), "明天見。");
        assert_eq!(finish("明天見。", None), "明天見。");
    }

    #[test]
    fn rules_survive_saving_and_older_files_load() {
        let dir = std::env::temp_dir().join(format!("tingzi-apps-{}-{:?}", std::process::id(), std::thread::current().id()));
        let file = dir.join("app-rules.json");
        let terminal = AppRule { tidy: Some(false), delivery_mode: Some(1), ..rule("WindowsTerminal.exe") };
        // A second rule for the same program replaces the first; a bad mode and a nameless rule are dropped.
        save(&file, &[rule("code.exe"), terminal.clone(), AppRule { delivery_mode: Some(7), ..rule(" Code.exe ") }, rule("  ")]).unwrap();
        assert_eq!(load(&file), vec![terminal, rule("Code.exe")]);
        std::fs::write(&file, r#"[{"Program":"LINE.exe","DropFinalStop":true}]"#).unwrap();
        assert_eq!(load(&file), vec![AppRule { drop_final_stop: true, ..rule("LINE.exe") }]);
        std::fs::write(&file, "not json").unwrap();
        assert!(load(&file).is_empty());
        assert!(load(&dir.join("missing.json")).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn this_test_program_has_a_name() {
        assert!(!program(std::process::id()).unwrap().is_empty());
        assert!(program(0).is_none());
    }
}
