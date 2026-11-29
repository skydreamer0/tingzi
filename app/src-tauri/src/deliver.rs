//! Finishing the text and putting it where the user was typing.
//!
//! The rule that matters: text is pasted only into the place that had the keyboard when recording
//! started. If the user moved on, the text stays in the preview and on the clipboard instead.

use std::sync::Mutex;
use std::time::Duration;
pub use crate::sys::convert_script;

/// The text in the other script and whether that is Simplified; None when neither conversion changes it.
/// Any Simplified-only character means the text goes to Traditional, so mixed text is not flipped both ways.
pub fn other_script(text: &str) -> Option<(String, bool)> {
    let traditional = convert_script(text, false);
    if traditional != text {
        return Some((traditional, false));
    }
    let simplified = convert_script(text, true);
    (simplified != text).then_some((simplified, true))
}

pub fn copy(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text.to_string())).is_ok()
}

pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()).ok()
}

/// A place the keyboard can be: a window, the process that owns it, and the control with the caret.
/// Handles are kept as plain numbers so a spot can cross threads. Where the system does not tell
/// windows or controls apart from outside, `window` stands for the program and `focus` is 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Spot {
    pub window: isize,
    pub process: u32,
    pub focus: isize,
}

impl Spot {
    /// Where the keyboard is right now.
    pub fn current() -> Self {
        crate::sys::spot()
    }

    fn matches_target(self, current: Self) -> bool {
        self.window != 0
            && current.window == self.window
            && current.process == self.process
            && (self.focus == 0 || current.focus == self.focus)
    }

    pub fn ours(&self) -> bool {
        self.process == std::process::id()
    }
}

struct Watch {
    /// The last place the keyboard was outside this app.
    outside: Spot,
    target: Option<Spot>,
    left: bool,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { outside: Spot { window: 0, process: 0, focus: 0 }, target: None, left: false });

/// Follows the foreground window for the life of the app.
pub fn watch() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_millis(100));
        let now = Spot::current();
        if now.window == 0 || now.ours() {
            continue;
        }
        if let Ok(mut watch) = WATCH.lock() {
            watch.outside = now;
            if watch.target.is_some_and(|target| !target.matches_target(now)) {
                watch.left = true;
            }
        }
    });
}

/// Remembers where the user is typing as recording starts. Clicking the app's own mic button moves
/// the keyboard to this app, so in that case the last place outside it is used.
pub fn begin() -> Spot {
    let now = Spot::current();
    let mut watch = WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let target = if now.ours() || now.window == 0 { watch.outside } else { now };
    watch.target = Some(target);
    watch.left = false;
    target
}

/// The place recording started from; an empty spot when nothing is being recorded.
pub fn target() -> Spot {
    WATCH.lock().ok().and_then(|watch| watch.target).unwrap_or_default()
}

pub fn end() {
    if let Ok(mut watch) = WATCH.lock() {
        watch.target = None;
    }
}

pub(crate) fn left_target() -> bool {
    WATCH.lock().map(|watch| watch.left).unwrap_or(true)
}

/// Text the user selected to rewrite, and what the clipboard held before it was copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub text: String,
    /// None when the clipboard held no text, such as a picture, which cannot be put back.
    pub clipboard: Option<String>,
}

/// Copies what is selected in the program in front, then puts the clipboard's text back. None when nothing is
/// selected, or the program did not copy. Blocks for up to about two seconds; call it off the main thread.
pub fn take_selection() -> Option<Selection> {
    // A shortcut still held down would turn Ctrl+C into something else.
    for _ in 0..40 {
        if !crate::sys::modifier_held() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let clipboard = clipboard_text();
    let before = crate::sys::clipboard_serial();
    if !crate::sys::press_copy() {
        return None;
    }
    let copied = (0..30).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        crate::sys::clipboard_serial() != before
    });
    if !copied {
        return None;
    }
    // Some programs write the clipboard in more than one step.
    std::thread::sleep(Duration::from_millis(40));
    let text = clipboard_text();
    if let Some(earlier) = &clipboard {
        copy(earlier);
    }
    text.filter(|text| !text.trim().is_empty()).map(|text| Selection { text, clipboard })
}

