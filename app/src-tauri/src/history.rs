//! The most recent dictations, kept on this computer so text that did not land can be got back.

use serde::{Deserialize, Serialize};
use std::io;
use crate::paths::storage;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many dictations are kept; older ones fall off the end.
const LIMIT: usize = 50;

// Writers and clearing serialize in this single-instance app. The generation invalidates
// consent captured before a clear or a privacy-setting change, even if enabled again.
static GENERATION: Mutex<u64> = Mutex::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Seconds since 1970, for the window to show as a local time.
    pub at: u64,
    pub text: String,
    /// For a refined dictation, the text as it would have gone in without the model, when that differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// False when the text stayed in the window instead of going into an application.
    pub inserted: bool,
    /// Opting in to Claude history does not opt in to learning from these entries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history_only: bool,
    // Newer versions may attach privacy provenance. Older versions may display known text,
    // but never rewrite unknown fields away or treat such history as learning input.
    #[serde(flatten, skip_serializing, deserialize_with = "unknown_fields")]
    pub(crate) newer_fields: bool,
}

fn unknown_fields<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    std::collections::BTreeMap::<String, serde::de::IgnoredAny>::deserialize(d).map(|extra| !extra.is_empty())
}

fn file() -> PathBuf {
    crate::paths::data().join("voice-history.json")
}

/// Newest first.
pub fn load() -> Vec<Item> {
    read_at(&file()).unwrap_or_default()
}

pub(crate) fn checked() -> io::Result<Vec<Item>> { load_at(&file()) }

fn load_at(path: &Path) -> io::Result<Vec<Item>> {
    let items = read_at(path)?;
    if items.iter().any(|i| i.newer_fields) { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(items)
}

fn read_at(path: &Path) -> io::Result<Vec<Item>> {
    storage::missing_default(storage::read(path, storage::USER_DATA).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)))
}

/// Deduplicate consecutive identical entries only within the same privacy domain.
fn push(list: &mut Vec<Item>, item: Item) {
    if list.first().is_some_and(|latest| latest.text == item.text && latest.history_only == item.history_only) {
        list.remove(0);
    }
    list.insert(0, item);
    list.truncate(LIMIT);
}

fn append_at(path: &Path, text: &str, before: Option<String>, inserted: bool, history_only: bool) -> io::Result<()> {
    let mut list = load_at(path)?;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    push(&mut list, Item { at, text: text.to_owned(), before, inserted, history_only, newer_fields: false });
    storage::replace(path, storage::USER_DATA, |out| Ok(serde_json::to_writer(out, &list)?))
}

pub fn add(text: &str, before: Option<String>, inserted: bool) {
    if let Ok(_guard) = GENERATION.lock() {
        let _ = append_at(&file(), text, before, inserted, false);
    }
}

pub fn invalidate_claude() {
    if let Ok(mut generation) = GENERATION.lock() {
        *generation = generation.wrapping_add(1);
    }
}

/// Owned by one recording; can only be taken on its first confirmed final.
pub struct ClaudePermit(u64);

pub fn for_claude(prefs: &crate::settings::Settings) -> Option<ClaudePermit> {
    if !prefs.claude_history_enabled() { return None; }
    GENERATION.lock().ok().map(|g| ClaudePermit(*g))
}

impl ClaudePermit {
    fn save_at(self, generation: &Mutex<u64>, path: &Path, final_text: &str, inserted: bool, allowed: impl FnOnce() -> bool) {
        let Ok(current) = generation.lock() else { return };
        if *current == self.0 && !final_text.trim().is_empty() && allowed() {
            let _ = append_at(path, final_text, None, inserted, true);
        }
    }

    pub fn save(self, final_text: &str, inserted: bool) {
        self.save_at(&GENERATION, &file(), final_text, inserted, || crate::settings::Settings::load().claude_history_enabled());
    }
}

