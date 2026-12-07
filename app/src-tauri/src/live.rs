//! The text of one recording whose sentences are typed where the user was while they are still speaking.
//!
//! Each recognised piece is finished by itself and joined to the ones before it. What has been typed
//! is remembered, so a piece is typed once, and whatever could not be typed waits for the end of the
//! recording. Nothing here touches the keyboard or the clipboard.

use crate::apps::{self, AppRule};
use crate::streaming_asr::join;

#[derive(Default)]
pub struct Typing {
    rule: Option<AppRule>,
    tidy_boundaries: bool,
    pieces: Vec<String>,
    typed: String,
    /// The sample position up to which the recording has been recognised.
    heard_to: usize,
    away: bool,
    ended: bool,
}

impl Typing {
    pub fn new(rule: Option<AppRule>, tidy_boundaries: bool) -> Self {
        Self { rule, tidy_boundaries, ..Self::default() }
    }

    /// Adds the finished text of the next piece, which ends at sample `end` of the recording.
    pub fn add(&mut self, piece: &str, end: usize) {
        let mut piece = piece.trim();
        if self.tidy_boundaries {
            if let Some(previous) = self.pieces.iter_mut().rev().find(|piece| !piece.is_empty()) {
                if previous.ends_with('，') {
                    // A trailing comma was held back from the field. Coalesce only
                    // the marks straddling this seam, without revisiting typed text.
                    piece = piece.trim_start_matches('，');
                    if let Some(tail) = piece.strip_prefix('。').filter(|tail| !tail.starts_with('。')) {
                        previous.pop();
                        previous.push('。');
                        piece = tail.trim_start_matches('，');
                    }
                }
            }
        }
        self.pieces.push(piece.to_owned());
        self.heard_to = end;
    }

    pub fn started(&self) -> bool {
        !self.pieces.is_empty()
    }

    pub fn heard_to(&self) -> usize {
        self.heard_to
    }

