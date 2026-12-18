//! The voice window's shapes and where each one sits on screen.
//!
//! The keycap is the anchor. Docked, the window is only the keycap, against the left or right edge.
//! Opened, a pill grows from the keycap towards the middle of the screen, and the editor hangs
//! below the pill, or above it when there is no room below, so the keycap never moves.
//! While a dictation is recorded or recognised the window is always the slim pill, since it only shows the
//! mark and a clock. Every size is a multiple of 4 logical pixels, so at 100, 125, 150 and 175% each one is
//! a whole number of device pixels and the page is never larger than its window.

use crate::settings::FloatVisibility;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// The keycap alone, at the left or right edge of the screen.
    Docked,
    /// Small status pill for a dictation or a successful insertion.
    Compact,
    /// The keycap with a pill beside it holding the status and the recognised text.
    Bar,
    /// The pill with the recognised text open for editing on a card beside it.
    Editor,
}

/// The docked button, a circle that fills its window, and the height of the row every shape keeps its top on.
const ROW: f64 = 56.0;
/// The pill: one outlined row as tall as its contents (style.css draws it 46 pixels high inside a 1-pixel edge).
const BAR_HEIGHT: f64 = 48.0;
/// The width of the opened pill, shared by the editor card and the captions so the row does not move.
const BAR_WIDTH: f64 = 360.0;
/// The editor card: the pill's row plus a card the recognised text is edited in.
const EDITOR_HEIGHT: f64 = 240.0;
/// The slim status pill's height. Its width follows what it says; see `Slim`.
const SLIM_HEIGHT: f64 = 24.0;
/// The slim pill's widths, each a multiple of 4. The pill takes the narrowest that holds what it says.
const SLIM_WIDTHS: [f64; 4] = [64.0, 68.0, 80.0, 92.0];
/// The slim pill opened for captions.
const STREAMING_HEIGHT: f64 = 152.0;
/// The slim pill with a problem in it: the same outline, wide and tall enough for two short lines.
/// The longest messages do not fit two lines even at this width; they end with an ellipsis, and the whole
/// sentence is in the tooltip and is what a screen reader hears.
const ALERT: (f64, f64) = (320.0, 48.0);

/// What the slim pill says beside the mark. Each outcome gets its own short words; the whole sentence stays
/// in the tooltip and is what a screen reader hears.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Slim {
    /// The time since the microphone opened, which the page counts itself (00:00 to 10:00).
    #[default]
    Clock,
    Preparing,
    Recognising,
    Ready,
    Recognised,
    Inserted,
    Unconfirmed,
    CopyByHand,
    KeptPreview,
    Copied,
    Pasted,
    /// A problem, which the page shows whole in the two-line outline (`ALERT`).
    Problem,
}

impl Slim {
    #[cfg(test)]
    const ALL: [Slim; 12] = [Slim::Clock, Slim::Preparing, Slim::Recognising, Slim::Ready, Slim::Recognised, Slim::Inserted,
        Slim::Unconfirmed, Slim::CopyByHand, Slim::KeptPreview, Slim::Copied, Slim::Pasted, Slim::Problem];

    /// What the slim pill says for a state of the voice session. Only a sentence that starts by saying the text
    /// went in counts as inserted; an unconfirmed write never does.
    pub fn of(state: crate::Phase, capturing: bool, message: &str) -> Slim {
        use crate::Phase;
        match state {
            Phase::Recording if capturing => Slim::Clock,
            Phase::Recording => Slim::Preparing,
            Phase::Working => Slim::Recognising,
            Phase::Idle => Slim::Ready,
            Phase::Retry | Phase::Error => Slim::Problem,
            Phase::Done | Phase::Sent => {
                let after = message.strip_prefix('已').map(|rest| rest.strip_prefix("逐句").or_else(|| rest.strip_prefix("即時")).unwrap_or(rest));
                if message.contains("無法確認") { Slim::Unconfirmed }
                else if message.starts_with("請點複製") { Slim::CopyByHand }
                else if after.is_some_and(|rest| rest.starts_with("插入") || rest.starts_with("輸入")) { Slim::Inserted }
                else if ["預覽", "取回", "可編輯"].iter().any(|word| message.contains(word)) { Slim::KeptPreview }
                else if message.starts_with("已複製") { Slim::Copied }
                else if message.starts_with("已送出") { Slim::Pasted }
                else { Slim::Recognised }
            }
        }
    }

    /// The words, or nothing for the clock and for a problem, which the page writes itself.
    pub fn words(self) -> &'static str {
        match self {
            Slim::Clock | Slim::Problem => "",
            Slim::Preparing => "準備中",
            Slim::Recognising => "辨識中",
            Slim::Ready => "可以錄音",
            Slim::Recognised => "辨識完成",
            Slim::Inserted => "✓ 已輸入",
            Slim::Unconfirmed => "未確認輸入",
            Slim::CopyByHand => "請手動複製",
            Slim::KeptPreview => "保留預覽",
            Slim::Copied => "已複製",
            Slim::Pasted => "已送出",
        }
    }

    /// The width the pill needs for these words in logical pixels, measured in Edge with style.css: the 1-pixel
    /// edge, the 22-pixel mark, the words in 12-pixel type, 6 pixels and the far edge. Five tabular digits take
    /// 31 pixels and each Chinese character 12. A problem takes the widest, though it is shown in `ALERT`.
    fn needs(self) -> f64 {
        match self {
            Slim::Clock => 61.0,
            Slim::Preparing | Slim::Recognising | Slim::Copied | Slim::Pasted => 66.0,
            Slim::Ready | Slim::Recognised | Slim::Inserted | Slim::KeptPreview => 78.0,
            Slim::Unconfirmed | Slim::CopyByHand | Slim::Problem => 90.0,
        }
    }

    /// The narrowest of `SLIM_WIDTHS` that holds the words.
    fn width(self) -> f64 {
        SLIM_WIDTHS.into_iter().find(|width| *width >= self.needs()).unwrap_or(SLIM_WIDTHS[SLIM_WIDTHS.len() - 1])
    }

    fn size(self) -> (f64, f64) {
        (self.width(), SLIM_HEIGHT)
    }
}

impl Layout {
    /// Width and height in logical pixels; the slim pill's width also depends on what it says (`frame`).
    fn size(self) -> (f64, f64) {
        match self {
            Layout::Docked => (ROW, ROW),
            Layout::Compact => Slim::Clock.size(),
            Layout::Bar => (BAR_WIDTH, BAR_HEIGHT),
            Layout::Editor => (BAR_WIDTH, EDITOR_HEIGHT),
        }
    }