/// Puts back what the clipboard held before a rewrite, once the program has had time to paste, unless something
/// else has been copied since.
pub fn give_back(pasted: &str, earlier: Option<&str>) {
    let Some(earlier) = earlier else { return };
    std::thread::sleep(Duration::from_millis(500));
    if clipboard_text().as_deref() == Some(pasted) {
        copy(earlier);
    }
}

/// What the user chose to happen when recognition finishes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Copy, then paste into the place recording started from.
    Insert,
    Copy,
    Preview,
}

/// How a delivery ended. `expand` asks the window to open the preview so the text is not lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub copied: bool,
    pub inserted: bool,
    pub cancelled: bool,
    pub expand: bool,
    pub message: &'static str,
}

/// How long the preview stays open after text that was inserted, once the user leaves it alone.
/// Provisional until it has been tried on real computers; see #25.
pub const SETTLE_SECONDS: u32 = 8;

impl Outcome {
    /// Whether the preview opened over text that was already inserted, so it may fold back by itself
    /// once left alone. Text that was not inserted stays open until the user deals with it.
    pub fn settles(&self) -> bool {
        self.inserted && self.expand && !self.cancelled
    }

    fn cancelled() -> Self {
        Self { copied: false, inserted: false, cancelled: true, expand: false, message: "已取消" }
    }

    fn preview() -> Self {
        Self { copied: false, inserted: false, cancelled: false, expand: true, message: "辨識完成・可編輯後複製" }
    }

    /// A dictation whose every sentence was typed while it was being recorded; nothing is left to deliver.
    pub fn typed() -> Self {
        Self { copied: false, inserted: true, cancelled: false, expand: false, message: "已逐句插入文字" }
    }
}

/// The clipboard, the keyboard and the target window, behind a seam so delivery can be tested.
pub trait Desk {
    /// Waits until the recording shortcut is released, or `cancelled` turns true.
    fn wait_released(&mut self, cancelled: &dyn Fn() -> bool);
    fn copy(&mut self, text: &str) -> bool;
    /// Whether the clipboard still holds exactly what `copy` put there.
    fn clipboard_holds(&mut self, text: &str) -> bool;
    /// Whether the keyboard is still where recording started.
    fn still_there(&mut self) -> bool;
    /// Final snapshot; must not activate or restore the target.
    fn still_there_now(&mut self) -> bool;
    /// Writes straight into a standard text box, without the clipboard. False when the field is not one.
    fn write_directly(&mut self, text: &str) -> bool;
    fn paste(&mut self) -> bool;
    /// Whether a modifier key is down, as the recording shortcut is while it is held to talk.
    fn held(&mut self) -> bool;
}

/// How typing a sentence went while its recording was still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Inserted,
    /// Not now: a key is held or the clipboard is busy. The text waits for the next sentence or the end.
    Later,
    /// The user is no longer where recording started.
    Gone,
}

/// Types `text` where recording started while the user is still speaking. Unlike `deliver` it does not
/// wait for the shortcut to be released, and leaves the clipboard alone when the paste keys cannot be pressed.
pub fn type_now(text: &str, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool) -> Typed {
    if text.is_empty() || cancelled() {
        return Typed::Later;
    }
    if !desk.still_there() {
        return Typed::Gone;
    }
    // A focus or modifier probe can finish after the recording was cancelled or fell back.
    if cancelled() {
        return Typed::Later;
    }
    if desk.write_directly(text) {
        return Typed::Inserted;
    }
    if desk.held() || cancelled() {
        return Typed::Later;
    }
    // Probing the modifier, or a native direct write that declined, may
    // have waited while the user moved on. Do not touch their clipboard.
    let still_watched = desk.still_there_now();
    if cancelled() {
        return Typed::Later;
    }
    if !still_watched {
        return Typed::Gone;
    }
    if !desk.copy(text) || !desk.clipboard_holds(text) || cancelled() {
        return Typed::Later;
    }
    if !desk.still_there_now() {
        return Typed::Gone;
    }
    if !cancelled() && desk.paste() { Typed::Inserted } else { Typed::Later }
}

