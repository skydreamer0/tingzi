//! The user's own words and text templates, and the readings needed to work with them.

use serde::{Deserialize, Serialize};
use crate::paths::storage;
use std::io;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A word or template the user added. `reading` has one Zhuyin syllable per character, joined with hyphens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub reading: String,
    pub word: String,
}

/// Voice-only category metadata. The TSF word file remains the source of truth;
/// these entries just identify legacy rows by their (reading, word) pair.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub(crate) struct WordCategories {
    pub categories: Vec<WordCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub(crate) struct WordCategory {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub entries: Vec<Entry>,
}

pub(crate) fn valid_profile_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn category_file() -> PathBuf {
    crate::paths::data().join("voice-word-categories.json")
}

fn validate_categories(data: &WordCategories) -> io::Result<()> {
    fn invalid(why: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, why) }
    if data.categories.len() > 32 {
        return Err(invalid("at most 32 voice word categories"));
    }
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let mut members = std::collections::HashSet::new();
    for category in &data.categories {
        if !valid_profile_id(&category.id) || !ids.insert(&category.id)
            || category.name.trim().is_empty() || category.name.trim() != category.name
            || category.name.chars().count() > 64 || category.name.chars().any(char::is_control)
            || !names.insert(category.name.to_lowercase())
        {
            return Err(invalid("invalid or repeated voice word category"));
        }
        for entry in &category.entries {
            if entry.reading.is_empty() || entry.reading.len() > 256
                || entry.word.is_empty() || entry.word.len() > 256
                || entry.reading.chars().any(|c| c.is_whitespace() || c.is_control())
                || entry.word.chars().any(|c| c.is_whitespace() || c.is_control())
                || !members.insert((&entry.reading, &entry.word))
            {
                return Err(invalid("invalid or repeated voice word category membership"));
            }
            if members.len() > 5000 {
                return Err(invalid("at most 5000 categorized words"));
            }
        }
    }
    Ok(())
}

fn read_categories(file: &Path) -> io::Result<WordCategories> {
    match storage::read(file, storage::SETTINGS) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(WordCategories::default()),
        Err(e) => Err(e),
        Ok(bytes) => {
            let data = serde_json::from_slice(&bytes)?;
            validate_categories(&data)?;
            Ok(data)
        }
    }
}

fn write_categories(file: &Path, data: &WordCategories) -> io::Result<()> {
    validate_categories(data)?;
    // Check the current file too. An unreadable or newer-format file is not empty
    // and must never be silently replaced by the category editor.
    let before = read_categories(file)?;
    if before.categories.iter().any(|old| !old.entries.is_empty()
        && !data.categories.iter().any(|new| new.id == old.id))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "move the words before removing a category"));
    }
    storage::replace(file, storage::SETTINGS, |out| {
        serde_json::to_writer_pretty(out, data).map_err(io::Error::from)
    })
}

pub(crate) fn categories() -> io::Result<WordCategories> {
    read_categories(&category_file())
}

pub(crate) fn save_categories(data: &WordCategories) -> io::Result<()> {
    write_categories(&category_file(), data)
}

/// Capture a legacy-order word snapshot for a voice round. Disabled categories
/// always stay disabled. Explicit missing category IDs fail closed so a stale
/// app rule can never turn into the global list.
fn select_categories(words: Vec<Entry>, data: &WordCategories, allowed: Option<&[String]>) -> Vec<Entry> {
    if allowed.is_some_and(|ids| ids.iter().any(|id| !data.categories.iter().any(|c| c.id == *id))) {
        return Vec::new();
    }
    if data.categories.is_empty() {
        return words;
    }
    let mut ranked = HashMap::new();
    for (index, group) in data.categories.iter().enumerate() {
        let include = group.enabled && allowed.is_none_or(|ids| ids.contains(&group.id));
        for member in &group.entries {
            ranked.insert((member.reading.as_str(), member.word.as_str()), include.then_some(index));
        }
    }
    let uncategorized = data.categories.len();
    let mut kept: Vec<_> = words.into_iter().filter_map(|word| {
        let rank = ranked.get(&(word.reading.as_str(), word.word.as_str()))
            .copied().unwrap_or(Some(uncategorized))?;
        Some((rank, word))
    }).collect();
    kept.sort_by_key(|(rank, _)| *rank);
    kept.into_iter().map(|(_, word)| word).collect()
}