    /// The shape actually shown: while a dictation runs, the pill is always the slim one.
    fn while_dictating(self, short: bool) -> Layout {
        if short && self == Layout::Bar { Layout::Compact } else { self }
    }
}

/// Where the user last left the keycap, in physical pixels.
#[derive(Default, Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
struct Saved {
    /// The top of the keycap's row.
    dock_y: Option<i32>,
    /// Whether the keycap sits at the left edge; files from before keep it on the right.
    #[serde(default)]
    dock_left: bool,
}

pub struct Place {
    visibility: FloatVisibility,
    /// Set only by verified foreground ownership, never by the legacy ready/wake event.
    profile_here: bool,
    /// Explicit tray/editor access must remain usable, even when the capsule takes focus.
    passive: bool,
    pub layout: Layout,
    saved: Saved,
    // Programmatic placement also raises Moved. It must not become a user drag.
    positioned: Option<(i32, i32)>,
    unsaved: bool,
    /// Whether a dictation is being recorded or recognised, which keeps the pill slim.
    short: bool,
    streaming_preview: bool,
    /// Whether the slim pill is showing a problem, which needs two lines and its own buttons.
    alert: bool,
    /// Whether the editor last opened above the keycap's row.
    above: bool,
    /// What the slim pill says, which sets its width.
    slim: Slim,
}

/// The part of a monitor not covered by the taskbar.
#[derive(Clone, Copy)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    fn of(monitor: &Monitor) -> Self {
        let work = monitor.work_area();
        Self {
            left: work.position.x,
            top: work.position.y,
            right: work.position.x + work.size.width as i32,
            bottom: work.position.y + work.size.height as i32,
        }
    }
}

/// A length in logical pixels as whole device pixels, rounded up so the window is never smaller
/// than what the page draws in it (37.5 at 125% becomes 38). The tolerance keeps an exact product,
/// such as 30 × 1.1, from gaining a pixel through floating-point error.
fn device_pixels(logical: f64, scale: f64) -> i32 {
    (logical * scale - 1e-6).ceil() as i32
}

/// A window size in logical pixels as whole device pixels.
fn device_size((width, height): (f64, f64), scale: f64) -> (i32, i32) {
    (device_pixels(width, scale), device_pixels(height, scale))
}

/// Where a window of `size` goes, and whether the editor opens above the keycap's row.
/// The keycap's row stays where the user left it; the window is kept fully inside `area`.
/// The slim pill keeps the edge the user dragged it to, where its mark is, so it grows and shrinks with what it
/// says without the mark moving. Before any drag it sits in the middle of the screen with the clock's width
/// centred, and keeps that pill's mark-side edge for the other widths. Taller frames (a problem, captions)
/// are centred themselves.
fn corner(layout: Layout, size: (i32, i32), area: Area, scale: f64, saved: &Saved) -> ((i32, i32), bool) {
    let row = device_pixels(if layout == Layout::Compact { SLIM_HEIGHT } else { ROW }, scale);
    let x = if layout == Layout::Compact && saved.dock_y.is_none() {
        if size.1 <= row {
            let clock = device_pixels(Slim::Clock.width(), scale);
            let left = area.left + (area.right - area.left - clock) / 2;
            if saved.dock_left { left } else { left + clock - size.0 }
        } else {
            area.left + (area.right - area.left - size.0) / 2
        }
    } else if saved.dock_left { area.left } else { area.right - size.0 };
    let top = saved.dock_y.unwrap_or(area.bottom - row - (120.0 * scale).round() as i32).min(area.bottom - row).max(area.top);
    let above = layout != Layout::Docked && size.1 > row && top + size.1 > area.bottom;
    let y = if above { top + row - size.1 } else { top };
    ((x.min(area.right - size.0).max(area.left), y.min(area.bottom - size.1).max(area.top)), above)
}

/// Which way the window grows, for the page to lay out the keycap, pill and card.
#[derive(Clone, Copy, Serialize)]
pub struct Side {
    pub left: bool,
    pub above: bool,
}

fn file() -> std::path::PathBuf {
    crate::paths::data().join("voice-window.json")
}

pub fn start() -> Mutex<Place> {
    let mut saved: Saved = std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    // Earlier versions could save the parked position of a minimised window.
    saved.dock_y = saved.dock_y.filter(|y| *y > -30000);
    Mutex::new(Place { visibility: crate::Settings::load().float_visibility, profile_here: false, passive: false, layout: Layout::Docked, saved, positioned: None, unsaved: false, short: false, streaming_preview: false, alert: false, above: false, slim: Slim::Ready })
}

/// Notes what the slim pill now says. A slim pill on screen takes the width for it at once, keeping its mark
/// where it is; any other shape takes it the next time it becomes the slim pill.
pub fn say(app: &AppHandle, slim: Slim) {
    let resize = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        let before = frame(place.layout, place.streaming_preview, place.alert, place.slim);
        place.slim = slim;
        place.layout == Layout::Compact && frame(place.layout, place.streaming_preview, place.alert, slim) != before
    };
    if resize && in_sight(app) {
        place_window(app, Layout::Compact, false);
    }
}

fn effective_visibility(value: FloatVisibility, platform: &str) -> FloatVisibility {
    if value == FloatVisibility::Follow && platform != "windows" { FloatVisibility::Brief } else { value }
}

pub fn visibility(app: &AppHandle) -> FloatVisibility {
    let value = app.state::<Mutex<Place>>().lock().unwrap_or_else(|e| e.into_inner()).visibility;
    effective_visibility(value, crate::sys::PLATFORM)
}

fn permits_automatic(mode: FloatVisibility, profile_here: bool) -> bool {
    match mode {
        FloatVisibility::Hidden => false,
        FloatVisibility::Follow => profile_here,
        FloatVisibility::Always | FloatVisibility::Brief => true,
    }
}

fn automatic_voice(app: &AppHandle) -> bool {
    visibility(app) != FloatVisibility::Hidden
}

/// Present only from a foreground-verified observation. Transport owners must filter stale loss
/// events before calling this, and invalidate the observation when the foreground owner changes.
pub fn refresh_profile_presence(app: &AppHandle) {
    let here = visibility(app) == FloatVisibility::Follow && crate::sys::tingzi_profile_at_focus();
    set_profile_presence(app, here, crate::profile_idle(app));
}