    /// Everything recognised so far, as it is delivered. A closing 「。」 the program's rule drops is
    /// left out, and comes back in front of the next piece when there is one.
    pub fn text(&self) -> String {
        apps::finish(&join(&self.pieces), self.rule.as_ref())
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// What is recognised but not in the user's window.
    pub fn waiting(&self) -> String {
        self.text().strip_prefix(self.typed.as_str()).unwrap_or_default().to_owned()
    }

    /// What to type now; None when there is nothing, the user has moved away, or the recording is over.
    pub fn next(&self) -> Option<String> {
        let mut waiting = self.waiting();
        // Everything except the last comma can arrive immediately. Stop/fallback
        // uses text(), which includes a comma that was never resolved by another piece.
        if self.tidy_boundaries && waiting.ends_with('，') {
            waiting.pop();
        }
        Some(waiting).filter(|waiting| !waiting.is_empty() && !self.away && !self.ended)
    }

    pub fn note_typed(&mut self, text: &str) {
        self.typed.push_str(text);
    }

    /// The user moved away from where recording started; the rest is kept for the end.
    pub fn leave(&mut self) {
        self.away = true;
    }

    /// The recording is over, or was cancelled: nothing more is typed sentence by sentence.
    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn ended(&self) -> bool {
        self.ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_piece_is_typed_once_and_joined_like_the_whole_text() {
        let mut typing = Typing::default();
        assert!(!typing.started());
        assert_eq!(typing.next(), None);
        typing.add(" 明天開會。 ", 100);
        assert_eq!(typing.next().as_deref(), Some("明天開會。"));
        typing.note_typed("明天開會。");
        assert_eq!(typing.next(), None);
        typing.add("use ABC", 200);
        typing.add("123 再見", 300);
        assert_eq!(typing.next().as_deref(), Some("use ABC 123 再見"));
        typing.note_typed("use ABC 123 再見");
        assert_eq!(typing.text(), "明天開會。use ABC 123 再見");
        assert_eq!((typing.typed(), typing.waiting().as_str(), typing.heard_to()), ("明天開會。use ABC 123 再見", "", 300));
    }

    #[test]
    fn a_piece_that_could_not_be_typed_waits_with_the_next_one() {
        let mut typing = Typing::default();
        typing.add("第一句，", 10);
        // The shortcut was still held, so nothing was typed.
        typing.add("第二句。", 20);
        assert_eq!(typing.next().as_deref(), Some("第一句，第二句。"));
    }

    #[test]
    fn nothing_is_typed_after_the_user_leaves_or_the_recording_ends() {
        let mut typing = Typing::default();
        typing.add("留在浮窗", 10);
        typing.leave();
        assert_eq!(typing.next(), None);
        assert_eq!(typing.waiting(), "留在浮窗");
        let mut typing = Typing::default();
        typing.add("已經停止", 10);
        typing.end();
        assert!(typing.ended());
        assert_eq!(typing.next(), None);
        assert_eq!(typing.waiting(), "已經停止");
    }

    fn capture_piece(typing: &mut Typing, heard: &str, end: usize) -> String {
        typing.add(&crate::tidy::tidy(heard), end);
        let appended = typing.next().unwrap_or_default();
        typing.note_typed(&appended);
        appended
    }

    #[test]
    fn late_seam_marks_do_not_rewrite_already_typed_text_or_touch_numeric_punctuation() {
        let mut typing = Typing::new(None, true);
        assert_eq!(capture_piece(&mut typing, "前段，", 10), "前段");
        assert_eq!(capture_piece(&mut typing, "，，。ASR 1.25 1,200", 20), "。ASR 1.25 1,200");
        assert_eq!(typing.typed(), "前段。ASR 1.25 1,200");
        assert_eq!(typing.waiting(), "");
        assert_eq!(typing.heard_to(), 20);
    }

    #[test]
    fn waiting_comma_survives_stop_and_an_unresolved_suffix() {
        let mut typing = Typing::new(None, true);
        assert_eq!(capture_piece(&mut typing, "前段，", 10), "前段");
        typing.end();
        assert_eq!(typing.next(), None);
        assert_eq!(typing.text(), "前段，");
        assert_eq!(typing.waiting(), "，");
        assert_eq!(typing.heard_to(), 10);
        typing.add("。ASR", usize::MAX); // Only the not-yet-recognised fallback audio.
        assert_eq!(typing.typed(), "前段");
        assert_eq!(typing.waiting(), "。ASR");
        assert_eq!(typing.next(), None); // Fallback remains for the final delivery.
    }

    #[test]
    fn punctuation_only_pieces_and_ellipses_do_not_drop_words_or_reorder_the_tail() {
        let mut typing = Typing::new(None, true);
        assert_eq!(capture_piece(&mut typing, "前段，", 10), "前段");
        assert_eq!(capture_piece(&mut typing, "，，", 20), "");
        assert_eq!(typing.heard_to(), 20);
        assert_eq!(capture_piece(&mut typing, "…ASR", 30), "，…ASR");
        let mut raw = Typing::new(None, false);
        raw.add("前段，", 10);
        assert_eq!(raw.next().unwrap(), "前段，");
        raw.note_typed("前段，");
        raw.add("。ASR", 20);
        assert_eq!(raw.next().unwrap(), "。ASR"); // Never applies with speech cleanup off.
    }

    #[test]
    fn a_dropped_closing_stop_returns_before_the_next_piece() {
        let rule = AppRule { drop_final_stop: true, ..AppRule::default() };
        let mut typing = Typing::new(Some(rule), false);
        typing.add("你好。", 10);
        assert_eq!(typing.next().as_deref(), Some("你好"));
        typing.note_typed("你好");
        typing.add("再見。", 20);
        assert_eq!(typing.next().as_deref(), Some("。再見"));
        typing.note_typed("。再見");
        assert_eq!(typing.text(), "你好。再見");
        assert_eq!(typing.waiting(), "");
    }
}