/// Copies and inserts `text` according to `mode`. Never pastes more than once, and never pastes
/// when the user has moved away or the clipboard no longer holds this text.
pub fn deliver(text: &str, mode: Mode, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool) -> Outcome {
    deliver_with(text, mode, desk, cancelled, false)
}

/// A live suffix must not touch the clipboard once its target is known
/// to be gone. Ordinary whole-dictation delivery keeps its copy fallback.
pub fn deliver_live_tail(text: &str, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool) -> Outcome {
    deliver_with(text, Mode::Insert, desk, cancelled, true)
}

fn deliver_with(text: &str, mode: Mode, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool, live_tail: bool) -> Outcome {
    if cancelled() {
        return Outcome::cancelled();
    }
    if text.trim().is_empty() {
        return Outcome { copied: false, inserted: false, cancelled: false, expand: false, message: "沒有辨識文字" };
    }
    if mode == Mode::Preview {
        return Outcome::preview();
    }
    if mode == Mode::Insert {
        desk.wait_released(cancelled);
    }
    if cancelled() {
        return Outcome::cancelled();
    }
    // A live target probe can relay focus back from our floating window and
    // may itself wait. Do not copy or insert if the run changed during it.
    let aimed = mode == Mode::Insert && desk.still_there();
    if cancelled() {
        return Outcome::cancelled();
    }
    if live_tail {
        let still_watched = aimed && desk.still_there_now();
        if cancelled() {
            return Outcome::cancelled();
        }
        if !still_watched {
            return Outcome::preview();
        }
    }
    let copied = desk.copy(text);
    let mut inserted = false;
    if aimed && !cancelled() && desk.still_there_now() && !cancelled() {
        // Direct writes are bound to the target, but the focus probe and
        // clipboard write are separate native calls; recheck before sending.
        inserted = desk.write_directly(text);
        if !inserted && copied && !cancelled() && desk.clipboard_holds(text)
            && !cancelled() && desk.still_there() && !cancelled()
            && desk.clipboard_holds(text) && !cancelled()
            && desk.still_there_now() && !cancelled()
        {
            inserted = desk.paste();
        }
    }
    if cancelled() {
        // A copy already requested by the user may have finished. Do not
        // attempt to undo it or read/write any more desktop state.
        return Outcome { copied, inserted, ..Outcome::cancelled() };
    }
    let changed = copied && !desk.clipboard_holds(text);
    let message = match (changed, inserted, copied) {
        (true, true, _) => "已插入・剪貼簿已變更，結果保留預覽",
        (true, false, _) => "剪貼簿已變更・結果保留預覽",
        (false, true, true) => "已插入並複製文字",
        (false, true, false) => "已插入・剪貼簿忙碌，結果可取回",
        (false, false, true) => "已複製文字・可手動貼上",
        (false, false, false) => "剪貼簿忙碌・結果可取回",
    };
    Outcome { copied, inserted, cancelled: false, expand: changed || !copied || (mode == Mode::Insert && !inserted), message }
}

/// The real desktop, aimed at the place recording started from.
pub struct Desktop {
    target: Spot,
    /// The clipboard's change counter right after this app wrote to it.
    written: u64,
    /// False for the Codex draft shortcut, where the user is already in the editor they chose.
    watched: bool,
}

impl Desktop {
    pub fn new(target: Spot) -> Self {
        Self { target, written: 0, watched: true }
    }

    /// Aims at wherever the keyboard is now, for a paste the user asked for directly.
    pub fn here(target: Spot) -> Self {
        Self { target, written: 0, watched: false }
    }
}