fn set_profile_presence(app: &AppHandle, here: bool, idle: bool) {
    let (changed, passive) = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        (std::mem::replace(&mut place.profile_here, here) != here, place.passive)
    };
    if !changed || visibility(app) != FloatVisibility::Follow { return; }
    if !here {
        // The preference governs the idle presence; active voice, errors and
        // explicit recovery are not affected by a TSF lifecycle notification.
        if passive && current(app) == Layout::Docked { hide(app); }
    } else if idle && !app.get_webview_window("capsule").and_then(|w| w.is_visible().ok()).unwrap_or(true) {
        rest(app);
    }
}

pub fn set_visibility(app: &AppHandle, value: FloatVisibility) {
    app.state::<Mutex<Place>>().lock().unwrap_or_else(|e| e.into_inner()).visibility = value;
    ROUND.fetch_add(1, Ordering::SeqCst);
    SHRINK.fetch_add(1, Ordering::SeqCst);
}

pub fn current(app: &AppHandle) -> Layout {
    app.state::<Mutex<Place>>().lock().map(|place| place.layout).unwrap_or(Layout::Bar)
}

/// The side the keycap is on, as the page last heard it.
pub fn side(app: &AppHandle) -> Side {
    app.state::<Mutex<Place>>().lock().map(|place| Side { left: place.saved.dock_left, above: place.above }).unwrap_or(Side { left: false, above: false })
}

/// Gives the window a shape the user explicitly requested, invalidating an old auto-hide.
pub fn arrange(app: &AppHandle, layout: Layout) {
    ROUND.fetch_add(1, Ordering::SeqCst);
    {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        place.passive = false;
        place.alert = false;
    }
    place(app, layout);
}

/// Gives the window a shape for what is happening, without changing where it returns to.
pub fn reshape(app: &AppHandle, layout: Layout) {
    // A shrink from a previous observation must not make a lost profile visible again.
    let show = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        place.passive = true;
        place.alert = false;
        let mode = effective_visibility(place.visibility, crate::sys::PLATFORM);
        let show = if layout == Layout::Docked {
            permits_automatic(mode, place.profile_here && (mode != FloatVisibility::Follow || crate::sys::tingzi_profile_at_focus()))
        } else {
            mode != FloatVisibility::Hidden
        };
        if !show { place.layout = layout; }
        show
    };
    // Nothing fades: a shape that goes, goes at once.
    if show { place(app, layout); } else { hide(app); }
}

/// Shows a problem in the slim pill's outline, grown to two lines, until the next dictation or result.
pub fn alert(app: &AppHandle) {
    // An insertion's pending fold-away must not take the problem with it.
    ROUND.fetch_add(1, Ordering::SeqCst);
    let show = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        place.passive = true;
        place.alert = true;
        place.streaming_preview = false;
        effective_visibility(place.visibility, crate::sys::PLATFORM) != FloatVisibility::Hidden
    };
    if show { place(app, Layout::Compact); } else { hide(app); }
}

/// Keeps the pill slim while a dictation is recorded or recognised, and lets it open again for the result.
/// A dictation that starts while the pill or the editor is open shrinks them first; see `shrink_for_work`.
pub fn shorten(app: &AppHandle, short: bool) {
    let mut closed_captions = false;
    let changed = app.state::<Mutex<Place>>().lock().ok().and_then(|mut place| {
        let changed = std::mem::replace(&mut place.short, short) != short;
        // Captions open the slim pill for one dictation only; the next one starts slim again.
        if changed { closed_captions = std::mem::replace(&mut place.streaming_preview, false); }
        changed.then_some(place.layout)
    });
    if closed_captions { let _ = app.emit("captions", false); }
    let Some(layout) = changed else { return };
    // Any change stops a shrink that is still waiting for the page.
    SHRINK.fetch_add(1, Ordering::SeqCst);
    // A terminal or cancellation chooses its own layout (or hides) immediately.
    // Do not flash a full-width bar on the way to that destination.
    if short && automatic_voice(app) && matches!(layout, Layout::Bar | Layout::Editor) {
        shrink_for_work(app, layout);
    }
}

/// With captions on, the slim pill opens only once the first words can be read, and stays open for the
/// rest of that dictation even if the captions empty for a moment, so it never grows and shrinks again.
pub fn show_streaming_preview(app: &AppHandle, has_text: bool) {
    if !has_text || !crate::Settings::load().float_captions {
        return;
    }
    let layout = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        if !place.short || place.streaming_preview { return; }
        place.streaming_preview = true;
        place.layout
    };
    let _ = app.emit("captions", true);
    // An editor still waiting to shrink takes the open size when it lands; see shrink_for_work.
    if layout == Layout::Compact {
        place_window(app, Layout::Compact, false);
    }
}

/// Counts the shrinks for a dictation; a newer one, or the dictation ending, makes an older one stand down.
static SHRINK: AtomicU64 = AtomicU64::new(0);
/// The shrink still waiting for the window's own thread, or 0.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Whether the window is about to shrink for a dictation.
pub fn shrinking() -> bool {
    let pending = PENDING.load(Ordering::SeqCst);
    pending != 0 && pending == SHRINK.load(Ordering::SeqCst)
}

/// Shrinks the open pill, or the editor, to the slim pill of a dictation, on the window's own thread and
/// without waiting for any animation.
fn shrink_for_work(app: &AppHandle, from: Layout) {
    let round = SHRINK.fetch_add(1, Ordering::SeqCst) + 1;
    PENDING.store(round, Ordering::SeqCst);
    let wanted = work_layout(crate::Settings::load().float_captions);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = PENDING.compare_exchange(round, 0, Ordering::SeqCst, Ordering::SeqCst);
        let still = handle.state::<Mutex<Place>>().lock().map(|place| place.short && place.layout == from).unwrap_or(false);
        if still && SHRINK.load(Ordering::SeqCst) == round {
            reshape(&handle, wanted);
        }
    });
}

/// Counts the put-aways asked for; a newer dictation or put-away makes an older one stand down.
static ROUND: AtomicU64 = AtomicU64::new(0);

/// Counts the times the window was put in sight; a queued hide that sees a newer one leaves the window up.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Whether the floating window is on screen now.
pub fn in_sight(app: &AppHandle) -> bool {
    app.get_webview_window("capsule").is_some_and(|window| window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false))
}

/// Whether the window is on screen showing a problem in the slim outline, which the page puts away itself.
pub fn alert_in_sight(app: &AppHandle) -> bool {
    let alert = app.state::<Mutex<Place>>().lock().map(|place| place.alert && place.layout == Layout::Compact).unwrap_or(false);
    alert && in_sight(app)
}