pub(crate) fn selected_at(data: &WordCategories, allowed: Option<&[String]>) -> Vec<Entry> {
    select_categories(load(&own_file(false), false), data, allowed)
}

pub(crate) fn filter_existing(entries: &[Entry], allowed: Option<&[String]>, current: &WordCategories) -> Vec<Entry> {
    // Never load new words here: run vocabulary changes can only narrow what
    // an existing request would disclose, never add new terms.
    select_categories(entries.to_vec(), current, allowed)
}

pub(crate) fn selected(allowed: Option<&[String]>) -> Vec<Entry> {
    // Invalid metadata must not cause a fallback to the full list, which
    // could also put a disabled word in an existing remote service's hint.
    categories().map_or_else(|_| Vec::new(), |data| {
        selected_at(&data, allowed)
    })
}

/// Every reading each character has in the installed word list, most common first.
#[derive(Default)]
pub struct Lexicon {
    readings: HashMap<char, Vec<(String, f64)>>,
}

impl Lexicon {
    pub fn read(word_list: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(word_list).ok()?;
        let mut lexicon = Self::default();
        for line in text.lines() {
            // Single characters only; lines whose reading is ASCII are control entries.
            let mut parts = line.split_whitespace();
            let (Some(reading), Some(word), Some(score)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let mut characters = word.chars();
            let (Some(character), None) = (characters.next(), characters.next()) else { continue };
            let Ok(score) = score.parse::<f64>() else { continue };
            if reading.is_ascii() || reading.contains('-') {
                continue;
            }
            let known = lexicon.readings.entry(character).or_default();
            if !known.iter().any(|(seen, _)| seen == reading) {
                known.push((reading.to_string(), score));
            }
        }
        for known in lexicon.readings.values_mut() {
            known.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        Some(lexicon)
    }

    pub fn readings(&self, character: char) -> Vec<String> {
        self.readings.get(&character).map(|known| known.iter().map(|(reading, _)| reading.clone()).collect()).unwrap_or_default()
    }

    fn sounds_like(&self, character: char, reading: &str) -> bool {
        self.readings.get(&character).is_some_and(|known| known.iter().any(|(seen, _)| seen == reading))
    }
}

/// The installed word list's readings, read once and kept. None when the word list is missing.
pub fn lexicon() -> Option<&'static Lexicon> {
    static KEPT: OnceLock<Option<Lexicon>> = OnceLock::new();
    KEPT.get_or_init(|| crate::paths::word_list().and_then(|file| Lexicon::read(&file))).as_ref()
}

pub fn own_file(templates: bool) -> PathBuf {
    crate::paths::data().join(if templates { "user-templates.txt" } else { "user-phrases.txt" })
}

/// Words are `reading word score`; templates are `reading TAB text`, where the text may contain spaces.
pub fn load(file: &Path, templates: bool) -> Vec<Entry> {
    // Read-only use and explicit imports keep accepting mixed lists as before.
    read_entries(file, templates, false).unwrap_or_default()
}

pub(crate) fn editable(file: &Path, templates: bool) -> io::Result<Vec<Entry>> {
    read_entries(file, templates, true)
}

fn read_entries(file: &Path, templates: bool, strict: bool) -> io::Result<Vec<Entry>> {
    let text = storage::missing_default(storage::text(file, storage::USER_DATA))?;
    let mut entries = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let pair = if templates { line.split_once('\t') } else {
            let mut fields = line.split_whitespace();
            fields.next().zip(fields.next())
        };
        match pair {
            Some((reading, word)) if reading.contains('-') && !word.is_empty() => {
                entries.push(Entry { reading: reading.to_owned(), word: word.to_owned() });
            }
            _ if strict => return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported word list row")),
            _ => {}
        }
    }
    Ok(entries)
}

/// The editor may have stayed open while a file became unreadable. Revalidate private data at
/// save time too. Explicit export keeps its separate, user-selected replacement semantics.
pub(crate) fn save_editable(file: &Path, entries: &[Entry], templates: bool) -> io::Result<()> {
    editable(file, templates)?;
    save(file, entries, templates)
}

