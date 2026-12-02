//! Claudio's live diff renderer, ported from `dictate.swift` (`applyTranscript` and `renderLive`,
//! Claudio `e89fde0`, lines 662-698).
//!
//! While the user is still speaking, the text in the user's own field is kept equal to
//! `accumulated_final [+ joiner + current_interim]`. Committed segments are never edited; only the
//! interim tail is revised. Each revision is a backspace count plus the text to type after the
//! longest common prefix of what was typed and what should be there, counted in user-perceived
//! characters (Swift `Character`, here extended grapheme clusters).
//!
//! Nothing here touches the keyboard. The caller sends the edit and then reports it as typed.

use unicode_segmentation::UnicodeSegmentation;

/// One revision of the user's field: delete `backspaces` characters at the caret, then type `insert`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub backspaces: usize,
    pub insert: String,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.backspaces == 0 && self.insert.is_empty()
    }
}

/// The segment accumulator and what has been typed for one recording.
#[derive(Debug, Default)]
pub struct LiveDiff {
    accumulated_final: String,
    current_interim: String,
    typed_so_far: String,
}

impl LiveDiff {
    /// Claudio `applyTranscript`: a final segment joins the committed text and clears the tail;
    /// an interim replaces the tail. Returns the full text the field should now show.
    /// The caller passes text already trimmed, as Claudio's helper event handler does.
    #[allow(dead_code, reason = "The app renders preview snapshots; tests check they match these events.")]
    pub fn apply(&mut self, text: &str, is_final: bool) -> String {
        if is_final {
            if !text.is_empty() {
                self.accumulated_final = join(&self.accumulated_final, text);
            }
            self.current_interim.clear();
        } else {
            self.current_interim = text.to_owned();
        }
        self.target()
    }

    /// `accumulated_final [+ joiner + current_interim]`.
    #[allow(dead_code, reason = "The app renders preview snapshots; tests check they match these events.")]
    pub fn target(&self) -> String {
        join(&self.accumulated_final, &self.current_interim)
    }

    #[allow(dead_code, reason = "The app renders preview snapshots; tests check they match these events.")]
    pub fn committed(&self) -> &str {
        &self.accumulated_final
    }

    /// What this recording has put into the user's field so far.
    pub fn typed(&self) -> &str {
        &self.typed_so_far
    }

    /// Claudio `renderLive`, split so the caller can send the keys and only then record them.
    pub fn edit_to(&self, target: &str) -> Edit {
        diff(&self.typed_so_far, target)
    }

    /// The edit returned by `edit_to(target)` reached the field.
    pub fn rendered(&mut self, target: &str) {
        self.typed_so_far = target.to_owned();
    }
}

/// The text a preview snapshot stands for: its committed segments joined one after another, then
/// its mutable tail. The same string `LiveDiff::apply` builds from the same events.
pub fn target_of(segments: &[String], tail: Option<&str>) -> String {
    let committed = segments.iter().fold(String::new(), |text, segment| join(&text, segment));
    join(&committed, tail.unwrap_or(""))
}

/// The user's field, behind a seam so the renderer can be tested.
pub trait Keys {
    /// Whether the keyboard is still in the field where recording started.
    fn here(&mut self) -> bool;
    /// Whether a modifier key is down. Backspace or a character with Ctrl or Alt held would be a
    /// shortcut in the user's program instead of an edit.
    fn held(&mut self) -> bool;
    fn backspaces(&mut self, count: usize) -> bool;
    fn type_text(&mut self, text: &str) -> bool;
}

/// How one live render went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The field now holds the text.
    Typed,
    /// Not this time (a key is held, or typing was never on); a later render catches up.
    Later,
    /// The user left the field, or keys could not be sent. Nothing more is typed this recording.
    Stopped,
}

/// Claudio's live renderer for one recording, with the product's guards: it types only in the
/// field recording started from, and stops for good once the user leaves it or a key fails.
#[derive(Debug, Default)]
pub struct Typist {
    diff: LiveDiff,
    on: bool,
    stopped: bool,
}