/// Only a current hide may invalidate the pending timer. A newer notice owns its own timer.
fn claim_hide(round: &AtomicU64, expected: u64, shown: u64, current_shown: u64) -> bool {
    shown == current_shown && round.compare_exchange(expected, expected.wrapping_add(1), Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Hides the floating window without closing the recorder, settings or tray.
pub fn hide(app: &AppHandle) {
    // Key releases may arrive off the window thread. Keep the native hide and
    // the page reset together, and don't clear a more recent recording or reveal.
    let round = ROUND.load(Ordering::SeqCst);
    let shown = SHOWN.load(Ordering::SeqCst);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !claim_hide(&ROUND, round, shown, SHOWN.load(Ordering::SeqCst)) { return; }
        if let Some(window) = handle.get_webview_window("capsule") {
            crate::sys::conceal(&window);
        }
        // Clear the last page frame so the next appearance never shows the old one first.
        let _ = handle.emit("hidden", ());
    });
}

/// Settle after cancellation, explicit dismissal or successful insertion.
pub fn rest(app: &AppHandle) {
    match visibility(app) {
        FloatVisibility::Always | FloatVisibility::Follow => {
            ROUND.fetch_add(1, Ordering::SeqCst);
            reshape(app, Layout::Docked);
        }
        FloatVisibility::Hidden | FloatVisibility::Brief => hide(app),
    }
}

pub fn profile_ready(app: &AppHandle) {
    match visibility(app) {
        FloatVisibility::Hidden | FloatVisibility::Follow => {}
        FloatVisibility::Always => rest(app),
        FloatVisibility::Brief => {
            reshape(app, Layout::Compact);
            hide_after_insert(app);
        }
    }
}

pub fn hide_after_insert(app: &AppHandle) {
    if !automatic_voice(app) { return; }
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(RESULT_NOTICE);
        if ROUND.load(Ordering::SeqCst) != round || current(&app) != Layout::Compact {
            return;
        }
        // The window goes at once; nothing fades first.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if ROUND.load(Ordering::SeqCst) == round && current(&handle) == Layout::Compact {
                rest(&handle);
            }
        });
    });
}

/// How long a result that was dealt with stays in the slim pill before it goes.
const RESULT_NOTICE: Duration = Duration::from_millis(1500);

/// Every dictation starts in the slim pill; captions open it only once there are words to show.
fn work_layout(_captions: bool) -> Layout {
    Layout::Compact
}

pub fn open_for_work(app: &AppHandle) {
    ROUND.fetch_add(1, Ordering::SeqCst);
    reshape(app, work_layout(crate::Settings::load().float_captions));
}

fn place(app: &AppHandle, layout: Layout) {
    place_window(app, layout, true);
}

/// The window's size in logical pixels for a shape, with captions or a problem in the slim pill, and the slim
/// pill as wide as what it says.
fn frame(layout: Layout, streaming_preview: bool, alert: bool, slim: Slim) -> (f64, f64) {
    if matches!(layout, Layout::Bar | Layout::Compact) && streaming_preview {
        (BAR_WIDTH, STREAMING_HEIGHT)
    } else if layout == Layout::Compact && alert {
        ALERT
    } else if layout == Layout::Compact {
        slim.size()
    } else {
        layout.size()
    }
}

fn place_window(app: &AppHandle, layout: Layout, reveal: bool) {
    let Some(window) = app.get_webview_window("capsule") else { return };
    let monitor = window.current_monitor().ok().flatten().or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let scale = monitor.scale_factor();
    let (layout, logical, size, (x, y), above, left) = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let layout = layout.while_dictating(place.short);
        place.layout = layout;
        let logical = frame(layout, place.streaming_preview, place.alert, place.slim);
        let size = device_size(logical, scale);
        let (at, above) = corner(layout, size, Area::of(&monitor), scale, &place.saved);
        place.above = above;
        place.positioned = Some(at);
        (layout, logical, size, at, above, place.saved.dock_left)
    };
    // Restore via the passive system path before measuring. On Windows a generic
    // unminimize uses SW_RESTORE and can activate the capsule before reveal.
    let minimized = reveal && window.is_minimized().unwrap_or(false);
    if minimized { crate::sys::reveal(&window); }
    let now = window.outer_position().ok().zip(window.outer_size().ok()).map(|(at, size)| ((at.x, at.y), (size.width as i32, size.height as i32)));
    // Ready, progress, or a repeated shape must not move/resize an unchanged native window.
    let (move_window, resize_window) = frame_changes(now, (x, y), size);
    let first = move_first(now, (x, y), size);
    if move_window && first { let _ = window.set_position(PhysicalPosition::new(x, y)); }
    // The rounded-up device size, given back in logical pixels so it lands on the same whole pixels.
    if resize_window { let _ = window.set_size(LogicalSize::new(size.0 as f64 / scale, size.1 as f64 / scale)); }
    if move_window && !first { let _ = window.set_position(PhysicalPosition::new(x, y)); }
    if reveal {
        SHOWN.fetch_add(1, Ordering::SeqCst);
        if !minimized && !window.is_visible().unwrap_or(false) { crate::sys::reveal(&window); }
        crate::sys::keep_on_top(&window);
    }
    let _ = app.emit("side", Side { left, above });
    // The page keeps its outline to this size. At a scale such as 110% it lays out a page a part of a pixel
    // larger than the window, and an outline drawn to the whole page would lose its far edges.
    let _ = app.emit("frame", logical);
    let alert = app.state::<Mutex<Place>>().lock().map(|place| place.alert && layout == Layout::Compact).unwrap_or(false);
    let _ = app.emit("alert", alert);
    let _ = app.emit("layout", layout);
}

/// Brings the keycap back to its default place on the monitor the pointer is on, with the pill open.
pub fn recover(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("capsule") {
        let under_pointer = app.cursor_position().ok().and_then(|at| app.monitor_from_point(at.x, at.y).ok().flatten());
        if let Some(monitor) = under_pointer {
            let work = monitor.work_area();
            let _ = window.set_position(work.position);
        }
    }
    if let Ok(mut place) = app.state::<Mutex<Place>>().lock() {
        place.saved = Saved::default();
        place.unsaved = true;
    }
    arrange(app, Layout::Bar);
}

/// Remembers where the user dragged the keycap, and settles it against the nearer edge
/// once the mouse button is let go.
pub fn moved(app: &AppHandle, to: PhysicalPosition<i32>) {
    let state = app.state::<Mutex<Place>>();
    let Ok(place) = state.lock() else { return };
    if !place.may_snap((to.x, to.y)) { return; }
    drop(place);
    settle(app.clone());
}