fn clear_at(generation: &Mutex<u64>, path: &Path) -> bool {
    let Ok(mut current) = generation.lock() else { return false };
    *current = current.wrapping_add(1);
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

pub fn clear() -> bool {
    clear_at(&GENERATION, &file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r05_failed_history_read_never_replaces_old_entries() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("history.json");
        append_at(&p, "新句", None, false, false).unwrap();
        assert_eq!(load_at(&p).unwrap()[0].text, "新句");
        let future = br#"[{"text":"future","at":1,"inserted":true,"future_privacy":true}]"#;
        std::fs::write(&p, future).unwrap();
        assert_eq!(read_at(&p).unwrap()[0].text, "future"); // read-only UI, not learning
        assert!(load_at(&p).is_err());
        assert!(append_at(&p, "不改新版本的紀錄", None, true, true).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), future);
        for bad in [b"".as_slice(), b"broken", b"null"] {
            std::fs::write(&p, bad).unwrap();
            assert!(append_at(&p, "不寫入", None, false, false).is_err());
            assert_eq!(std::fs::read(&p).unwrap(), bad);
        }
    }

    fn item(text: &str, at: u64) -> Item {
        Item { at, text: text.into(), before: None, inserted: true, history_only: false, newer_fields: false }
    }

    #[test]
    fn claude_keeps_only_opted_in_nonempty_finals_and_respects_clear() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let generation = Mutex::new(9);
        ClaudePermit(9).save_at(&generation, &path, "private", true, || false);
        ClaudePermit(9).save_at(&generation, &path, " ", false, || true);
        assert!(!path.exists());
        ClaudePermit(9).save_at(&generation, &path, "確認定稿", false, || true);
        let list: Vec<Item> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "確認定稿");
        assert!(list[0].before.is_none() && list[0].history_only && !list[0].inserted);
        assert!(clear_at(&generation, &path));
        ClaudePermit(9).save_at(&generation, &path, "late", false, || true);
        assert!(!path.exists());
        std::fs::write(&path, b"corrupt").unwrap();
        ClaudePermit(10).save_at(&generation, &path, "do not overwrite", true, || true);
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
    }

    #[test]
    fn newest_comes_first_and_the_list_stays_short() {
        let mut list = Vec::new();
        for number in 0..60 {
            push(&mut list, item(&format!("第 {number} 句"), number));
        }
        assert_eq!(list.len(), LIMIT);
        assert_eq!(list[0].text, "第 59 句");
        assert_eq!(list[LIMIT - 1].text, "第 10 句");
    }

    #[test]
    fn a_repeat_replaces_the_previous_entry() {
        let mut list = vec![item("早安", 1)];
        push(&mut list, Item { at: 2, text: "早安".into(), before: None, inserted: false, history_only: false, newer_fields: false });
        assert_eq!(list, vec![Item { at: 2, text: "早安".into(), before: None, inserted: false, history_only: false, newer_fields: false }]);
    }

    #[test]
    fn repeated_text_cannot_change_the_other_engines_learning_provenance() {
        let mut list = vec![item("同句", 1)];
        push(&mut list, Item { history_only: true, ..item("同句", 2) });
        push(&mut list, Item { history_only: true, ..item("同句", 3) });
        assert_eq!(list.len(), 2);
        assert!(list[0].history_only);
        assert_eq!(list[0].at, 3);
        assert_eq!(list[1], item("同句", 1));
        push(&mut list, item("同句", 4));
        assert_eq!(list.len(), 3);
        assert!(!list[0].history_only && list[1].history_only);
    }

    #[test]
    fn older_files_without_the_unrefined_text_still_load() {
        let list: Vec<Item> = serde_json::from_str(r#"[{"at":1,"text":"早安","inserted":true}]"#).unwrap();
        assert_eq!(list, vec![item("早安", 1)]);
        let refined = Item { before: Some("嗯早安".into()), ..item("早安。", 2) };
        let written = serde_json::to_string(&vec![refined.clone(), item("午安", 3)]).unwrap();
        assert_eq!(written.matches("before").count(), 1);
        assert_eq!(serde_json::from_str::<Vec<Item>>(&written).unwrap(), vec![refined, item("午安", 3)]);
    }
}