impl Typist {
    /// `on` is false when this recording's text is not to be inserted, or there is no field.
    pub fn new(on: bool) -> Self {
        Self { on, ..Self::default() }
    }

    /// Whether every render so far reached the field and the user is still there.
    pub fn live(&self) -> bool {
        self.on && !self.stopped
    }

    pub fn typed(&self) -> &str {
        self.diff.typed()
    }

    /// Makes the field show `target`. A skipped render is caught up by the next, since each edit
    /// starts from what was actually typed.
    pub fn show(&mut self, target: &str, keys: &mut dyn Keys) -> Shown {
        if !self.on {
            return Shown::Later;
        }
        if self.stopped {
            return Shown::Stopped;
        }
        let edit = self.diff.edit_to(target);
        if edit.is_empty() {
            return Shown::Typed;
        }
        if !keys.here() {
            self.stopped = true;
            return Shown::Stopped;
        }
        if keys.held() {
            return Shown::Later;
        }
        if edit.backspaces > 0 && !keys.backspaces(edit.backspaces) {
            // Some of the backspaces may have landed; what the field holds is no longer known.
            self.stopped = true;
            return Shown::Stopped;
        }
        if !edit.insert.is_empty() && !keys.type_text(&edit.insert) {
            self.stopped = true;
            return Shown::Stopped;
        }
        self.diff.rendered(target);
        Shown::Typed
    }

    /// Ends live typing without touching the field, as when the recording is cancelled.
    pub fn stop(&mut self) {
        self.stopped = true;
    }
}

/// The keys that turn `old` into `new`: backspace over everything after their common prefix, then
/// type the rest of `new`. Characters are extended grapheme clusters, as Swift `Array(String)` is.
pub fn diff(old: &str, new: &str) -> Edit {
    let old: Vec<&str> = old.graphemes(true).collect();
    let new: Vec<&str> = new.graphemes(true).collect();
    let common = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    Edit {
        backspaces: old.len() - common,
        insert: new[common..].concat(),
    }
}

/// Claudio joins segments with one space (`accumulatedFinal += " "`). Chinese, Japanese and Korean
/// text is not written with spaces between words, so where the characters on both sides of the
/// join are CJK the space is left out. Every other join keeps Claudio's single space.
/// This is the one joining rule for B2 segments: the transport's whole-round text uses it too.
pub fn join(committed: &str, next: &str) -> String {
    let mut text = String::with_capacity(committed.len() + 1 + next.len());
    text.push_str(committed);
    append_joined(&mut text, next);
    text
}

/// Append one segment without allocating a new copy of the entire committed prefix.
pub fn append_joined(committed: &mut String, next: &str) {
    if !committed.is_empty() && !next.is_empty() {
        let tight = committed.chars().next_back().is_some_and(is_cjk)
            && next.chars().next().is_some_and(is_cjk);
        if !tight {
            committed.push(' ');
        }
    }
    committed.push_str(next);
}