impl Place {
    fn may_snap(&self, at: (i32, i32)) -> bool {
        self.positioned != Some(at)
            && self.layout != Layout::Editor
            && !(matches!(self.layout, Layout::Bar | Layout::Compact) && self.streaming_preview)
    }

    // Only commit a drag after release, against the live window position. A
    // queued Moved from an earlier shape may arrive after automatic placement.
    fn finish_drag(&mut self, at: (i32, i32), size: (i32, i32), area: Area, scale: f64) -> Option<((i32, i32), Option<bool>)> {
        if !self.may_snap(at) { return None; }
        let left = nearer_left(at.0 + size.0 / 2, area);
        let changed_side = self.saved.dock_left != left;
        self.saved.dock_left = left;
        self.saved.dock_y = Some(at.1);
        self.unsaved = true;
        let (target, _) = corner(self.layout, size, area, scale, &self.saved);
        self.positioned = Some(target);
        Some((target, changed_side.then_some(left)))
    }
}

/// Waits for the drag to end, then puts the window against the nearer side of its screen.
fn settle(app: AppHandle) {
    static SETTLING: AtomicBool = AtomicBool::new(false);
    if SETTLING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        while crate::sys::mouse_held() {
            std::thread::sleep(Duration::from_millis(30));
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            snap(&handle);
            SETTLING.store(false, Ordering::SeqCst);
        });
    });
}

fn snap(app: &AppHandle) {
    let Some(window) = app.get_webview_window("capsule") else { return };
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let (Ok(at), Ok(size), Ok(Some(monitor))) = (window.outer_position(), window.outer_size(), window.current_monitor()) else { return };
    let area = Area::of(&monitor);
    let end = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        place.finish_drag((at.x, at.y), (size.width as i32, size.height as i32), area, monitor.scale_factor())
    };
    let Some((target, changed_side)) = end else { return };
    // Moving to where it already is would only start another round.
    if (at.x, at.y) != target {
        let _ = window.set_position(PhysicalPosition::new(target.0, target.1));
    }
    if let Some(left) = changed_side {
        let _ = app.emit("side", Side { left, above: false });
    }
}

/// Compare in physical pixels so moving between displays still honors the new scale.
fn frame_changes(now: Option<((i32, i32), (i32, i32))>, to: (i32, i32), size: (i32, i32)) -> (bool, bool) {
    now.map_or((true, true), |(at, was)| (at != to, was != size))
}

/// Whether to move the window before resizing it. Resizing keeps the top-left corner, so a window
/// against the right edge that shrinks would first show its far end, where the keycap is not.
/// Moving it first slides that end off screen for the moment instead. Only the width decides: the docked
/// circle (56 high) opening into the pill (48 high) grows sideways and must not jump to the pill's corner first.
fn move_first(now: Option<((i32, i32), (i32, i32))>, to: (i32, i32), size: (i32, i32)) -> bool {
    now.is_some_and(|(at, was)| at.0 != to.0 && size.0 < was.0)
}

/// Whether a window centred at `x` is closer to the left edge of `area` than the right.
fn nearer_left(x: i32, area: Area) -> bool {
    x - area.left < area.right - x
}

/// Where Windows parks a minimised window, at -32000 on both axes.
pub fn parked(to: PhysicalPosition<i32>) -> bool {
    to.x <= -30000 || to.y <= -30000
}