impl Desk for Desktop {
    fn wait_released(&mut self, cancelled: &dyn Fn() -> bool) {
        // A shortcut still held down would turn Ctrl+V into something else.
        for _ in 0..40 {
            if !crate::sys::modifier_held() || cancelled() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn copy(&mut self, text: &str) -> bool {
        let copied = copy(text);
        self.written = if copied { crate::sys::clipboard_serial() } else { 0 };
        copied
    }

    fn clipboard_holds(&mut self, text: &str) -> bool {
        self.written != 0 && crate::sys::clipboard_serial() == self.written && clipboard_text().as_deref() == Some(text)
    }

    fn still_there(&mut self) -> bool {
        if self.target.window == 0 || (self.watched && left_target()) {
            return false;
        }
        let mut now = Spot::current();
        if now.ours() {
            // The user clicked this app's mic button; hand the keyboard back to where they were.
            crate::sys::bring_forward(&self.target);
            now = Spot::current();
        }
        self.target.matches_target(now)
    }

    fn still_there_now(&mut self) -> bool {
        (!self.watched || !left_target()) && self.target.matches_target(Spot::current())
    }

    fn write_directly(&mut self, text: &str) -> bool {
        crate::sys::write_to_text_box(&self.target, text)
    }

    fn paste(&mut self) -> bool {
        !crate::sys::modifier_held() && self.still_there_now() && crate::sys::press_paste()
    }

    fn held(&mut self) -> bool {
        crate::sys::modifier_held()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A desk that records what was asked of it.
    #[derive(Default)]
    struct Fake {
        copies: Vec<String>,
        clipboard_busy: bool,
        /// How many times the clipboard still reads back the copied text.
        clipboard_good_for: Option<u32>,
        clipboard_reads: u32,
        /// How many times the target is still current.
        there_for: Option<u32>,
        there_asked: u32,
        lose_focus_only_on: Option<u32>,
        lose_focus_after_clipboard_reads: Option<u32>,
        text_box: bool,
        written: Option<String>,
        pastes: u32,
        waits: u32,
        cancel_on_wait: Option<std::rc::Rc<Cell<bool>>>,
        cancel_on_focus: Option<(u32, std::rc::Rc<Cell<bool>>)>,
        cancel_on_held: Option<std::rc::Rc<Cell<bool>>>,
        keys_held: bool,
    }

    impl Desk for Fake {
        fn wait_released(&mut self, _: &dyn Fn() -> bool) {
            self.waits += 1;
            if let Some(flag) = &self.cancel_on_wait {
                flag.set(true);
            }
        }
        fn copy(&mut self, text: &str) -> bool {
            if self.clipboard_busy {
                return false;
            }
            self.copies.push(text.to_string());
            true
        }
        fn clipboard_holds(&mut self, _: &str) -> bool {
            self.clipboard_reads += 1;
            !self.clipboard_busy && self.clipboard_good_for.map_or(true, |limit| self.clipboard_reads <= limit)
        }
        fn still_there(&mut self) -> bool {
            self.there_asked += 1;
            if let Some((call, flag)) = &self.cancel_on_focus {
                if self.there_asked == *call {
                    flag.set(true);
                }
            }
            self.lose_focus_only_on != Some(self.there_asked) && self.there_for.map_or(true, |limit| self.there_asked <= limit)
        }
        fn still_there_now(&mut self) -> bool {
            self.still_there()
                && !self.lose_focus_after_clipboard_reads.is_some_and(|count| self.clipboard_reads >= count)
        }

        fn write_directly(&mut self, text: &str) -> bool {
            if self.text_box {
                self.written = Some(text.to_string());
            }
            self.text_box
        }
        fn paste(&mut self) -> bool {
            self.pastes += 1;
            true
        }
        fn held(&mut self) -> bool {
            if let Some(flag) = &self.cancel_on_held {
                flag.set(true);
            }
            self.keys_held
        }
    }

    fn never() -> bool {
        false
    }

    #[test]
    fn ongoing_segment_never_copies_after_its_input_target_is_lost() {
        let mut desk = Fake { lose_focus_only_on: Some(2), ..Fake::default() };
        assert_eq!(type_now("逐句安全測試", &mut desk, &never), Typed::Gone);
        assert!(desk.copies.is_empty());
        assert_eq!(desk.pastes, 0);
    }

    #[test]
    fn final_live_tail_does_not_copy_when_focus_was_lost_before_dispatch() {
        let mut desk = Fake { there_for: Some(0), ..Fake::default() };
        let outcome = deliver_live_tail("最後一段", &mut desk, &never);
        assert!(desk.copies.is_empty());
        assert!(outcome.expand && !outcome.inserted && !outcome.copied);
        assert_eq!(desk.pastes, 0);
    }

    #[test]
    fn final_cannot_paste_if_focus_is_lost_while_reading_the_last_clipboard_proof() {
        let mut desk = Fake { lose_focus_after_clipboard_reads: Some(2), ..Fake::default() };
        let outcome = deliver_live_tail("不貼進其他視窗", &mut desk, &never);
        assert_eq!(desk.pastes, 0);
        assert!(!outcome.inserted && outcome.expand);
    }

    #[test]
    fn focused_target_compares_the_control_when_the_platform_knows_it() {
        let target = Spot { window: 7, process: 8, focus: 9 };
        assert!(target.matches_target(target));
        assert!(!target.matches_target(Spot { focus: 10, ..target }));
        assert!(!target.matches_target(Spot { process: 10, ..target }));
        assert!(!(Spot { window: 0, ..target }).matches_target(Spot { window: 0, ..target }));
        assert!((Spot { focus: 0, ..target }).matches_target(target));
    }

    #[test]
    fn only_a_preview_over_inserted_text_folds_back_by_itself() {
        let outcome = |inserted, expand| Outcome { copied: true, inserted, cancelled: false, expand, message: "" };
        assert!(outcome(true, true).settles());
        assert!(!outcome(false, true).settles());
        assert!(!outcome(true, false).settles());
        assert!(!Outcome::cancelled().settles());
    }

    #[test]
    fn script_conversion_maps_both_ways() {
        assert_eq!(convert_script("语音输入与体验", false), "語音輸入與體驗");
        assert_eq!(convert_script("語音輸入與體驗", true), "语音输入与体验");
        assert_eq!(convert_script("abc 123", false), "abc 123");
        assert_eq!(convert_script("", true), "");
    }

    #[test]
    fn other_script_flips_the_text() {
        assert_eq!(other_script("语音输入与体验"), Some(("語音輸入與體驗".to_string(), false)));
        assert_eq!(other_script("語音輸入與體驗"), Some(("语音输入与体验".to_string(), true)));
        assert_eq!(other_script("abc 123"), None);
        assert_eq!(other_script(""), None);
    }

    #[test]
    fn clipboard_only_copies_without_insertion() {
        let mut desk = Fake::default();
        let outcome = deliver("剪貼簿文字", Mode::Copy, &mut desk, &never);
        assert_eq!(desk.copies, ["剪貼簿文字"]);
        assert_eq!((desk.pastes, desk.there_asked, desk.waits), (0, 0, 0));
        assert!(outcome.copied && !outcome.inserted && !outcome.expand);
    }

    #[test]
    fn insert_copies_then_pastes_once() {
        let mut desk = Fake::default();
        let outcome = deliver("自動插入文字", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.copies, ["自動插入文字"]);
        assert_eq!(desk.pastes, 1);
        assert!(outcome.copied && outcome.inserted && !outcome.expand);
        assert_eq!(outcome.message, "已插入並複製文字");
    }

    #[test]
    fn field_change_keeps_the_copy_and_opens_the_preview() {
        // The user leaves between the first check and the paste.
        let mut desk = Fake { there_for: Some(1), ..Fake::default() };
        let outcome = deliver("留存的文字", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.copies, ["留存的文字"]);
        assert_eq!(desk.pastes, 0);
        assert!(outcome.copied && !outcome.inserted && outcome.expand);
        // The user had already left when recognition finished.
        let mut gone = Fake { there_for: Some(0), ..Fake::default() };
        let outcome = deliver("留存的文字", Mode::Insert, &mut gone, &never);
        assert_eq!((gone.pastes, gone.copies.len()), (0, 1));
        assert!(outcome.expand);
        assert_eq!(outcome.message, "已複製文字・可手動貼上");
    }

    #[test]
    fn changed_clipboard_blocks_a_stale_paste() {
        let mut desk = Fake { clipboard_good_for: Some(0), ..Fake::default() };
        let outcome = deliver("舊剪貼簿內容", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.pastes, 0);
        assert!(outcome.copied && !outcome.inserted && outcome.expand);
        assert_eq!(outcome.message, "剪貼簿已變更・結果保留預覽");
    }

    #[test]
    fn empty_or_cancelled_delivery_does_not_copy() {
        let mut desk = Fake::default();
        let empty = deliver(" \t", Mode::Insert, &mut desk, &never);
        assert!(!empty.copied && !empty.cancelled && !empty.expand);
        let cancelled = deliver("取消文字", Mode::Insert, &mut desk, &|| true);
        assert!(cancelled.cancelled && !cancelled.copied);
        assert!(desk.copies.is_empty());
        assert_eq!((desk.pastes, desk.there_asked), (0, 0));
    }

    #[test]
    fn cancel_while_waiting_for_release_does_not_copy() {
        let flag = std::rc::Rc::new(Cell::new(false));
        let mut desk = Fake { cancel_on_wait: Some(flag.clone()), ..Fake::default() };
        let outcome = deliver("等待後不得複製", Mode::Insert, &mut desk, &|| flag.get());
        assert!(outcome.cancelled);
        assert!(desk.copies.is_empty());
        assert_eq!((desk.waits, desk.pastes), (1, 0));
    }

    #[test]
    fn final_cancel_during_first_focus_probe_never_writes_directly() {
        let cancelled = std::rc::Rc::new(Cell::new(false));
        let mut desk = Fake { text_box: true, cancel_on_focus: Some((1, cancelled.clone())), ..Fake::default() };
        let outcome = deliver("定稿", Mode::Insert, &mut desk, &|| cancelled.get());
        assert_eq!((desk.written, desk.pastes), (None, 0));
        assert!(outcome.cancelled && !outcome.inserted);
    }

    #[test]
    fn final_cancel_during_last_focus_probe_never_pastes() {
        for probe in [2, 3] {
            let cancelled = std::rc::Rc::new(Cell::new(false));
            let mut desk = Fake { cancel_on_focus: Some((probe, cancelled.clone())), ..Fake::default() };
            let outcome = deliver("定稿", Mode::Insert, &mut desk, &|| cancelled.get());
            assert_eq!((desk.written, desk.pastes), (None, 0), "focus probe {probe}");
            assert!(outcome.cancelled && !outcome.inserted);
        }
    }

    #[test]
    fn final_clipboard_proof_is_rechecked_after_the_focus_probe() {
        let mut desk = Fake { clipboard_good_for: Some(1), ..Fake::default() };
        let outcome = deliver("定稿", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.pastes, 0);
        assert!(!outcome.inserted && outcome.expand);
    }

    #[test]
    fn final_does_not_reacquire_focus_after_a_confirmed_loss() {
        let mut desk = Fake { lose_focus_only_on: Some(2), ..Fake::default() };
        let outcome = deliver("留在預覽", Mode::Insert, &mut desk, &never);
        assert_eq!((desk.there_asked, desk.pastes), (2, 0));
        assert!(!outcome.inserted && outcome.expand);
    }

    #[test]
    fn clipboard_failure_prevents_a_paste() {
        let mut desk = Fake { clipboard_busy: true, ..Fake::default() };
        let outcome = deliver("仍可取回", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.pastes, 0);
        assert!(!outcome.copied && !outcome.inserted && outcome.expand);
        assert_eq!(outcome.message, "剪貼簿忙碌・結果可取回");
    }

    #[test]
    fn a_text_box_still_receives_text_when_the_clipboard_fails() {
        let mut desk = Fake { clipboard_busy: true, text_box: true, ..Fake::default() };
        let outcome = deliver("原生欄位結果", Mode::Insert, &mut desk, &never);
        assert_eq!(desk.written.as_deref(), Some("原生欄位結果"));
        assert_eq!(desk.pastes, 0);
        assert!(!outcome.copied && outcome.inserted && outcome.expand);
    }

    #[test]
    fn a_sentence_is_typed_while_recording_without_waiting_for_the_shortcut() {
        let mut desk = Fake::default();
        assert_eq!(type_now("第一句。", &mut desk, &never), Typed::Inserted);
        assert_eq!(desk.copies, ["第一句。"]);
        assert_eq!((desk.pastes, desk.waits), (1, 0));
        // A standard text box takes the text without the clipboard, even while the shortcut is held.
        let mut desk = Fake { text_box: true, keys_held: true, ..Fake::default() };
        assert_eq!(type_now("第二句。", &mut desk, &never), Typed::Inserted);
        assert_eq!(desk.written.as_deref(), Some("第二句。"));
        assert!(desk.copies.is_empty());
        assert_eq!(desk.pastes, 0);
    }

    #[test]
    fn a_sentence_waits_while_keys_are_held_or_the_clipboard_is_not_ours() {
        let mut held = Fake { keys_held: true, ..Fake::default() };
        assert_eq!(type_now("按住說話", &mut held, &never), Typed::Later);
        assert!(held.copies.is_empty());
        assert_eq!(held.pastes, 0);
        let mut busy = Fake { clipboard_busy: true, ..Fake::default() };
        assert_eq!(type_now("剪貼簿忙碌", &mut busy, &never), Typed::Later);
        let mut changed = Fake { clipboard_good_for: Some(0), ..Fake::default() };
        assert_eq!(type_now("剪貼簿已變更", &mut changed, &never), Typed::Later);
        let mut cancelled = Fake::default();
        assert_eq!(type_now("已取消", &mut cancelled, &|| true), Typed::Later);
        assert_eq!((busy.pastes, changed.pastes, cancelled.pastes, cancelled.there_asked), (0, 0, 0, 0));
    }

    #[test]
    fn mid_probe_cancellation_prevents_the_direct_write() {
        let cancelled = std::rc::Rc::new(Cell::new(false));
        let mut desk = Fake {
            text_box: true,
            cancel_on_focus: Some((1, cancelled.clone())),
            ..Fake::default()
        };
        assert_eq!(type_now("未交付", &mut desk, &|| cancelled.get()), Typed::Later);
        assert!(desk.written.is_none() && desk.copies.is_empty());
        assert_eq!(desk.pastes, 0);
    }

    #[test]
    fn mid_probe_cancellation_prevents_the_clipboard_write() {
        let cancelled = std::rc::Rc::new(Cell::new(false));
        let mut desk = Fake {
            cancel_on_held: Some(cancelled.clone()),
            ..Fake::default()
        };
        assert_eq!(type_now("未交付", &mut desk, &|| cancelled.get()), Typed::Later);
        assert!(desk.copies.is_empty());
        assert_eq!(desk.pastes, 0);
    }

    #[test]
    fn mid_probe_cancellation_prevents_the_paste() {
        for (probe, copies) in [(2, 0), (3, 1)] {
            let cancelled = std::rc::Rc::new(Cell::new(false));
            let mut desk = Fake {
                cancel_on_focus: Some((probe, cancelled.clone())),
                ..Fake::default()
            };
            assert_eq!(type_now("未交付", &mut desk, &|| cancelled.get()), Typed::Later);
            // A pre-copy cancellation leaves the clipboard alone. An
            // already committed copy is not undone, but nothing is pasted.
            assert_eq!((desk.copies.len(), desk.pastes), (copies, 0));
        }
    }

    #[test]
    fn a_sentence_is_not_typed_once_the_user_has_moved_away() {
        let mut gone = Fake { there_for: Some(0), ..Fake::default() };
        assert_eq!(type_now("不能貼錯地方", &mut gone, &never), Typed::Gone);
        assert!(gone.copies.is_empty());
        // The user leaves between the first check and the paste.
        let mut leaving = Fake { there_for: Some(1), ..Fake::default() };
        assert_eq!(type_now("不能貼錯地方", &mut leaving, &never), Typed::Gone);
        assert_eq!((gone.pastes, leaving.pastes), (0, 0));
    }

    #[test]
    fn preview_only_stays_open_without_copying() {
        let mut desk = Fake::default();
        let outcome = deliver("預覽文字", Mode::Preview, &mut desk, &never);
        assert!(desk.copies.is_empty());
        assert_eq!((desk.pastes, desk.there_asked), (0, 0));
        assert!(!outcome.copied && outcome.expand);
    }
}
