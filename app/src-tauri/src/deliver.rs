//! Finishing the text and putting it where the user was typing.
//!
//! The rule that matters: text is pasted only into the place that had the keyboard when recording
//! started. If the user moved on, the text stays in the preview and on the clipboard instead.

use std::sync::Mutex;
use std::time::Duration;

/// The text in Simplified or Traditional. The system converts one character at a time, so a
/// Simplified character that stands for several Traditional ones (后, 里, 并) is settled here by
/// the words around it, and a Traditional word that already uses it (皇后, 鄰里) is kept.
pub fn convert_script(text: &str, simplified: bool) -> String {
    let converted = crate::sys::convert_script(text, simplified);
    if simplified { converted } else { settle_traditional(text, &converted) }
}

/// Words where 后, 里 or 并 is already the right Traditional character.
const KEPT: &[&str] = &[
    "皇后", "王后", "太后", "母后", "封后", "后妃", "后宮", "后宫", "后冠", "后羿", "后土", "天后宮", "天后宫", "后里",
    "公里", "英里", "海里", "華里", "鄰里", "邻里", "鄉里", "乡里", "里長", "里长", "里民", "千里", "萬里", "万里",
    "故里", "里程", "里約", "里约", "并州",
];

/// Characters before 里 that make it 裡, "inside": 這裡, 心裡, 家裡, 日子裡.
const INSIDE: &str = "這这那哪心家手眼夜屋城嘴腦脑肚懷怀窩窝袋子底骨鍋锅";

/// Whether `word` covers position `at` of `text`, with `at` inside it.
fn covered(text: &[char], at: usize, word: &str) -> bool {
    let word: Vec<char> = word.chars().collect();
    (at.saturating_sub(word.len() - 1)..=at).any(|start| text.get(start..start + word.len()) == Some(&word[..]))
}

/// The Traditional character for 后, 里 or 并 at `at`, judged by its neighbours.
fn settled(text: &[char], at: usize) -> char {
    let before = at.checked_sub(1).and_then(|i| text.get(i)).copied().unwrap_or(' ');
    let after = text.get(at + 1).copied().unwrap_or(' ');
    match text[at] {
        // 太后悔了 and 王后來 read as 後悔 and 後來, not the queen.
        '后' if "悔來来面".contains(after) => '後',
        '后' if KEPT.iter().any(|word| covered(text, at, word)) => '后',
        '后' => '後',
        '里' if KEPT.iter().any(|word| covered(text, at, word)) => '里',
        '里' if "面頭头邊边".contains(after) || INSIDE.contains(before) => '裡',
        '并' if after == '且' => '並',
        '并' if KEPT.iter().any(|word| covered(text, at, word)) => '并',
        '并' if "合吞兼歸归一".contains(before) || "購购入吞".contains(after) => '併',
        '并' => '並',
        other => other,
    }
}

/// Settle the one-to-many characters of `source` in the system's character-by-character
/// conversion. When the two do not line up, the characters left in the conversion are settled.
fn settle_traditional(source: &str, converted: &str) -> String {
    const OPEN: [char; 3] = ['后', '里', '并'];
    let source: Vec<char> = source.chars().collect();
    let mut text: Vec<char> = converted.chars().collect();
    if source.len() == text.len() {
        // The system may have turned 后 into 後 everywhere; judge each by what was written.
        for (at, &original) in source.iter().enumerate() {
            if OPEN.contains(&original) {
                text[at] = original;
            }
        }
    }
    let context = text.clone();
    for (at, character) in text.iter_mut().enumerate() {
        if OPEN.contains(character) {
            *character = settled(&context, at);
        }
    }
    text.into_iter().collect()
}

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

    /// Process- or window-level identity alone cannot distinguish two input fields.
    fn matches_field(self, current: Self) -> bool {
        self.window != 0 && self.process != 0 && self.focus != 0 && self == current
    }

    pub fn ours(&self) -> bool {
        self.process == std::process::id()
    }
}

struct Watch {
    /// The last place the keyboard was outside this app.
    outside: Spot,
    /// The windows the keyboard was in lately, newest first: any but the voice window, this app's settings
    /// included. Some, such as the Start menu, are gone again by the time the keyboard is handed back.
    recent: [Spot; 4],
    target: Option<Spot>,
    left: bool,
    field: Option<crate::sys::FieldIdentity>,
    blocked: bool,
    generation: u64,
}