/// Writes the position to disk a little after the window stops moving,
/// and keeps the window above other windows if another program has pushed it down.
pub fn keep(app: AppHandle) {
    std::thread::spawn(move || {
        let mut maintenance = Instant::now();
        loop {
            let following = visibility(&app) == FloatVisibility::Follow;
            std::thread::sleep(if following { Duration::from_millis(125) } else { Duration::from_secs(2) });
            let here = visibility(&app) == FloatVisibility::Follow && crate::sys::tingzi_profile_at_focus();
            let displayed = app.state::<Mutex<Place>>().lock().map(|place| place.profile_here).unwrap_or(false);
            if here != displayed {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || refresh_profile_presence(&handle));
            }
            if maintenance.elapsed() < Duration::from_secs(2) { continue; }
            maintenance = Instant::now();
            if let Some(window) = app.get_webview_window("capsule").filter(|w| w.is_visible().unwrap_or(false)) {
                crate::sys::keep_on_top(&window);
            }
            let pending = app.state::<Mutex<Place>>().lock().ok().and_then(|mut place| std::mem::take(&mut place.unsaved).then_some(place.saved));
            if let Some(saved) = pending {
                let _ = std::fs::create_dir_all(crate::paths::data());
                let _ = serde_json::to_string(&saved).map(|text| std::fs::write(file(), text));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn a_queued_hide_cannot_consume_the_next_notices_timer() {
        let timer = AtomicU64::new(4);
        assert!(!claim_hide(&timer, 4, 2, 3)); // Shown again without changing the timer.
        assert_eq!(timer.load(Ordering::SeqCst), 4);
        timer.store(5, Ordering::SeqCst); // A newer notice scheduled its own put-away.
        assert!(!claim_hide(&timer, 4, 3, 3));
        assert!(claim_hide(&timer, 5, 3, 3));
        assert!(!claim_hide(&timer, 5, 3, 3));
        assert_eq!(timer.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn distinguish_legacy_brief_quiet_global_and_verified_ime() {
        for here in [false, true] {
            assert!(permits_automatic(FloatVisibility::Brief, here));
            assert!(permits_automatic(FloatVisibility::Always, here));
            assert!(!permits_automatic(FloatVisibility::Hidden, here));
            assert_eq!(permits_automatic(FloatVisibility::Follow, here), here);
        }
        assert_eq!(effective_visibility(FloatVisibility::Follow, "macos"), FloatVisibility::Brief);
        assert_eq!(effective_visibility(FloatVisibility::Follow, "windows"), FloatVisibility::Follow);
    }

    /// Every window the voice window can take apart from the slim pill's widths: each shape, the slim pill with a
    /// problem, and with captions.
    const EVERY_FRAME: [(f64, f64); 5] = [(ROW, ROW), ALERT, (BAR_WIDTH, STREAMING_HEIGHT), (BAR_WIDTH, BAR_HEIGHT), (BAR_WIDTH, EDITOR_HEIGHT)];
    const COMMON_SCALES: [f64; 4] = [1.0, 1.25, 1.5, 1.75];

    /// WebView2 lays the page out in whole CSS pixels, rounded up from the window's device pixels.
    fn page(window: i32, scale: f64) -> f64 {
        (window as f64 / scale).ceil()
    }

    #[test]
    fn every_frame_is_whole_device_pixels_and_holds_its_page_at_common_display_scales() {
        assert_eq!(EVERY_FRAME.to_vec(), [Layout::Docked.size()].into_iter()
            .chain([frame(Layout::Compact, false, true, Slim::Clock), frame(Layout::Compact, true, false, Slim::Clock)])
            .chain([Layout::Bar, Layout::Editor].map(Layout::size)).collect::<Vec<_>>());
        for logical in EVERY_FRAME.into_iter().chain(SLIM_WIDTHS.map(|width| (width, SLIM_HEIGHT))) {
            assert!(logical.0 % 4.0 == 0.0 && logical.1 % 4.0 == 0.0, "{logical:?} is not a multiple of 4");
            for scale in COMMON_SCALES {
                let window = device_size(logical, scale);
                assert_eq!((window.0 as f64, window.1 as f64), (logical.0 * scale, logical.1 * scale), "{logical:?} at {scale}");
                // The page is exactly the logical size, so nothing drawn to its edge falls outside the window.
                for (window, logical) in [(window.0, logical.0), (window.1, logical.1)] {
                    assert_eq!(page(window, scale), logical, "at {scale}");
                    assert!(page(window, scale) * scale <= window as f64);
                }
            }
        }
    }

    #[test]
    fn the_window_starts_at_the_docked_size() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let capsule = &conf["app"]["windows"][0];
        assert_eq!(capsule["label"], "capsule");
        assert_eq!((capsule["width"].as_f64(), capsule["height"].as_f64()), (Some(ROW), Some(ROW)));
    }

    #[test]
    fn docked_keycap_hugs_the_right_edge() {
        assert_eq!(Layout::Docked.size(), (56.0, 56.0));
        assert_eq!(corner(Layout::Docked, (56, 56), SCREEN, 1.0, &Saved::default()), ((1864, 864), false));
        let dragged = Saved { dock_y: Some(5000), ..Saved::default() };
        assert_eq!(corner(Layout::Docked, (56, 56), SCREEN, 1.0, &dragged), ((1864, 984), false));
    }

    #[test]
    fn the_slim_pills_outline_stays_inside_its_window_at_common_display_scales() {
        // The page keeps its outline to the frame layout.rs sends, which covers odd scales such as 110%.
        assert!(include_str!("../../ui/app.js").contains("listen('frame',"), "app.js no longer keeps the outline to the window's frame");
        let clock = Slim::Clock.size();
        for (scale, expected) in [(1.0, (64, 24)), (1.25, (80, 30)), (1.5, (96, 36)), (1.75, (112, 42)), (106.0 / 96.0, (71, 27))] {
            let window = device_size(clock, scale);
            assert_eq!(window, expected, "at {scale}");
            for (window, logical) in [(window.0, clock.0), (window.1, clock.1)] {
                let outline = page(window, scale).min(logical) * scale;
                assert!(outline <= window as f64, "at {scale} the outline needs {outline} of {window} device pixels");
            }
        }
        // At 110% the page is a little taller than the window; only the frame keeps the lower edge.
        assert!(page(27, 106.0 / 96.0) * (106.0 / 96.0) > 27.0);
        // The pill's own row moves with the same rounding, so it never opens above itself.
        for scale in [1.0, 1.25, 1.5, 1.75, 106.0 / 96.0] {
            let size = device_size(clock, scale);
            assert_eq!(corner(Layout::Compact, size, SCREEN, scale, &Saved { dock_y: Some(400), dock_left: true }), ((0, 400), false));
        }
    }

    #[test]
    fn compact_centers_on_first_use_then_keeps_the_dragged_edge() {
        let size = (64, 24);
        assert_eq!(Layout::Compact.size(), (64.0, 24.0));
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default()), ((928, 896), false));
        let saved = Saved { dock_y: Some(400), dock_left: true };
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &saved), ((0, 400), false));
    }

    #[test]
    fn quick_restart_and_editor_fold_use_the_same_caption_preference() {
        assert_eq!(work_layout(false), Layout::Compact);
        assert_eq!(work_layout(true), Layout::Compact);
    }

    #[test]
    fn repeating_a_frame_never_moves_or_resizes_the_capsule() {
        let at = (100, 200);
        let size = (64, 24);
        let now = Some((at, size));
        assert_eq!(frame_changes(None, at, size), (true, true));
        assert_eq!(frame_changes(now, at, size), (false, false));
        assert_eq!(frame_changes(now, (0, 200), size), (true, false));
        assert_eq!(frame_changes(now, at, (144, 36)), (false, true));
    }

    #[test]
    fn programmatic_position_does_not_become_a_drag_even_after_a_stale_move() {
        for (scale, size) in [(1.0, (64, 24)), (1.5, (96, 36))] {
            let mut place = Place { visibility: FloatVisibility::Brief, profile_here: false, passive: false, layout: Layout::Compact, saved: Saved::default(), positioned: None, unsaved: false, short: true, streaming_preview: false, alert: false, above: false, slim: Slim::Clock };
            let (center, _) = corner(place.layout, size, SCREEN, scale, &place.saved);
            place.positioned = Some(center);
            assert!(!place.may_snap(center)); // native echo of set_position
            assert!(place.may_snap((100, 200))); // queued old event: recheck live position
            assert_eq!(place.finish_drag(center, size, SCREEN, scale), None);
            assert_eq!(place.saved, Saved::default());
            assert!(!place.unsaved);
            assert_eq!(place.finish_drag((100, 200), size, SCREEN, scale), Some(((0, 200), Some(true))));
            assert_eq!(place.saved, Saved { dock_y: Some(200), dock_left: true });
            assert!(place.unsaved);
            assert_eq!(place.finish_drag((0, 200), size, SCREEN, scale), None); // snap echo
            assert_eq!(place.finish_drag((1700, 400), size, SCREEN, scale), Some(((SCREEN.right - size.0, 400), Some(false))));
        }
    }

    #[test]
    fn a_minimised_window_is_not_a_place() {
        assert!(parked(PhysicalPosition::new(-32000, -32000)));
        assert!(!parked(PhysicalPosition::new(-1920, 200)));
    }

    #[test]
    fn docked_keycap_can_live_on_the_left() {
        let left = Saved { dock_y: Some(300), dock_left: true };
        assert_eq!(corner(Layout::Docked, (56, 56), SCREEN, 1.0, &left), ((0, 300), false));
        assert!(nearer_left(900, SCREEN));
        assert!(!nearer_left(1000, SCREEN));
        // Files from before the choice keep the keycap on the right, and an old bar position is ignored.
        let old: Saved = serde_json::from_str(r#"{"bar":[10,10],"dock_y":40}"#).unwrap();
        assert_eq!(old, Saved { dock_y: Some(40), dock_left: false });
    }

    #[test]
    fn docked_keycap_is_a_whole_circle_at_common_display_scales() {
        // The circle style.css draws fills the window, so no transparent ring around it takes clicks.
        for scale in COMMON_SCALES {
            let window = device_size(Layout::Docked.size(), scale);
            assert_eq!(window.0, window.1);
            assert_eq!(page(window.0, scale), ROW);
        }
    }

    #[test]
    fn the_pill_grows_from_the_keycap_towards_the_middle() {
        assert_eq!(Layout::Bar.size(), (360.0, 48.0));
        let right = Saved { dock_y: Some(300), dock_left: false };
        assert_eq!(corner(Layout::Bar, (360, 48), SCREEN, 1.0, &right), ((1560, 300), false));
        let left = Saved { dock_y: Some(300), dock_left: true };
        assert_eq!(corner(Layout::Bar, (360, 48), SCREEN, 1.0, &left), ((0, 300), false));
        // Scaled, the keycap's row keeps its place.
        assert_eq!(corner(Layout::Bar, (540, 72), SCREEN, 1.5, &right), ((1380, 300), false));
    }

    #[test]
    fn the_pill_is_short_while_dictating() {
        // A dictation never shows the full pill: asked for it, the window takes the slim pill instead.
        assert_eq!(Layout::Bar.while_dictating(true), Layout::Compact);
        assert_eq!(Layout::Bar.while_dictating(false), Layout::Bar);
        // The other shapes are what they are, dictating or not.
        for layout in [Layout::Docked, Layout::Compact, Layout::Editor] {
            assert_eq!(layout.while_dictating(true), layout);
            assert_eq!(layout.while_dictating(false), layout);
        }
        assert_eq!(frame(Layout::Bar.while_dictating(true), false, false, Slim::Clock), Slim::Clock.size());
    }

    #[test]
    fn the_slim_pill_frame_follows_captions_and_problems() {
        assert_eq!(frame(Layout::Compact, false, false, Slim::Clock), (64.0, 24.0));
        assert_eq!(frame(Layout::Compact, false, false, Slim::Unconfirmed), (92.0, 24.0));
        assert_eq!(frame(Layout::Compact, false, true, Slim::Clock), (320.0, 48.0));
        // Captions take the open pill's width, even when a problem was there before.
        assert_eq!(frame(Layout::Compact, true, true, Slim::Clock), (360.0, 152.0));
        assert_eq!(frame(Layout::Bar, true, false, Slim::Clock), (360.0, 152.0));
        // The editor, the pill and the docked button keep their own size whatever the slim pill would say.
        for slim in Slim::ALL {
            assert_eq!(frame(Layout::Editor, true, true, slim), (360.0, 240.0));
            assert_eq!(frame(Layout::Bar, false, false, slim), (360.0, 48.0));
            assert_eq!(frame(Layout::Docked, true, true, slim), (56.0, 56.0));
        }
    }

    #[test]
    fn a_shrinking_window_on_the_right_moves_before_it_resizes() {
        // Folding into the keycap on the right: the window moves to the edge first.
        assert!(move_first(Some(((1560, 300), (360, 48))), (1864, 300), (56, 56)));
        // On the left the corner stays put, and growing always resizes first.
        assert!(!move_first(Some(((0, 300), (360, 48))), (0, 300), (56, 56)));
        assert!(!move_first(Some(((1864, 300), (56, 56))), (1560, 300), (360, 48)));
        // The editor above the row shrinking back to the pill keeps its left edge, so it resizes first.
        assert!(!move_first(Some(((1560, 116), (360, 240))), (1560, 300), (360, 48)));
        assert!(!move_first(None, (0, 0), (56, 56)));
    }

    #[test]
    fn the_editor_opens_above_when_there_is_no_room_below() {
        assert_eq!(Layout::Editor.size(), (360.0, 240.0));
        let high = Saved { dock_y: Some(100), dock_left: false };
        assert_eq!(corner(Layout::Editor, (360, 240), SCREEN, 1.0, &high), ((1560, 100), false));
        // Near the bottom the card goes above, and the keycap's row stays at 900.
        let low = Saved { dock_y: Some(900), dock_left: false };
        assert_eq!(corner(Layout::Editor, (360, 240), SCREEN, 1.0, &low), ((1560, 716), true));
    }

    #[test]
    fn streaming_preview_keeps_the_recording_bar_at_its_anchor() {
        let size = (BAR_WIDTH as i32, STREAMING_HEIGHT as i32);
        assert_eq!(size, (360, 152));
        let high = Saved { dock_y: Some(100), dock_left: false };
        let low = Saved { dock_y: Some(900), dock_left: false };
        assert_eq!(corner(Layout::Bar, size, SCREEN, 1.0, &high), ((1560, 100), false));
        assert_eq!(corner(Layout::Bar, size, SCREEN, 1.0, &low), ((1560, 804), true));
    }

    #[test]
    fn a_problem_grows_the_slim_pill_from_its_own_row() {
        let size = (ALERT.0 as i32, ALERT.1 as i32);
        let (at, above) = corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default());
        // Centred like the slim pill, keeping the slim row's top (896) when there is room below it.
        assert_eq!(at, ((1920 - size.0) / 2, 896));
        assert!(!above);
        // At the bottom edge it grows upwards instead, so its lower edge stays on the slim row's (1040).
        let low = Saved { dock_y: Some(1016), dock_left: false };
        let (at, above) = corner(Layout::Compact, size, SCREEN, 1.0, &low);
        assert!(above);
        assert_eq!(at.1 + size.1, 1040);
    }

    #[test]
    fn captions_open_the_slim_pill_from_its_own_row() {
        let size = (BAR_WIDTH as i32, STREAMING_HEIGHT as i32);
        // Near the bottom the words open above, and the slim row stays where it was (896..920).
        let (at, above) = corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default());
        assert!(above);
        assert_eq!(at.1 + size.1, 920);
        let high = Saved { dock_y: Some(100), dock_left: false };
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &high), ((1560, 100), false));
    }

    #[test]
    fn a_position_from_a_missing_monitor_is_pulled_back_on_screen() {
        let second = Area { left: 1920, top: 0, right: 3840, bottom: 1040 };
        let lost = Saved { dock_y: Some(2000), dock_left: true };
        assert_eq!(corner(Layout::Docked, (56, 56), second, 1.0, &lost), ((1920, 984), false));
    }

    #[test]
    fn the_slim_pill_says_short_words_for_each_state() {
        use crate::Phase;
        let says = |state, capturing, message| Slim::of(state, capturing, message).words();
        assert_eq!(Slim::of(Phase::Recording, true, "錄音中，再按一次停止"), Slim::Clock);
        assert_eq!(says(Phase::Recording, false, "準備中…"), "準備中");
        assert_eq!(says(Phase::Working, false, "辨識中・再點一下取消"), "辨識中");
        assert_eq!(says(Phase::Idle, false, ""), "可以錄音");
        assert_eq!(says(Phase::Done, false, ""), "辨識完成");
        assert_eq!(says(Phase::Sent, false, ""), "辨識完成");
        // What a delivery says when it ends, with the suffixes main.rs adds.
        for message in ["已輸入", "已輸入文字", "已逐句插入文字", "已即時輸入文字", "已插入並複製文字", "已插入・剪貼簿忙碌，結果可取回",
            "已插入・剪貼簿已變更，結果保留預覽", "已輸入文字・已潤稿 1.2 秒", "已輸入文字・已學會「聽字」"] {
            assert_eq!(says(Phase::Sent, false, message), "✓ 已輸入", "{message}");
        }
        assert_eq!(says(Phase::Done, false, "無法確認已完整輸入，請先檢查欄位；不會自動重送"), "未確認輸入");
        assert_eq!(says(Phase::Done, false, "無法確認欄位是否已輸入，完整結果保留預覽；不會自動重送"), "未確認輸入");
        assert_eq!(says(Phase::Done, false, "請點複製，再到草稿貼上"), "請手動複製");
        assert_eq!(says(Phase::Done, false, "輸入位置已變更，結果保留在預覽"), "保留預覽");
        assert_eq!(says(Phase::Done, false, "從紀錄取回・可編輯後複製"), "保留預覽");
        assert_eq!(says(Phase::Sent, false, "已複製文字・可手動貼上"), "已複製");
        assert_eq!(says(Phase::Sent, false, "已送出貼上鍵"), "已送出");
        // Anything else still fits: it names the round's end, and the sentence is in the tooltip.
        assert_eq!(says(Phase::Sent, false, "一段沒有想到的說明"), "辨識完成");
        // A problem is written whole by the page in its own outline.
        assert_eq!(Slim::of(Phase::Error, false, "找不到麥克風"), Slim::Problem);
        assert_eq!(Slim::of(Phase::Retry, false, "線上辨識失敗・點圖示改用本機辨識"), Slim::Problem);
        for slim in Slim::ALL {
            assert!(slim.words().chars().count() <= 5, "{slim:?}");
        }
    }

    #[test]
    fn the_slim_pill_takes_the_narrowest_width_that_holds_its_words() {
        assert_eq!(SLIM_WIDTHS, [64.0, 68.0, 80.0, 92.0]);
        let widths: Vec<_> = Slim::ALL.iter().map(|slim| (*slim, slim.width())).collect();
        assert_eq!(widths, [
            (Slim::Clock, 64.0), (Slim::Preparing, 68.0), (Slim::Recognising, 68.0), (Slim::Ready, 80.0),
            (Slim::Recognised, 80.0), (Slim::Inserted, 80.0), (Slim::Unconfirmed, 92.0), (Slim::CopyByHand, 92.0),
            (Slim::KeptPreview, 80.0), (Slim::Copied, 68.0), (Slim::Pasted, 68.0), (Slim::Problem, 92.0),
        ]);
        // The page draws each width's outline in whole device pixels, with room for what it measured.
        for slim in Slim::ALL {
            let (width, height) = slim.size();
            assert_eq!((width % 4.0, height), (0.0, 24.0));
            assert!(width >= slim.needs(), "{slim:?}");
            // Narrower widths in the list would not hold it.
            assert!(SLIM_WIDTHS.iter().filter(|w| **w < width).all(|w| *w < slim.needs()), "{slim:?}");
            for scale in COMMON_SCALES {
                let window = device_size((width, height), scale);
                assert_eq!(window.0 as f64, width * scale, "{slim:?} at {scale}");
                assert!(page(window.0, scale) >= slim.needs(), "{slim:?} at {scale}");
                assert!(window.0 as f64 >= slim.needs() * scale, "{slim:?} at {scale}");
            }
        }
        // Each width the list holds is used by something the pill says.
        for width in SLIM_WIDTHS {
            assert!(Slim::ALL.iter().any(|slim| slim.width() == width), "{width} is never used");
        }
    }

    #[test]
    fn a_change_of_width_keeps_the_slim_pills_mark_edge() {
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let at = |slim: Slim, saved: &Saved| {
                let size = device_size(slim.size(), scale);
                let (at, above) = corner(Layout::Compact, size, SCREEN, scale, saved);
                assert!(!above);
                (at.0, at.0 + size.0, at.1)
            };
            for dock_y in [None, Some(400)] {
                let left = Saved { dock_y, dock_left: true };
                let right = Saved { dock_y, dock_left: false };
                let (left_edge, _, left_top) = at(Slim::Clock, &left);
                let (_, right_edge, right_top) = at(Slim::Clock, &right);
                for slim in Slim::ALL {
                    // Against the left, the left edge (and the mark beside it) stays; against the right, the right one.
                    let (l, _, top) = at(slim, &left);
                    assert_eq!((l, top), (left_edge, left_top), "{slim:?} at {scale}");
                    let (_, r, top) = at(slim, &right);
                    assert_eq!((r, top), (right_edge, right_top), "{slim:?} at {scale}");
                }
            }
            // Dragged to an edge, the pill hugs it.
            assert_eq!(at(Slim::Unconfirmed, &Saved { dock_y: Some(400), dock_left: true }).0, 0);
            assert_eq!(at(Slim::Unconfirmed, &Saved { dock_y: Some(400), dock_left: false }).1, SCREEN.right);
        }
        // Before any drag the clock's pill is in the middle of the screen.
        let (at, _) = corner(Layout::Compact, (64, 24), SCREEN, 1.0, &Saved::default());
        assert_eq!(at.0 + 32, 960);
        // A right-anchored pill that narrows moves before it resizes, one that widens resizes first;
        // a left-anchored one only resizes.
        assert!(move_first(Some(((1828, 400), (92, 24))), (1856, 400), (64, 24)));
        assert!(!move_first(Some(((1856, 400), (64, 24))), (1828, 400), (92, 24)));
        assert_eq!(frame_changes(Some(((0, 400), (64, 24))), (0, 400), (92, 24)), (false, true));
    }
}