/// Replaces the file in one step, so a crash never leaves half a list.
pub fn save(file: &Path, entries: &[Entry], templates: bool) -> io::Result<()> {
    storage::replace(file, storage::USER_DATA, |out| {
        for entry in entries.iter().filter(|e| e.reading.contains('-') && !e.reading.contains(char::is_whitespace)) {
            if templates {
                write!(out, "{}\t{}\r\n", entry.reading, entry.word.replace(['\t', '\r', '\n'], " "))?;
            } else {
                write!(out, "{} {} 0\r\n", entry.reading, entry.word.split_whitespace().collect::<String>())?;
            }
        }
        Ok(())
    })
}

/// Puts the user's word wherever the heard characters have the same sounds but differ in writing.
pub fn correct(text: &str, own: &[Entry], lexicon: &Lexicon) -> String {
    let mut characters: Vec<char> = text.chars().collect();
    let mut longest_first: Vec<&Entry> = own.iter().collect();
    longest_first.sort_by_key(|entry| std::cmp::Reverse(entry.word.chars().count()));
    for entry in longest_first {
        let word: Vec<char> = entry.word.chars().collect();
        let sounds: Vec<&str> = entry.reading.split('-').collect();
        if word.len() < 2 || sounds.len() != word.len() {
            continue;
        }
        let mut at = 0;
        while at + word.len() <= characters.len() {
            let heard = &characters[at..at + word.len()];
            let same_sound = heard.iter().zip(&word).zip(&sounds).all(|((h, w), s)| h == w || lexicon.sounds_like(*h, s));
            if same_sound && heard != word.as_slice() {
                characters[at..at + word.len()].copy_from_slice(&word);
                at += word.len();
            } else {
                at += 1;
            }
        }
    }
    characters.into_iter().collect()
}

/// Applies the user's words to Traditional text.
pub fn apply(text: &str) -> String {
    apply_selected(text, &load(&own_file(false), false))
}