impl Watch {
    fn revoke(&mut self, target: Spot, generation: Option<u64>) {
        if self.target == Some(target) && generation == Some(self.generation) { self.blocked = true; }
    }
    fn observe(&mut self, now: Spot) {
        self.outside = now;
        if self.target.is_some_and(|target| target != now) {
            self.left = true;
        }
    }
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { outside: Spot { window: 0, process: 0, focus: 0 }, recent: [Spot { window: 0, process: 0, focus: 0 }; 4], target: None, left: false, field: None, blocked: false, generation: 0 });

/// Follows the foreground window for the life of the app. `capsule` is the voice window, as `sys::window_id` names it.
pub fn watch(capsule: isize) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        let now = Spot::current();
        if now.window != capsule && crate::sys::can_return(&now) {
            if let Ok(mut watch) = WATCH.lock() {
                visit(&mut watch.recent, now);
            }
        }
        if now.window == 0 || now.ours() {
            continue;
        }
        if let Ok(mut watch) = WATCH.lock() {
            watch.observe(now);
        }
    });
}

/// Gives the keyboard back to where the user was before clicking the voice window. Call it before the window
/// goes, while this program may still choose what is in front. Does nothing when the voice window does not
/// have the keyboard, so a window the user has since moved to keeps it.
pub fn hand_back(capsule: &tauri::WebviewWindow) {
    if !crate::sys::in_front(capsule) { return; }
    let recent = WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).recent;
    if let Some(spot) = way_back(&recent, crate::sys::can_return) {
        crate::sys::hand_over(&spot);
    }
}

/// Puts the window in use first, once, and forgets the oldest.
fn visit(recent: &mut [Spot; 4], now: Spot) {
    let known = recent.iter().position(|spot| spot.window == now.window && spot.process == now.process);
    recent[..=known.unwrap_or(3)].rotate_right(1);
    recent[0] = now;
}

/// The window used last that can still take the keyboard, past a file dialog or Start menu that has closed.
fn way_back(recent: &[Spot], usable: impl Fn(&Spot) -> bool) -> Option<Spot> {
    recent.iter().copied().find(|spot| spot.window != 0 && usable(spot))
}

/// Remembers where the user is typing as recording starts. Clicking the app's own mic button moves
/// the keyboard to this app, so in that case the last place outside it is used.
pub fn begin() -> Spot {
    let now = Spot::current();
    let watch = WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let target = if now.ours() || now.window == 0 { watch.outside } else { now };
    drop(watch);
    let field = capture_start_field(target, now.ours(), crate::sys::bring_forward, Spot::current, crate::sys::capture_field_identity);
    let mut watch = WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    watch.target = Some(target);
    watch.left = false;
    watch.field = field;
    watch.blocked = false;
    watch.generation = watch.generation.wrapping_add(1);
    target
}

fn capture_start_field(
    target: Spot,
    from_app: bool,
    restore: impl FnOnce(&Spot),
    current: impl Fn() -> Spot,
    capture: impl FnOnce(Spot) -> Option<crate::sys::FieldIdentity>,
) -> Option<crate::sys::FieldIdentity> {
    if from_app && target.window != 0 { restore(&target); }
    if current() != target { return None; }
    let field = capture(target)?;
    (current() == target).then_some(field)
}

/// The place recording started from; an empty spot when nothing is being recorded.
pub fn target() -> Spot {
    WATCH.lock().ok().and_then(|watch| watch.target).unwrap_or_default()
}

pub fn end() {
    if let Ok(mut watch) = WATCH.lock() {
        watch.target = None;
        watch.field = None;
    }
}