/// Han, kana, Hangul, Bopomofo, CJK punctuation and full-width forms.
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF       // Hangul Jamo
        | 0x2E80..=0x2FDF     // CJK radicals, Kangxi radicals
        | 0x3000..=0x303F     // CJK symbols and punctuation (、。「」)
        | 0x3040..=0x30FF     // Hiragana, Katakana
        | 0x3100..=0x312F     // Bopomofo
        | 0x3130..=0x318F     // Hangul compatibility Jamo
        | 0x31A0..=0x31BF     // Bopomofo extended
        | 0x31F0..=0x31FF     // Katakana phonetic extensions
        | 0x3200..=0x33FF     // Enclosed CJK, CJK compatibility
        | 0x3400..=0x4DBF     // CJK extension A
        | 0x4E00..=0x9FFF     // CJK unified ideographs
        | 0xA960..=0xA97F     // Hangul Jamo extended-A
        | 0xAC00..=0xD7FF     // Hangul syllables, Jamo extended-B
        | 0xF900..=0xFAFF     // CJK compatibility ideographs
        | 0xFE30..=0xFE4F     // CJK compatibility forms
        | 0xFF00..=0xFFEF     // Half-width and full-width forms (，！？)
        | 0x20000..=0x3FFFF   // CJK extensions B and later
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the keys of an edit on a field model, as the user's text box would.
    fn play(field: &mut Vec<String>, edit: &Edit) {
        for _ in 0..edit.backspaces {
            field.pop();
        }
        field.extend(edit.insert.graphemes(true).map(str::to_owned));
    }

    fn render(live: &mut LiveDiff, field: &mut Vec<String>, text: &str, is_final: bool) -> Edit {
        let target = live.apply(text, is_final);
        let edit = live.edit_to(&target);
        play(field, &edit);
        live.rendered(&target);
        assert_eq!(field.concat(), target);
        edit
    }

    #[test]
    fn interim_revisions_only_backspace_the_changed_tail() {
        let mut live = LiveDiff::default();
        let mut field = Vec::new();
        assert_eq!(render(&mut live, &mut field, "hello", false), Edit { backspaces: 0, insert: "hello".into() });
        assert_eq!(render(&mut live, &mut field, "hello world", false), Edit { backspaces: 0, insert: " world".into() });
        assert_eq!(render(&mut live, &mut field, "hello word", false), Edit { backspaces: 2, insert: "d".into() });
        // Same text again types nothing.
        assert!(render(&mut live, &mut field, "hello word", false).is_empty());
    }

    #[test]
    fn a_final_segment_is_committed_and_never_backspaced_into() {
        let mut live = LiveDiff::default();
        let mut field = Vec::new();
        render(&mut live, &mut field, "open the", false);
        render(&mut live, &mut field, "open the file", true);
        assert_eq!(live.committed(), "open the file");
        // The next interim joins after one space, as Claudio's accumulator does.
        assert_eq!(render(&mut live, &mut field, "and save", false), Edit { backspaces: 0, insert: " and save".into() });
        // A revision of the new tail never reaches the committed segment.
        let edit = render(&mut live, &mut field, "then", false);
        assert_eq!(edit, Edit { backspaces: 8, insert: "then".into() });
        assert!(field.concat().starts_with("open the file "));
        // An empty interim clears only the tail and its joiner.
        let edit = render(&mut live, &mut field, "", false);
        assert_eq!((edit.backspaces, field.concat().as_str()), (5, "open the file"));
    }

    #[test]
    fn an_empty_final_only_clears_the_tail() {
        let mut live = LiveDiff::default();
        let mut field = Vec::new();
        render(&mut live, &mut field, "嗯", false);
        let edit = render(&mut live, &mut field, "", true);
        assert_eq!((edit.backspaces, live.committed(), field.concat().as_str()), (1, "", ""));
    }

    #[test]
    fn chinese_segments_join_without_a_space_and_count_characters_not_bytes() {
        let mut live = LiveDiff::default();
        let mut field = Vec::new();
        render(&mut live, &mut field, "明天開會", false);
        render(&mut live, &mut field, "明天開會。", true);
        assert_eq!(render(&mut live, &mut field, "記得帶資料", false), Edit { backspaces: 0, insert: "記得帶資料".into() });
        assert_eq!(render(&mut live, &mut field, "記得帶資", false), Edit { backspaces: 1, insert: String::new() });
        assert_eq!(field.concat(), "明天開會。記得帶資");
    }

    #[test]
    fn mixed_language_joins_keep_claudios_space() {
        assert_eq!(join("台大醫院", "ECG"), "台大醫院 ECG");
        assert_eq!(join("ECG", "正常"), "ECG 正常");
        assert_eq!(join("Hello.", "World"), "Hello. World");
        assert_eq!(join("你好，", "謝謝"), "你好，謝謝");
        assert_eq!(join("", "first"), "first");
        assert_eq!(join("only", ""), "only");
    }

    #[test]
    fn one_backspace_per_user_perceived_character() {
        // A combining accent, a flag and a ZWJ family each count once, as Swift Character does.
        let edit = diff("cafe\u{301} 🇹🇼 👨‍👩‍👧", "caf");
        assert_eq!(edit, Edit { backspaces: 5, insert: String::new() });
        // Changing the accent of the last letter replaces that whole character.
        assert_eq!(diff("cafe\u{301}", "cafe\u{300}"), Edit { backspaces: 1, insert: "e\u{300}".into() });
    }

    #[derive(Default)]
    struct Field {
        text: Vec<String>,
        away: bool,
        held: bool,
        broken: bool,
        presses: usize,
    }

    impl Keys for Field {
        fn here(&mut self) -> bool {
            !self.away
        }
        fn held(&mut self) -> bool {
            self.held
        }
        fn backspaces(&mut self, count: usize) -> bool {
            self.presses += 1;
            for _ in 0..count {
                self.text.pop();
            }
            !self.broken
        }
        fn type_text(&mut self, text: &str) -> bool {
            self.presses += 1;
            if self.broken {
                return false;
            }
            self.text.extend(text.graphemes(true).map(str::to_owned));
            true
        }
    }

    #[test]
    fn preview_snapshots_build_the_same_text_as_claudios_events() {
        let mut live = LiveDiff::default();
        live.apply("今天", true);
        live.apply("天氣 good", true);
        let from_events = live.apply("very", false);
        let segments = ["今天".to_owned(), "天氣 good".to_owned()];
        assert_eq!(target_of(&segments, Some("very")), from_events);
        assert_eq!(from_events, "今天天氣 good very");
        assert_eq!(target_of(&segments, None), live.committed());
        assert_eq!(target_of(&[], Some("")), "");
    }

    #[test]
    fn the_typist_follows_the_preview_and_holds_back_while_a_key_is_down() {
        let mut field = Field::default();
        let mut typist = Typist::new(true);
        assert_eq!(typist.show("明天", &mut field), Shown::Typed);
        field.held = true;
        assert_eq!(typist.show("明天開會", &mut field), Shown::Later);
        assert_eq!(field.text.concat(), "明天");
        field.held = false;
        assert_eq!(typist.show("明天開會。", &mut field), Shown::Typed);
        assert_eq!((field.text.concat().as_str(), typist.typed()), ("明天開會。", "明天開會。"));
        // Nothing changed: no key is sent.
        let presses = field.presses;
        assert_eq!(typist.show("明天開會。", &mut field), Shown::Typed);
        assert_eq!(field.presses, presses);
    }

    #[test]
    fn leaving_the_field_or_a_failed_key_stops_typing_for_the_rest_of_the_recording() {
        let mut field = Field::default();
        let mut typist = Typist::new(true);
        typist.show("第一句", &mut field);
        field.away = true;
        assert_eq!(typist.show("第一句話", &mut field), Shown::Stopped);
        field.away = false;
        assert_eq!(typist.show("第一句話。", &mut field), Shown::Stopped);
        assert!(!typist.live());
        assert_eq!(field.text.concat(), "第一句");

        let mut field = Field::default();
        let mut typist = Typist::new(true);
        typist.show("abc", &mut field);
        field.broken = true;
        assert_eq!(typist.show("abd", &mut field), Shown::Stopped);
        assert!(!typist.live());
    }

    #[test]
    fn a_typist_that_is_off_never_sends_keys() {
        let mut field = Field::default();
        let mut typist = Typist::new(false);
        assert_eq!(typist.show("不打字", &mut field), Shown::Later);
        assert_eq!(field.presses, 0);
        assert!(!typist.live());
        let mut typist = Typist::new(true);
        typist.stop();
        assert_eq!(typist.show("取消後", &mut field), Shown::Stopped);
        assert_eq!(field.presses, 0);
    }

    #[test]
    fn skipped_frames_still_converge_to_the_latest_text() {
        // The caller may not send a frame (a key is held); the next diff starts from what was typed.
        let mut live = LiveDiff::default();
        let mut field = Vec::new();
        render(&mut live, &mut field, "第一", false);
        live.apply("第一句話", false); // not rendered
        live.apply("第一句話。", true); // not rendered
        let target = live.apply("第二", false);
        let edit = live.edit_to(&target);
        play(&mut field, &edit);
        live.rendered(&target);
        assert_eq!(edit, Edit { backspaces: 0, insert: "句話。第二".into() });
        assert_eq!(field.concat(), "第一句話。第二");
    }
}