pub(crate) fn apply_selected(text: &str, entries: &[Entry]) -> String {
    if entries.is_empty() || text.trim().is_empty() {
        return text.to_string();
    }
    lexicon().map_or_else(|| text.to_string(), |lexicon| correct(text, entries, lexicon))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tingzi-words-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn category(id: &str, enabled: bool, entries: Vec<Entry>) -> WordCategory {
        WordCategory { id: id.into(), name: id.into(), enabled, entries }
    }

    #[test]
    fn category_defaults_preserve_legacy_order_and_duplicates() {
        let alpha = entry("ㄐㄧㄚˇ-ㄐㄧㄚˇ", "甲甲");
        let beta = entry("ㄧˇ-ㄧˇ", "乙乙");
        let original = vec![beta, alpha.clone(), alpha];
        assert_eq!(select_categories(original.clone(), &WordCategories::default(), None), original);
        let unexpected = vec!["deleted".into()];
        assert!(select_categories(original, &WordCategories::default(), Some(&unexpected)).is_empty());
    }

    #[test]
    fn categories_rank_active_members_and_never_enable_disabled_groups() {
        let alpha = entry("ㄐㄧㄚˇ-ㄐㄧㄚˇ", "甲甲");
        let beta = entry("ㄧˇ-ㄧˇ", "乙乙");
        let gamma = entry("ㄅㄧㄥˇ-ㄅㄧㄥˇ", "丙丙");
        let plain = entry("ㄉㄧㄥ-ㄉㄧㄥ", "丁丁");
        let words = vec![plain.clone(), beta.clone(), alpha.clone(), gamma.clone()];
        let data = WordCategories { categories: vec![
            category("gamma", true, vec![gamma.clone()]),
            category("beta", false, vec![beta]),
            category("alpha", true, vec![alpha.clone()]),
        ] };
        assert_eq!(select_categories(words.clone(), &data, None), [gamma, alpha.clone(), plain.clone()]);
        assert_eq!(select_categories(words.clone(), &data, Some(&["beta".into(), "alpha".into()])), [alpha, plain.clone()]);
        assert_eq!(select_categories(words.clone(), &data, Some(&[])), [plain]);
        assert!(select_categories(words, &data, Some(&["gamma".into(), "stale".into()])).is_empty());
    }

    #[test]
    fn category_storage_never_rewrites_legacy_data_or_bad_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = dir.path().join("voice-word-categories.json");
        let legacy = dir.path().join("user-phrases.txt");
        let original = "ㄅㄧㄥˇ-ㄅㄧㄥˇ 丙丙 8\r\n";
        std::fs::write(&legacy, original).unwrap();
        assert_eq!(read_categories(&metadata).unwrap(), WordCategories::default());
        let group = category("gamma", true, load(&legacy, false));
        let data = WordCategories { categories: vec![group.clone()] };
        write_categories(&metadata, &data).unwrap();
        assert_eq!(read_categories(&metadata).unwrap(), data);
        assert!(write_categories(&metadata, &WordCategories::default()).is_err());
        let duplicate = WordCategories { categories: vec![group.clone(), category("other", false, group.entries)] };
        assert!(write_categories(&metadata, &duplicate).is_err());
        assert_eq!(read_categories(&metadata).unwrap(), data);
        let malformed = br#"{"WrongSchema":true}"#;
        std::fs::write(&metadata, malformed).unwrap();
        assert!(read_categories(&metadata).is_err());
        assert!(write_categories(&metadata, &data).is_err());
        assert_eq!(std::fs::read(&metadata).unwrap(), malformed);
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), original);
    }

    #[test]
    fn r05_unreadable_list_is_not_an_empty_editable_list() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("user-phrases.txt");
        assert!(editable(&p, false).unwrap().is_empty());
        std::fs::write(&p, b"abc-def phrase 0\nbroken").unwrap();
        assert_eq!(load(&p, false).len(), 1); // read-only/import compatibility
        assert!(editable(&p, false).is_err());
        assert!(save_editable(&p, &[], false).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"abc-def phrase 0\nbroken");
        std::fs::write(&p, [0xff]).unwrap();
        assert!(editable(&p, false).is_err());
        assert!(editable(d.path(), false).is_err());
    }

    fn entry(reading: &str, word: &str) -> Entry {
        Entry { reading: reading.into(), word: word.into() }
    }

    #[test]
    fn own_words_replace_same_sounding_characters() {
        let dir = folder();
        let list = dir.join("phrases.txt");
        std::fs::write(
            &list,
            "_ctrl_punctuation_, ， 0.0\nㄒㄧㄠˇ 小 -3.0\nㄒㄧㄠˇ 曉 -4.0\nㄇㄧㄥˊ 明 -3.0\nㄇㄧㄥˊ 名 -3.2\nㄇㄧㄥˋ 命 -3.2\nㄌㄧˇ 李 -3.0\nㄌㄧˇ 理 -3.1\nㄌㄧˇ-ㄒㄧㄤˇ 理想 -4.0\n",
        )
        .unwrap();
        let sounds = Lexicon::read(&list).unwrap();
        let own = [entry("ㄌㄧˇ-ㄒㄧㄠˇ-ㄇㄧㄥˊ", "李曉明")];
        assert_eq!(correct("請理小名回電", &own, &sounds), "請李曉明回電");
        assert_eq!(correct("請李曉明回電", &own, &sounds), "請李曉明回電");
        // 命 is read with a different tone, so it is left alone.
        assert_eq!(correct("理小命", &own, &sounds), "理小命");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn readings_come_most_common_first() {
        let dir = folder();
        let list = dir.join("phrases.txt");
        std::fs::write(&list, "ㄔㄨㄥˊ 重 -3.5\nㄓㄨㄥˋ 重 -3.0\nㄧㄠˋ 要 -3.1\nㄓㄨㄥˋ-ㄧㄠˋ 重要 -4.0\n").unwrap();
        let sounds = Lexicon::read(&list).unwrap();
        assert_eq!(sounds.readings('重'), ["ㄓㄨㄥˋ", "ㄔㄨㄥˊ"]);
        assert!(sounds.readings('好').is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn words_and_templates_survive_saving() {
        let dir = folder();
        let file = dir.join("user-phrases.txt");
        save(&file, &[entry("ㄔㄨㄥˊ-ㄧㄠˋ", "重要"), entry("ㄓㄨㄥˋ", "重")], false).unwrap();
        assert_eq!(load(&file, false), vec![entry("ㄔㄨㄥˊ-ㄧㄠˋ", "重要")]);
        assert!(load(&dir.join("missing.txt"), false).is_empty());
        let templates = dir.join("user-templates.txt");
        save(&templates, &[entry("ㄉㄧˋ-ㄓˇ", "台北市 信義區\n1 號")], true).unwrap();
        assert_eq!(load(&templates, true), vec![entry("ㄉㄧˋ-ㄓˇ", "台北市 信義區 1 號")]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