fn left_target() -> bool {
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
/// selected, the program did not copy, or `cancelled` says the press no longer counts. Blocks for up to about
/// two seconds; call it off the main thread. The clipboard is put back only while it still holds what this copy
/// wrote, so a later copy, such as a newer dictation's, is never replaced by the older text.
pub fn take_selection(cancelled: &dyn Fn() -> bool) -> Option<Selection> {
    // A shortcut still held down would turn Ctrl+C into something else.
    for _ in 0..40 {
        if !crate::sys::modifier_held() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if cancelled() {
        return None;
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
    let written = crate::sys::clipboard_serial();
    let text = clipboard_text();
    if let Some(earlier) = &clipboard {
        if crate::sys::clipboard_serial() == written {
            copy(earlier);
        }
    }
    if cancelled() {
        return None;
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

/// A result copied for the user to paste, with the clipboard still holding it.
const COPIED: &str = "已複製文字・可手動貼上";

impl Outcome {
    /// Whether the preview opened over text that was already inserted, so it may fold back by itself
    /// once left alone. Text that was not inserted stays open until the user deals with it.
    #[cfg(test)]
    fn settles(&self) -> bool {
        self.inserted && self.expand && !self.cancelled
    }

    /// Whether the text was copied and is still on the clipboard, so nothing waits for the user
    /// except a paste they can make themselves.
    pub fn copied_intact(&self) -> bool {
        self.copied && !self.inserted && !self.cancelled && self.message == COPIED
    }

    fn cancelled() -> Self {
        Self { copied: false, inserted: false, cancelled: true, expand: false, message: "已取消" }
    }

    /// A dictation whose every sentence was typed while it was being recorded; nothing is left to deliver.
    pub fn typed() -> Self {
        Self { copied: false, inserted: true, cancelled: false, expand: false, message: "已逐句插入文字" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum ConfirmedWrite {
    Inserted,
    Refused,
    Unknown,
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
    /// A final owned by a background recording must never bring an old window back to the front.
    fn confirmed_target_current(&mut self) -> bool { self.still_there() }
    /// Writes straight into a standard text box, without the clipboard. None when no write was attempted.
    fn write_directly(&mut self, text: &str) -> Option<ConfirmedWrite>;
    fn revoke_insertion(&mut self) {}
    fn insertion_blocked(&self) -> bool { false }
    /// Native B2 delivery. Once claimed, refusal or uncertain delivery never falls through to paste.
    fn write_confirmed(&mut self, _text: &str, _cancelled: &dyn Fn() -> bool) -> Option<ConfirmedWrite> { None }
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
    if desk.insertion_blocked() { return Typed::Gone; }
    if !desk.still_there() {
        return Typed::Gone;
    }
    // A focus or modifier probe can finish after the recording was cancelled or fell back.
    if cancelled() {
        return Typed::Later;
    }
    match desk.write_directly(text) {
        Some(ConfirmedWrite::Inserted) => return Typed::Inserted,
        Some(ConfirmedWrite::Refused | ConfirmedWrite::Unknown) => {
            desk.revoke_insertion();
            return Typed::Gone;
        }
        None => {}
    }
    if desk.held() || cancelled() {
        return Typed::Later;
    }
    if !desk.copy(text) || !desk.clipboard_holds(text) || cancelled() {
        return Typed::Later;
    }
    if !desk.still_there() {
        return Typed::Gone;
    }
    if !cancelled() && desk.paste() { Typed::Inserted } else { Typed::Later }
}

/// Copies and inserts `text` according to `mode`. Never pastes more than once, and never pastes
/// when the user has moved away or the clipboard no longer holds this text.
pub fn deliver(text: &str, mode: Mode, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool) -> Outcome {
    deliver_inner(text, mode, desk, cancelled, false)
}

fn deliver_inner(text: &str, mode: Mode, desk: &mut dyn Desk, cancelled: &dyn Fn() -> bool, generation_bound: bool) -> Outcome {
    if cancelled() {
        return Outcome::cancelled();
    }
    if mode == Mode::Insert && desk.insertion_blocked() {
        return Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "先前輸入結果不明，完整結果保留預覽；不會自動重送" };
    }
    if text.trim().is_empty() {
        return Outcome { copied: false, inserted: false, cancelled: false, expand: false, message: "沒有辨識文字" };
    }
    if mode == Mode::Preview {
        return Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "辨識完成・可編輯後複製" };
    }
    // Windows Unicode clipboard and Edit text terminate at NUL. Keep the whole B2
    // result editable instead of overwriting the clipboard or delivering only a prefix.
    #[cfg(windows)]
    if generation_bound && text.contains('\0') {
        return Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "定稿含無法安全輸入的字元，完整結果保留在預覽" };
    }
    if mode == Mode::Insert {
        desk.wait_released(cancelled);
    }
    if cancelled() {
        return Outcome::cancelled();
    }
    // A B2 final can outlive its capture. Check focus before touching the clipboard, then
    // check the generation after each potentially blocking focus probe. Other engines keep
    // their existing copy-first behavior.
    let initially_aimed = !generation_bound || mode != Mode::Insert || desk.confirmed_target_current();
    if cancelled() { return Outcome::cancelled(); }
    if generation_bound && mode == Mode::Insert {
        if !initially_aimed {
            return Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "輸入位置已變更，結果保留在預覽" };
        }
        if let Some(native) = desk.write_confirmed(text, cancelled) {
            if native != ConfirmedWrite::Inserted { desk.revoke_insertion(); }
            return match native {
                ConfirmedWrite::Inserted => Outcome { copied: false, inserted: true, cancelled: false, expand: false, message: "已輸入文字" },
                ConfirmedWrite::Refused if cancelled() => Outcome::cancelled(),
                ConfirmedWrite::Refused => Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "無法確認欄位可安全寫入，結果保留在預覽" },
                ConfirmedWrite::Unknown => Outcome { copied: false, inserted: false, cancelled: false, expand: true, message: "無法確認已完整輸入，請先檢查欄位；不會自動重送" },
            };
        }
        if cancelled() { return Outcome::cancelled(); }
    }
    let copied = desk.copy(text);
    let mut inserted = false;
    if mode == Mode::Insert && initially_aimed && !cancelled() && desk.still_there() && !cancelled() {
        match desk.write_directly(text) {
            Some(ConfirmedWrite::Inserted) => inserted = true,
            Some(ConfirmedWrite::Refused | ConfirmedWrite::Unknown) => {
                desk.revoke_insertion();
                return Outcome { copied, inserted: false, cancelled: false, expand: true, message: "無法確認欄位是否已輸入，完整結果保留預覽；不會自動重送" };
            }
            None => inserted = copied && desk.clipboard_holds(text) && !cancelled() && desk.still_there() && !cancelled() && desk.paste(),
        }
    }
    let changed = copied && !desk.clipboard_holds(text);
    if !inserted && cancelled() {
        return Outcome { copied, ..Outcome::cancelled() };
    }
    let message = match (changed, inserted, copied) {
        (true, true, _) => "已插入・剪貼簿已變更，結果保留預覽",
        (true, false, _) => "剪貼簿已變更・結果保留預覽",
        (false, true, true) => "已插入並複製文字",
        (false, true, false) => "已插入・剪貼簿忙碌，結果可取回",
        (false, false, true) => COPIED,
        (false, false, false) => "剪貼簿忙碌・結果可取回",
    };
    Outcome { copied, inserted, cancelled: false, expand: changed || !copied || (mode == Mode::Insert && !inserted), message }
}

/// A B2 result owns its final text after the interim preview is cleared. Callers can
/// render the complete fallback without reconstructing it or reading the clipboard.
#[derive(Debug)]
pub struct ConfirmedDelivery {
    pub outcome: Outcome,
    pub preview: Option<String>,
}

impl std::ops::Deref for ConfirmedDelivery {
    type Target = Outcome;
    fn deref(&self) -> &Outcome { &self.outcome }
}

impl crate::recognise::presentation::ConfirmedText {
    /// Consume one confirmed B2 result and recheck its generation during focus and keyboard waits.
    pub fn deliver(self, mode: Mode, desk: &mut dyn Desk, active_round: impl Fn() -> u64) -> ConfirmedDelivery {
        let outcome = deliver_inner(&self.text, mode, desk, &|| active_round() != self.round.get(), true);
        let preview = (outcome.expand && !outcome.cancelled).then_some(self.text);
        ConfirmedDelivery { outcome, preview }
    }
}

/// The real desktop, aimed at the place recording started from.
pub struct Desktop {
    target: Spot,
    /// The clipboard's change counter right after this app wrote to it.
    written: u64,
    /// False for the Codex draft shortcut, where the user is already in the editor they chose.
    watched: bool,
    generation: Option<u64>,
}

impl Desktop {
    pub fn new(target: Spot) -> Self {
        let generation = WATCH.lock().ok().and_then(|watch| (watch.target == Some(target)).then_some(watch.generation));
        Self { target, written: 0, watched: true, generation }
    }

    /// Aims at wherever the keyboard is now, for a paste the user asked for directly.
    pub fn here(target: Spot) -> Self {
        Self { target, written: 0, watched: false, generation: None }
    }

    fn original_field_current(&self) -> bool {
        if !self.watched { return true; }
        let Some(original) = WATCH.lock().ok().and_then(|watch| {
            (watch.target == Some(self.target) && self.generation == Some(watch.generation) && !watch.left && !watch.blocked).then(|| watch.field.clone()).flatten()
        }) else { return false; };
        same_field(Some(&original), crate::sys::capture_field_identity(self.target).as_ref())
    }
}

fn same_field(original: Option<&crate::sys::FieldIdentity>, current: Option<&crate::sys::FieldIdentity>) -> bool {
    matches!((original, current), (Some(a), Some(b)) if a == b)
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
        now.window == self.target.window && now.process == self.target.process && (self.target.focus == 0 || now.focus == self.target.focus)
            && self.original_field_current()
    }

    fn confirmed_target_current(&mut self) -> bool {
        self.target.focus != 0 && !(self.watched && left_target()) && self.target.matches_field(Spot::current())
            && self.original_field_current()
    }

    fn write_confirmed(&mut self, text: &str, cancelled: &dyn Fn() -> bool) -> Option<ConfirmedWrite> {
        // Only the native writer can attest that this is the original editable field.
        // A browser's shared window handle or macOS frontmost PID is not that proof.
        let target = self.target;
        let result = crate::sys::write_confirmed_edit(&target, text, &|| {
            !cancelled() && !(self.watched && left_target()) && target.matches_field(Spot::current())
        });
        Some(result.unwrap_or(ConfirmedWrite::Refused))
    }

    fn write_directly(&mut self, text: &str) -> Option<ConfirmedWrite> {
        crate::sys::write_to_text_box(&self.target, text)
    }

    fn revoke_insertion(&mut self) {
        if self.watched {
            if let Ok(mut watch) = WATCH.lock() {
                watch.revoke(self.target, self.generation);
            }
        }
    }

    fn insertion_blocked(&self) -> bool {
        self.watched && WATCH.lock().map_or(true, |watch| self.generation != Some(watch.generation) || watch.blocked)
    }

    fn paste(&mut self) -> bool {
        !crate::sys::modifier_held() && crate::sys::press_paste()
    }

    fn held(&mut self) -> bool {
        crate::sys::modifier_held()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_keyboard_goes_back_to_a_window_that_is_still_there() {
        let settings = Spot { window: 1, process: 2, focus: 3 };
        let editor = Spot { window: 4, process: 5, focus: 6 };
        let (search, start) = (Spot { window: 7, process: 8, focus: 9 }, Spot { window: 10, process: 11, focus: 12 });
        let mut recent = [Spot::default(); 4];
        assert_eq!(way_back(&recent, |_| true), None);
        for spot in [settings, editor, search, start] { visit(&mut recent, spot); }
        assert_eq!(way_back(&recent, |_| true), Some(start));
        // Both system windows have closed since; the editor before them still takes the keyboard.
        assert_eq!(way_back(&recent, |spot| *spot != search && *spot != start), Some(editor));
        assert_eq!(way_back(&recent, |_| false), None);
    }

    #[test]
    fn each_window_is_remembered_once_newest_first() {
        let at = |window, focus| Spot { window, process: 1, focus };
        let mut recent = [Spot::default(); 4];
        for spot in [at(1, 1), at(2, 1), at(3, 1), at(1, 2), at(1, 3)] { visit(&mut recent, spot); }
        assert_eq!(recent, [at(1, 3), at(3, 1), at(2, 1), Spot::default()]);
        visit(&mut recent, at(4, 1));
        visit(&mut recent, at(5, 1));
        assert_eq!(recent, [at(5, 1), at(4, 1), at(1, 3), at(3, 1)]);
    }

    #[test]
    fn the_mic_button_restores_the_original_target_before_capturing_its_field() {
        use crate::sys::FieldIdentity::Accessibility;
        let original = Spot { window: 10, process: 20, focus: 30 };
        let app = Spot { window: 40, process: 50, focus: 60 };
        let current = Cell::new(app);
        let captured = capture_start_field(original, true, |target| {
            assert_eq!(*target, original);
            current.set(original);
        }, || current.get(), |target| {
            assert_eq!(current.get(), original);
            assert_eq!(target, original);
            Some(Accessibility { process: 20, runtime: vec![3, 1] })
        });
        assert_eq!(captured, Some(Accessibility { process: 20, runtime: vec![3, 1] }));
        assert!(capture_start_field(original, true, |_| current.set(app), || current.get(), |_| panic!("failed restoration cannot capture a substitute")).is_none());
        current.set(original);
        assert!(capture_start_field(original, false, |_| panic!("shortcut keeps focus"), || current.get(), |_| {
            current.set(Spot { focus: 31, ..original });
            Some(Accessibility { process: 20, runtime: vec![3, 2] })
        }).is_none());
        current.set(original);
        assert_eq!(capture_start_field(original, false, |_| panic!("shortcut keeps focus"), || current.get(), |_| {
            Some(Accessibility { process: 20, runtime: vec![3, 1] })
        }), captured);
    }

    #[test]
    fn leaving_a_field_and_returning_does_not_restore_automatic_delivery() {
        let original = Spot { window: 10, process: 20, focus: 30 };
        let mut watch = Watch { outside: original, recent: [original; 4], target: Some(original), left: false, field: None, blocked: false, generation: 1 };
        watch.observe(original);
        assert!(!watch.left);
        watch.observe(Spot { focus: 31, ..original });
        assert!(watch.left);
        watch.observe(original);
        assert!(watch.left);
    }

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
        text_box: bool,
        written: Option<String>,
        confirmed_write: Option<ConfirmedWrite>,
        pastes: u32,
        waits: u32,
        cancel_on_wait: Option<std::rc::Rc<Cell<bool>>>,
        cancel_on_focus: Option<(u32, std::rc::Rc<Cell<bool>>)>,
        cancel_on_held: Option<std::rc::Rc<Cell<bool>>>,
        keys_held: bool,
        field_identity: Option<(Option<crate::sys::FieldIdentity>, Option<crate::sys::FieldIdentity>)>,
        direct_result: Option<ConfirmedWrite>,
        blocked: bool,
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
            self.there_for.map_or(true, |limit| self.there_asked <= limit)
                && self.field_identity.as_ref().map_or(true, |(start, now)| same_field(start.as_ref(), now.as_ref()))
        }
        fn write_directly(&mut self, text: &str) -> Option<ConfirmedWrite> {
            if let Some(result) = self.direct_result { return Some(result); }
            if self.text_box {
                self.written = Some(text.to_string());
            }
            self.text_box.then_some(ConfirmedWrite::Inserted)
        }
        fn revoke_insertion(&mut self) { self.blocked = true; }
        fn insertion_blocked(&self) -> bool { self.blocked }
        fn write_confirmed(&mut self, _: &str, _: &dyn Fn() -> bool) -> Option<ConfirmedWrite> {
            self.confirmed_write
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

    /// Lifecycle acceptance (SPEC T07, T10): text goes only into the field the round started in, at most
    /// once; another field in the same window or another window gets nothing typed, and a round that was
    /// cancelled or replaced before its result arrived leaves the clipboard and the field alone.
    #[test]
    fn lifecycle_t07_t10_only_the_starting_field_receives_text_and_only_once() {
        use crate::sys::FieldIdentity::Accessibility;
        let field_a = || Accessibility { process: 42, runtime: vec![7, 1] };
        let field_b = || Accessibility { process: 42, runtime: vec![7, 2] };

        let mut same = Fake { field_identity: Some((Some(field_a()), Some(field_a()))), ..Default::default() };
        let delivered = deliver("語音甲", Mode::Insert, &mut same, &never);
        assert!(delivered.inserted && !delivered.expand);
        assert_eq!((same.pastes, same.copies.as_slice()), (1, ["語音甲".to_string()].as_slice()));

        let mut other_field = Fake { field_identity: Some((Some(field_a()), Some(field_b()))), ..Default::default() };
        let moved = deliver("語音甲", Mode::Insert, &mut other_field, &never);
        assert!(!moved.inserted && moved.expand, "same window, field B");
        assert_eq!(other_field.pastes, 0);
        assert!(other_field.written.is_none());

        let mut other_window = Fake { there_for: Some(0), text_box: true, ..Default::default() };
        let away = deliver("語音甲", Mode::Insert, &mut other_window, &never);
        assert!(!away.inserted && away.expand, "another window");
        assert_eq!(other_window.pastes, 0);
        assert!(other_window.written.is_none());

        // A sentence typed while recording does not follow the user to field B either.
        let mut sentence = Fake { field_identity: Some((Some(field_a()), Some(field_b()))), ..Default::default() };
        assert!(matches!(type_now("語音乙", &mut sentence, &never), Typed::Gone));
        assert_eq!((sentence.pastes, sentence.copies.len()), (0, 0));

        let late = || true;
        for mode in [Mode::Insert, Mode::Copy, Mode::Preview] {
            let mut desk = Fake { text_box: true, ..Default::default() };
            let result = deliver("語音甲", mode, &mut desk, &late);
            assert!(result.cancelled, "{mode:?}");
            assert!(desk.copies.is_empty() && desk.pastes == 0 && desk.written.is_none(), "{mode:?} touched the desktop");
        }
        let mut desk = Fake { text_box: true, ..Default::default() };
        assert!(matches!(type_now("語音乙", &mut desk, &late), Typed::Later));
        assert!(desk.copies.is_empty() && desk.pastes == 0 && desk.written.is_none());
    }

    #[test]
    fn batch_delivery_distinguishes_editable_elements_in_a_shared_browser_window() {
        use crate::sys::FieldIdentity::Accessibility;
        let first = || Accessibility { process: 42, runtime: vec![3, 10, 1] };
        for (current, inserted) in [
            (Some(first()), true),
            (Some(Accessibility { process: 42, runtime: vec![3, 10, 2] }), false),
            (Some(Accessibility { process: 43, runtime: vec![3, 10, 1] }), false),
            (None, false),
        ] {
            let mut desk = Fake { field_identity: Some((Some(first()), current)), ..Default::default() };
            let result = deliver("這輪定稿", Mode::Insert, &mut desk, &never);
            assert_eq!(result.inserted, inserted);
            assert_eq!(result.expand, !inserted);
            assert_eq!(desk.pastes, u32::from(inserted));
            assert_eq!(desk.copies, ["這輪定稿"]);
        }
        let mut unproven = Fake { field_identity: Some((None, Some(first()))), ..Default::default() };
        let result = deliver("無起始證據", Mode::Insert, &mut unproven, &never);
        assert!(!result.inserted && result.expand);
        assert_eq!(unproven.pastes, 0);
        assert_eq!(unproven.copies, ["無起始證據"]);
    }

    #[test]
    fn a_direct_write_timeout_or_refusal_cannot_be_retried_by_a_sentence_or_final() {
        for failure in [ConfirmedWrite::Unknown, ConfirmedWrite::Refused] {
            let mut streaming = Fake { direct_result: Some(failure), ..Default::default() };
            assert!(matches!(type_now("逐句文字", &mut streaming, &never), Typed::Gone));
            streaming.direct_result = None;
            let final_result = deliver("整輪定稿", Mode::Insert, &mut streaming, &never);
            assert!(!final_result.inserted && final_result.expand);
            assert_eq!(streaming.pastes, 0);
            assert!(streaming.copies.is_empty());
            let mut batch = Fake { direct_result: Some(failure), ..Default::default() };
            let first = deliver("整輪文字", Mode::Insert, &mut batch, &never);
            assert!(!first.inserted && first.expand);
            let repeat = deliver("整輪文字", Mode::Insert, &mut batch, &never);
            assert!(!repeat.inserted && repeat.expand);
            assert_eq!(batch.pastes, 0);
            assert_eq!(batch.copies, ["整輪文字"]);
        }
        let mut unsupported = Fake::default();
        assert!(matches!(type_now("可貼上的欄位", &mut unsupported, &never), Typed::Inserted));
        assert_eq!(unsupported.pastes, 1);
        assert_eq!(unsupported.copies, ["可貼上的欄位"]);
    }

    #[test]
    fn a_late_write_failure_cannot_revoke_a_new_round_in_the_same_field() {
        let original = Spot { window: 10, process: 20, focus: 30 };
        let mut watch = Watch { outside: original, recent: [original; 4], target: Some(original), left: false, field: None, blocked: false, generation: 2 };
        watch.revoke(original, Some(1));
        assert!(!watch.blocked);
        watch.revoke(original, Some(2));
        assert!(watch.blocked);
    }

    #[test]
    fn cancelling_ordinary_final_during_a_focus_probe_prevents_a_late_write() {
        // The copy happened before probing. Preserve that fact without writing or
        // pasting the final after cancellation, even if the probe returned true.
        for (text_box, probe) in [(true, 1), (false, 2)] {
            let cancelled = std::rc::Rc::new(Cell::new(false));
            let mut desk = Fake { text_box, cancel_on_focus: Some((probe, cancelled.clone())), ..Fake::default() };
            let result = deliver("晚到的句子", Mode::Insert, &mut desk, &|| cancelled.get());
            assert!(result.copied && result.cancelled && !result.inserted);
            assert_eq!(desk.copies, ["晚到的句子"]);
            assert!(desk.written.is_none());
            assert_eq!(desk.pastes, 0);
        }
    }

    #[test]
    fn confirmed_b2_text_uses_the_current_round_and_original_field_only() {
        use crate::recognise::{presentation::project, session::{Notice, Output}};
        use crate::streaming_preview::Preview;
        use std::num::NonZeroU64;
        let id = NonZeroU64::new(3).unwrap();
        let finished = || Notice { run: id, output: Output::Completed(Some("原欄位".into())) };
        let mut view = Preview::default();
        for (active, focused, text_box, cancel_on_probe, inserted, copied, cancelled) in [
            (3, true, true, None, true, true, false),
            (3, false, true, None, false, false, false),
            (4, true, true, None, false, false, true),
            // First focus query precedes the clipboard write. Later queries come after it.
            (3, true, true, Some(1), false, false, true),
            (3, true, true, Some(2), false, true, true),
            (3, true, false, Some(3), false, true, true),
        ] {
            view.begin(3);
            let (_, final_text) = project(&mut view, finished());
            let lost = std::rc::Rc::new(Cell::new(false));
            let mut desk = Fake {
                there_for: (!focused).then_some(0), text_box,
                cancel_on_focus: cancel_on_probe.map(|n| (n, lost.clone())), ..Fake::default()
            };
            let result = final_text.unwrap().deliver(Mode::Insert, &mut desk, || if lost.get() { 4 } else { active });
            assert_eq!((result.inserted, result.copied, result.cancelled), (inserted, copied, cancelled));
            assert_eq!(desk.copies.len(), usize::from(copied));
            assert_eq!(desk.written.as_deref(), inserted.then_some("原欄位"));
            assert_eq!(desk.pastes, 0);
            assert!(project(&mut view, finished()).1.is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn b2_embedded_nul_preserves_full_preview_and_never_touches_the_desk() {
        use crate::recognise::presentation::ConfirmedText;
        let text = "急診 ECG\0🙂 第二段";
        for mode in [Mode::Insert, Mode::Copy] {
            for active in [7, 8] {
                let mut desk = Fake { text_box: true, ..Default::default() };
                let confirmed = ConfirmedText { round: 7.try_into().unwrap(), text: text.into() };
                let result = confirmed.deliver(mode, &mut desk, || active);
                assert_eq!(result.cancelled, active != 7);
                assert!(!result.copied && !result.inserted);
                assert_eq!(result.preview.as_deref(), (active == 7).then_some(text));
                assert_eq!((desk.waits, desk.there_asked, desk.clipboard_reads, desk.pastes), (0, 0, 0, 0));
                assert!(desk.copies.is_empty() && desk.written.is_none());
            }
        }
    }

    #[test]
    fn b2_requires_the_same_nonzero_process_window_and_input_control() {
        let original = Spot { window: 10, process: 20, focus: 30 };
        assert!(original.matches_field(original));
        for other in [Spot { window: 11, ..original }, Spot { process: 21, ..original },
            Spot { focus: 31, ..original }, Spot { focus: 0, ..original }] {
            assert!(!original.matches_field(other));
        }
        for unproven in [Spot { window: 0, ..original }, Spot { process: 0, ..original }, Spot { focus: 0, ..original }] {
            assert!(!unproven.matches_field(unproven));
        }
    }

    #[test]
    fn unverified_desktop_fields_refuse_b2_without_touching_the_pasteboard() {
        // No live app is probed: a missing control cannot prove the target even on an active PID.
        let mut desk = Desktop::new(Spot { window: 10, process: 20, focus: 0 });
        assert!(!desk.confirmed_target_current());
        assert!(matches!(desk.write_confirmed("姓名🙂", &never), Some(ConfirmedWrite::Refused)));
    }

    #[test]
    fn claimed_native_write_never_copies_or_retries_even_when_uncertain() {
        for native in [ConfirmedWrite::Inserted, ConfirmedWrite::Refused, ConfirmedWrite::Unknown] {
            let mut desk = Fake { confirmed_write: Some(native), text_box: true, ..Default::default() };
            let result = deliver_inner("繁中 API 🙂", Mode::Insert, &mut desk, &never, true);
            assert_eq!(result.inserted, native == ConfirmedWrite::Inserted);
            assert_eq!(result.expand, native != ConfirmedWrite::Inserted);
            assert!(!result.copied && !result.cancelled && desk.copies.is_empty());
            assert_eq!((desk.pastes, desk.written), (0, None));
        }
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
    fn one_to_many_characters_follow_the_words_around_them() {
        let settle = |text: &str| settle_traditional(text, text);
        assert_eq!(settle("然后我們去這里，并且合并兩個檔案"), "然後我們去這裡，並且合併兩個檔案");
        assert_eq!(settle("三天后見；后來心里明白，里面一并寄出"), "三天後見；後來心裡明白，裡面一併寄出");
        // Traditional words that already use these characters stay as written.
        assert_eq!(settle("皇后與太后走了三公里到鄰里長家"), "皇后與太后走了三公里到鄰里長家");
        assert_eq!(settle("后里的里程與并州"), "后里的里程與并州");
        assert_eq!(settle("他太后悔了"), "他太後悔了");
        // A system that already chose 後 for every 后 is judged by what was written.
        assert_eq!(settle_traditional("皇后之后", "皇後之後"), "皇后之後");
        // Text that does not line up is still settled where the characters remain.
        assert_eq!(settle_traditional("然后x", "然后"), "然後");
        assert_eq!(settle("後來在這裡"), "後來在這裡");
    }

    #[test]
    fn traditional_conversion_settles_codex_output() {
        assert_eq!(convert_script("然后我们去这里，并且合并两个文件", false), "然後我們去這裡，並且合併兩個文件");
        assert_eq!(convert_script("皇后住在鄰里", false), "皇后住在鄰里");
        assert_eq!(convert_script("然后", true), "然后");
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
        let cancelled = std::rc::Rc::new(Cell::new(false));
        let mut desk = Fake {
            cancel_on_focus: Some((2, cancelled.clone())),
            ..Fake::default()
        };
        assert_eq!(type_now("未交付", &mut desk, &|| cancelled.get()), Typed::Later);
        // Copy was already permitted before the second focus check.
        assert_eq!(desk.copies, ["未交付"]);
        assert_eq!(desk.pastes, 0);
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
