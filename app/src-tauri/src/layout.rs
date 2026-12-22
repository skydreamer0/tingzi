//! The voice window's shapes and where each one sits on screen.
//!
//! The small product mark is the anchor and the button. Docked, the window is only that mark, against the
//! left or right edge. A dictation changes its colour and strokes but not its size or place, so clicking the
//! same spot twice starts and stops. A small panel (cancel, or a problem) opens below the mark, or above it
//! when there is no room below. The bar and the editor keep their middle on the mark's.

use crate::settings::FloatVisibility;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// The small mark alone, at the left or right edge of the screen.
    Docked,
    /// The mark during a dictation, with a panel under it when there is something to say.
    Compact,
    /// The mark in a bar holding the status and the recognised text.
    Bar,
    /// The pill with the recognised text open for editing on a card beside it.
    Editor,
}

/// The height of the row `Saved::dock_y` is the top of. Every shape keeps its middle on this row's, so the
/// place saved by versions whose button was this tall still puts the mark where that button's middle was.
const ROW: f64 = 72.0;
/// The bar: one outlined row as tall as its contents (style.css draws it 46 pixels high inside a 1-pixel edge).
const BAR_HEIGHT: f64 = 48.0;
/// The mark's row: 14 pixels of mark in a window tall enough to click, since the window is what takes the click.
const MARK_HEIGHT: f64 = 24.0;
/// The bare mark, 16 pixels wide and 6 from the screen edge (style.css). Resting and dictating share it, so
/// starting a dictation neither moves nor resizes the window.
const MARK: (f64, f64) = (48.0, MARK_HEIGHT);
/// The mark with a small panel: the time and the cancel button, or a short word about the result.
const PEEK: (f64, f64) = (104.0, MARK_HEIGHT + 28.0);
/// The mark with a problem named in a few words under it, beside a retry button.
const ALERT: (f64, f64) = (140.0, MARK_HEIGHT + 28.0);
const STREAMING_HEIGHT: f64 = 192.0;

impl Layout {
    /// Width and height in logical pixels; `short` is the bar during a dictation.
    fn size(self, short: bool) -> (f64, f64) {
        match self {
            Layout::Docked | Layout::Compact => MARK,
            Layout::Bar if short => (240.0, BAR_HEIGHT),
            Layout::Bar => (460.0, BAR_HEIGHT),
            Layout::Editor => (460.0, 280.0),
        }
    }

    /// The height of the part that stays put while the rest opens below or above it.
    fn row(self) -> f64 {
        match self {
            Layout::Docked | Layout::Compact => MARK_HEIGHT,
            Layout::Bar | Layout::Editor => BAR_HEIGHT,
        }
    }

    /// How far below `Saved::dock_y` this shape's row starts, in physical pixels.
    fn inset(self, scale: f64) -> i32 {
        ((ROW - self.row()) / 2.0 * scale).round() as i32
    }
}

/// Where the user last left the window, in physical pixels.
#[derive(Default, Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
struct Saved {
    /// The top of a row `ROW` high whose middle is the mark's.
    dock_y: Option<i32>,
    /// Whether the mark sits at the left edge; files from before keep it on the right.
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
    /// Whether a dictation is being recorded or recognised, which shortens the bar.
    short: bool,
    streaming_preview: bool,
    /// Whether the mark has a problem under it, which needs a wider panel for its retry button.
    alert: bool,
    /// Whether the small panel is open under the mark.
    peek: bool,
    /// Whether the rest of the window last opened above the row rather than below it.
    above: bool,
    /// Whether the mark is in the middle of the screen, which it is until the user drags it somewhere.
    centred: bool,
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

/// Where a window of `size` goes, and whether it opens above its row.
/// The row stays where the user left it; the window is kept fully inside `area`.
fn corner(layout: Layout, size: (i32, i32), area: Area, scale: f64, saved: &Saved, centred: bool) -> ((i32, i32), bool) {
    let row = (layout.row() * scale).round() as i32;
    let x = if centred { area.left + (area.right - area.left - size.0) / 2 } else if saved.dock_left { area.left } else { area.right - size.0 };
    let dock = saved.dock_y.unwrap_or(area.bottom - ((ROW + 120.0) * scale).round() as i32);
    let top = (dock + layout.inset(scale)).min(area.bottom - row).max(area.top);
    let above = size.1 > row && top + size.1 > area.bottom;
    let y = if above { top + row - size.1 } else { top };
    ((x.min(area.right - size.0).max(area.left), y.min(area.bottom - size.1).max(area.top)), above)
}

/// The mark appears in the middle only while it comes and goes with each dictation and has never been dragged.
/// Where it rests on screen, a dictation must start at the very spot that was clicked.
fn starts_centred(layout: Layout, mode: FloatVisibility, saved: &Saved) -> bool {
    layout == Layout::Compact && saved.dock_y.is_none() && !matches!(mode, FloatVisibility::Always | FloatVisibility::Follow)
}

/// Which way the window grows, for the page to lay out the mark, its panel, the bar and the card.
#[derive(Clone, Copy, Default, Serialize)]
pub struct Side {
    pub left: bool,
    pub above: bool,
    pub centre: bool,
}

fn file() -> std::path::PathBuf {
    crate::paths::data().join("voice-window.json")
}

pub fn start() -> Mutex<Place> {
    let mut saved: Saved = std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    // Earlier versions could save the parked position of a minimised window.
    saved.dock_y = saved.dock_y.filter(|y| *y > -30000);
    Mutex::new(Place { visibility: crate::Settings::load().float_visibility, profile_here: false, passive: false, layout: Layout::Docked, saved, positioned: None, unsaved: false, short: false, streaming_preview: false, alert: false, peek: false, above: false, centred: false })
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

/// The side the mark is on, as the page last heard it.
pub fn side(app: &AppHandle) -> Side {
    app.state::<Mutex<Place>>().lock().map(|place| Side { left: place.saved.dock_left, above: place.above, centre: place.centred }).unwrap_or_default()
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
        // The resting mark fades away before the window goes.
        let fade = !show && place.layout == Layout::Docked && layout == Layout::Docked;
        if !show { place.layout = layout; }
        (show, fade)
    };
    let (show, fade) = show;
    if show { place(app, layout); } else if fade { fade_away(app); } else { hide(app); }
}

/// Shows a problem in the panel under the mark until the next dictation or result.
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

/// Shortens the bar while a dictation is recorded or recognised, and lengthens it again for the result.
/// A dictation that starts while the bar or the editor is open shrinks them first; see `shrink_for_work`.
pub fn shorten(app: &AppHandle, short: bool) {
    let mut closed_captions = false;
    let changed = app.state::<Mutex<Place>>().lock().ok().and_then(|mut place| {
        let changed = std::mem::replace(&mut place.short, short) != short;
        // Captions and the small panel are open for one dictation only; the next one starts as the bare mark.
        if changed {
            closed_captions = std::mem::replace(&mut place.streaming_preview, false);
            place.peek = false;
        }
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

/// Opens or closes the small panel under the mark of a dictation, as the pointer comes and goes. The window
/// is only as large as what it shows, because its clear parts would still take clicks meant for what is behind.
/// Returns false while the window is being dragged: placing it then would pull it back to where it was saved.
pub fn peek(app: &AppHandle, on: bool) -> bool {
    if crate::sys::mouse_held() || SETTLING.load(Ordering::SeqCst) { return false; }
    {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|e| e.into_inner());
        if !place.may_peek(on) { return true; }
        place.peek = on;
    }
    place_window(app, Layout::Compact, false);
    true
}

/// Shows a finished round's few words, such as "copied", under the mark, then folds it away.
pub fn notice(app: &AppHandle) {
    app.state::<Mutex<Place>>().lock().unwrap_or_else(|e| e.into_inner()).peek = true;
    reshape(app, Layout::Compact);
    hide_after_insert(app);
}

/// With captions on, the mark's window opens only once the first words can be read, and stays open for the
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
    // An editor still fading before it shrinks takes the open size when it lands; see shrink_for_work.
    if layout == Layout::Compact {
        place_window(app, Layout::Compact, false);
    }
}

/// How long the page takes to roll the editor card back into the bar: `motion.fast` in
/// assets/design/tokens.json, which app.js and style.css read too.
const CARD_MS: u64 = 140;

/// Counts the shrinks for a dictation; a newer one, or the dictation ending, makes an older one stand down.
static SHRINK: AtomicU64 = AtomicU64::new(0);
/// The shrink still waiting for the page's fade, or 0.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Whether the window is waiting for the page to fade before it shrinks for a dictation.
pub fn shrinking() -> bool {
    let pending = PENDING.load(Ordering::SeqCst);
    pending != 0 && pending == SHRINK.load(Ordering::SeqCst)
}

/// Shrinks the open bar, or the editor, to the mark of a dictation. The page fades the editor's card
/// out first, then the window shrinks behind it.
fn shrink_for_work(app: &AppHandle, from: Layout) {
    let round = SHRINK.fetch_add(1, Ordering::SeqCst) + 1;
    PENDING.store(round, Ordering::SeqCst);
    // Only the editor's card has something to fade before the window shrinks.
    let wait = if from == Layout::Editor { CARD_MS } else { 0 };
    let wanted = work_layout(crate::Settings::load().float_captions);
    let _ = app.emit("shorten", ());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(wait));
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _ = PENDING.compare_exchange(round, 0, Ordering::SeqCst, Ordering::SeqCst);
            let still = handle.state::<Mutex<Place>>().lock().map(|place| place.short && place.layout == from).unwrap_or(false);
            if still && SHRINK.load(Ordering::SeqCst) == round {
                reshape(&handle, wanted);
            }
        });
    });
}

/// Counts the put-aways asked for; a newer dictation or put-away makes an older one stand down.
static ROUND: AtomicU64 = AtomicU64::new(0);

/// Counts the times the window was put in sight; a fade that sees a newer one leaves the window up.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Lets the page shrink the mark away, then hides the window, unless it was shown again meanwhile.
fn fade_away(app: &AppHandle) {
    let shown = SHOWN.load(Ordering::SeqCst);
    let _ = app.emit("compact-out", ());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(COMPACT_OUT_MS));
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if SHOWN.load(Ordering::SeqCst) == shown { hide(&handle); }
        });
    });
}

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
            crate::deliver::hand_back(&window);
            crate::sys::conceal(&window);
        }
        // Clear the last page frame so the next small pill can fade in afresh.
        let _ = handle.emit("hidden", ());
    });
}

/// Gives the keyboard back to where the user was, if clicking this window took it away.
pub fn hand_back(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("capsule") { crate::deliver::hand_back(&window); }
}

/// Settle after cancellation, explicit dismissal or successful insertion.
pub fn rest(app: &AppHandle) {
    // The mark that stays on screen must not keep the keyboard either.
    hand_back(app);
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
            // The words of an earlier result went with the window; they are not shown again.
            if !in_sight(app) { app.state::<Mutex<Place>>().lock().unwrap_or_else(|e| e.into_inner()).peek = false; }
            reshape(app, Layout::Compact);
            hide_after_insert(app);
        }
    }
}

pub fn hide_after_insert(app: &AppHandle) {
    fold_after(app, RESULT_NOTICE);
}

/// Settles a round that has nothing to say: the mark goes back to grey where it is, then rests or goes.
pub fn fold(app: &AppHandle) {
    if automatic_voice(app) && current(app) == Layout::Compact && in_sight(app) { fold_after(app, Duration::ZERO); } else { rest(app); }
}

fn fold_after(app: &AppHandle, stay: Duration) {
    if !automatic_voice(app) { return; }
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(stay);
        if ROUND.load(Ordering::SeqCst) != round || current(&app) != Layout::Compact {
            return;
        }
        // The page closes the panel and quietens the mark, then the window follows.
        let _ = app.emit("compact-out", ());
        std::thread::sleep(Duration::from_millis(COMPACT_OUT_MS));
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if ROUND.load(Ordering::SeqCst) == round && current(&handle) == Layout::Compact {
                rest(&handle);
            }
        });
    });
}

/// How long the words about a result that was dealt with stay under the mark.
const RESULT_NOTICE: Duration = Duration::from_millis(1500);

/// How long the page gets to quieten the mark: `motion.fast`, as app.js waits before it asks for the same.
const COMPACT_OUT_MS: u64 = CARD_MS;

/// Every dictation starts as the bare mark; captions open it only once there are words to show.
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

fn place_window(app: &AppHandle, layout: Layout, reveal: bool) {
    let Some(window) = app.get_webview_window("capsule") else { return };
    let monitor = window.current_monitor().ok().flatten().or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let scale = monitor.scale_factor();
    let ((width, height), (x, y), side) = {
        let state = app.state::<Mutex<Place>>();
        let mut place = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        place.layout = layout;
        let (width, height) = if matches!(layout, Layout::Bar | Layout::Compact) && place.streaming_preview {
            (Layout::Bar.size(false).0, STREAMING_HEIGHT)
        } else if layout == Layout::Compact && place.alert {
            ALERT
        } else if layout == Layout::Compact && place.peek {
            PEEK
        } else {
            layout.size(place.short)
        };
        let size = ((width * scale).round() as i32, (height * scale).round() as i32);
        let centred = starts_centred(layout, effective_visibility(place.visibility, crate::sys::PLATFORM), &place.saved);
        let (at, above) = corner(layout, size, Area::of(&monitor), scale, &place.saved, centred);
        place.above = above;
        place.centred = centred;
        place.positioned = Some(at);
        ((width, height), at, Side { left: place.saved.dock_left, above, centre: centred })
    };
    let size = ((width * scale).round() as i32, (height * scale).round() as i32);
    // Restore via the passive system path before measuring. On Windows a generic
    // unminimize uses SW_RESTORE and can activate the capsule before reveal.
    let minimized = reveal && window.is_minimized().unwrap_or(false);
    if minimized { crate::sys::reveal(&window); }
    let now = window.outer_position().ok().zip(window.outer_size().ok()).map(|(at, size)| ((at.x, at.y), (size.width as i32, size.height as i32)));
    // Ready, progress, or a repeated shape must not move/resize an unchanged native window.
    let (move_window, resize_window) = frame_changes(now, (x, y), size);
    // In one step where the system can, so the mark at the screen edge does not jump out and back.
    if !(move_window && resize_window && crate::sys::set_frame(&window, (x, y), size)) {
        let first = move_first(now, (x, y), size);
        if move_window && first { let _ = window.set_position(PhysicalPosition::new(x, y)); }
        if resize_window { let _ = window.set_size(LogicalSize::new(width, height)); }
        if move_window && !first { let _ = window.set_position(PhysicalPosition::new(x, y)); }
    }
    if reveal {
        SHOWN.fetch_add(1, Ordering::SeqCst);
        if !minimized && !window.is_visible().unwrap_or(false) { crate::sys::reveal(&window); }
        crate::sys::keep_on_top(&window);
    }
    let _ = app.emit("side", side);
    let (alert, peek) = app.state::<Mutex<Place>>().lock().map(|place| (place.alert && layout == Layout::Compact, place.peek && layout == Layout::Compact)).unwrap_or_default();
    let _ = app.emit("alert", alert);
    let _ = app.emit("peek", peek);
    let _ = app.emit("layout", layout);
}

/// Brings the window back to its default place on the monitor the pointer is on, with the bar open.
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

/// Remembers where the user dragged the window, and settles it against the nearer edge
/// once the mouse button is let go.
pub fn moved(app: &AppHandle, to: PhysicalPosition<i32>) {
    let state = app.state::<Mutex<Place>>();
    let Ok(place) = state.lock() else { return };
    if !place.may_snap((to.x, to.y)) { return; }
    drop(place);
    settle(app.clone());
}

impl Place {
    /// Only a dictation's mark has the panel, and asking again for what it already is does nothing.
    fn may_peek(&self, on: bool) -> bool {
        self.layout == Layout::Compact && self.short && !self.alert && self.peek != on
    }

    fn may_snap(&self, at: (i32, i32)) -> bool {
        self.positioned != Some(at)
            && self.layout != Layout::Editor
            && !(matches!(self.layout, Layout::Bar | Layout::Compact) && self.streaming_preview)
    }

    // Only commit a drag after release, against the live window position. A
    // queued Moved from an earlier shape may arrive after automatic placement.
    // Returns where it settles and whether the page has to lay itself out again.
    fn finish_drag(&mut self, at: (i32, i32), size: (i32, i32), area: Area, scale: f64) -> Option<((i32, i32), bool)> {
        if !self.may_snap(at) { return None; }
        let before = (self.saved.dock_left, self.above, self.centred);
        // The row is at the bottom of a window that opened upwards.
        let row = if self.above { at.1 + size.1 - (self.layout.row() * scale).round() as i32 } else { at.1 };
        self.saved.dock_left = nearer_left(at.0 + size.0 / 2, area);
        self.saved.dock_y = Some(row - self.layout.inset(scale));
        self.unsaved = true;
        let (target, above) = corner(self.layout, size, area, scale, &self.saved, false);
        self.above = above;
        self.centred = false;
        self.positioned = Some(target);
        Some((target, before != (self.saved.dock_left, above, false)))
    }
}

/// Whether a drag has begun whose end has not been placed and saved yet.
static SETTLING: AtomicBool = AtomicBool::new(false);

/// Waits for the drag to end, then puts the window against the nearer side of its screen.
fn settle(app: AppHandle) {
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
    let Some((target, changed)) = end else { return };
    // Moving to where it already is would only start another round.
    if (at.x, at.y) != target {
        let _ = window.set_position(PhysicalPosition::new(target.0, target.1));
    }
    if changed { let _ = app.emit("side", side(app)); }
}

/// Compare in physical pixels so moving between displays still honors the new scale.
fn frame_changes(now: Option<((i32, i32), (i32, i32))>, to: (i32, i32), size: (i32, i32)) -> (bool, bool) {
    now.map_or((true, true), |(at, was)| (at != to, was != size))
}

/// Whether to move the window before resizing it. Resizing keeps the top-left corner, so a window
/// against the right edge that shrinks would first show its far end, where the mark is not.
/// Moving it first slides that end off screen for the moment instead.
fn move_first(now: Option<((i32, i32), (i32, i32))>, to: (i32, i32), size: (i32, i32)) -> bool {
    now.is_some_and(|(at, was)| at.0 != to.0 && (size.0 < was.0 || size.1 < was.1))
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

    #[test]
    fn the_card_rolls_up_as_fast_as_the_page_plays_it() {
        let tokens: serde_json::Value = serde_json::from_str(include_str!("../../../assets/design/tokens.json")).unwrap();
        assert_eq!(tokens["motion"]["fast"].as_u64(), Some(CARD_MS));
    }

    /// The middle of the row of a window at `at`, which is where the mark is drawn.
    fn middle(layout: Layout, at: (i32, i32), size: (i32, i32), above: bool, scale: f64) -> i32 {
        let row = (layout.row() * scale).round() as i32;
        (if above { at.1 + size.1 - row } else { at.1 }) + row / 2
    }

    fn px(size: (f64, f64), scale: f64) -> (i32, i32) {
        ((size.0 * scale).round() as i32, (size.1 * scale).round() as i32)
    }

    fn resting(layout: Layout, saved: Saved) -> Place {
        Place { visibility: FloatVisibility::Always, profile_here: false, passive: false, layout, saved, positioned: None, unsaved: false, short: true, streaming_preview: false, alert: false, peek: false, above: false, centred: false }
    }

    #[test]
    fn the_resting_mark_hugs_the_right_edge() {
        assert_eq!(corner(Layout::Docked, (48, 24), SCREEN, 1.0, &Saved::default(), false), ((1872, 872), false));
        let dragged = Saved { dock_y: Some(5000), ..Saved::default() };
        assert_eq!(corner(Layout::Docked, (48, 24), SCREEN, 1.0, &dragged, false), ((1872, 1016), false));
    }

    #[test]
    fn a_place_saved_by_the_72_pixel_button_keeps_its_middle() {
        // The old button at 300 had its middle at 336.
        for left in [false, true] {
            let saved = Saved { dock_y: Some(300), dock_left: left };
            for layout in [Layout::Docked, Layout::Compact, Layout::Bar, Layout::Editor] {
                let size = px(layout.size(false), 1.0);
                let (at, above) = corner(layout, size, SCREEN, 1.0, &saved, false);
                assert_eq!(middle(layout, at, size, above, 1.0), 336, "{layout:?}");
            }
        }
    }

    #[test]
    fn a_second_click_on_the_same_spot_still_lands_on_the_mark() {
        for scale in [1.0, 1.25, 1.5] {
            for dock_left in [false, true] {
                for dock_y in [None, Some(0), Some(300), Some(1000)] {
                    let saved = Saved { dock_y, dock_left };
                    assert!(!starts_centred(Layout::Compact, FloatVisibility::Always, &saved));
                    assert!(!starts_centred(Layout::Compact, FloatVisibility::Follow, &saved));
                    let rest = px(MARK, scale);
                    let (from, _) = corner(Layout::Docked, rest, SCREEN, scale, &saved, false);
                    for open in [MARK, PEEK, ALERT] {
                        let size = px(open, scale);
                        let (to, above) = corner(Layout::Compact, size, SCREEN, scale, &saved, false);
                        // Everything the resting mark took a click on is inside the open mark's row.
                        assert!(to.0 <= from.0 && to.0 + size.0 >= from.0 + rest.0, "{saved:?} {open:?} at {scale}");
                        assert_eq!(middle(Layout::Compact, to, size, above, scale), from.1 + rest.1 / 2, "{saved:?} {open:?} at {scale}");
                        assert!(to.1 >= SCREEN.top && to.1 + size.1 <= SCREEN.bottom);
                    }
                }
            }
        }
    }

    #[test]
    fn the_mark_is_centred_only_when_it_comes_and_goes_and_was_never_dragged() {
        let size = px(MARK, 1.0);
        assert!(starts_centred(Layout::Compact, FloatVisibility::Brief, &Saved::default()));
        assert!(!starts_centred(Layout::Docked, FloatVisibility::Brief, &Saved::default()));
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default(), true), ((936, 872), false));
        let saved = Saved { dock_y: Some(400), dock_left: true };
        assert!(!starts_centred(Layout::Compact, FloatVisibility::Brief, &saved));
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &saved, false), ((0, 424), false));
    }

    #[test]
    fn repeated_drags_never_drift() {
        for scale in [1.0, 1.25, 1.5] {
            for (layout, shape, above) in [(Layout::Docked, MARK, false), (Layout::Compact, MARK, false), (Layout::Compact, PEEK, true), (Layout::Bar, (460.0, BAR_HEIGHT), false)] {
                let size = px(shape, scale);
                let mut place = resting(layout, Saved::default());
                place.above = above;
                // Dropped away from the edge: only sideways movement is left to do.
                let (target, _) = place.finish_drag((1500, 500), size, SCREEN, scale).unwrap();
                let row = (layout.row() * scale).round() as i32;
                let kept = if above { 500 + size.1 - row } else { 500 };
                assert_eq!(middle(layout, target, size, place.above, scale), kept + row / 2, "{layout:?} at {scale}");
                let saved = place.saved;
                place.finish_drag((1500, target.1), size, SCREEN, scale).unwrap();
                assert_eq!(place.saved, saved, "{layout:?} at {scale}");
            }
        }
    }

    #[test]
    fn the_panel_opens_only_for_a_dictations_mark_and_only_on_a_change() {
        let mut place = resting(Layout::Compact, Saved::default());
        assert!(place.may_peek(true));
        assert!(!place.may_peek(false));
        place.peek = true;
        assert!(!place.may_peek(true));
        assert!(place.may_peek(false));
        place.peek = false;
        place.alert = true;
        assert!(!place.may_peek(true));
        place.alert = false;
        place.short = false;
        assert!(!place.may_peek(true));
        assert!(!resting(Layout::Docked, Saved::default()).may_peek(true));
    }

    #[test]
    fn quick_restart_and_editor_fold_use_the_same_caption_preference() {
        assert_eq!(work_layout(false), Layout::Compact);
        assert_eq!(work_layout(true), Layout::Compact);
    }

    #[test]
    fn repeating_a_frame_never_moves_or_resizes_the_capsule() {
        let at = (100, 200);
        let size = (120, 30);
        let now = Some((at, size));
        assert_eq!(frame_changes(None, at, size), (true, true));
        assert_eq!(frame_changes(now, at, size), (false, false));
        assert_eq!(frame_changes(now, (0, 200), size), (true, false));
        assert_eq!(frame_changes(now, at, (180, 45)), (false, true));
    }

    #[test]
    fn programmatic_position_does_not_become_a_drag_even_after_a_stale_move() {
        for (scale, size) in [(1.0, (48, 24)), (1.5, (72, 36))] {
            let mut place = resting(Layout::Compact, Saved::default());
            place.centred = true;
            let (center, _) = corner(place.layout, size, SCREEN, scale, &place.saved, true);
            place.positioned = Some(center);
            assert!(!place.may_snap(center)); // native echo of set_position
            assert!(place.may_snap((100, 200))); // queued old event: recheck live position
            assert_eq!(place.finish_drag(center, size, SCREEN, scale), None);
            assert_eq!(place.saved, Saved::default());
            assert!(!place.unsaved);
            assert_eq!(place.finish_drag((100, 200), size, SCREEN, scale), Some(((0, 200), true)));
            assert_eq!(place.saved, Saved { dock_y: Some(200 - (24.0 * scale) as i32), dock_left: true });
            assert!(place.unsaved);
            assert_eq!(place.finish_drag((0, 200), size, SCREEN, scale), None); // snap echo
            assert_eq!(place.finish_drag((1700, 400), size, SCREEN, scale), Some(((SCREEN.right - size.0, 400), true)));
        }
    }

    #[test]
    fn a_minimised_window_is_not_a_place() {
        assert!(parked(PhysicalPosition::new(-32000, -32000)));
        assert!(!parked(PhysicalPosition::new(-1920, 200)));
    }

    #[test]
    fn the_resting_mark_can_live_on_the_left() {
        let left = Saved { dock_y: Some(300), dock_left: true };
        assert_eq!(corner(Layout::Docked, (48, 24), SCREEN, 1.0, &left, false), ((0, 324), false));
        assert!(nearer_left(900, SCREEN));
        assert!(!nearer_left(1000, SCREEN));
        // Files from before the choice keep the mark on the right, and an old bar position is ignored.
        let old: Saved = serde_json::from_str(r#"{"bar":[10,10],"dock_y":40}"#).unwrap();
        assert_eq!(old, Saved { dock_y: Some(40), dock_left: false });
    }

    #[test]
    fn the_bar_grows_from_the_edge_towards_the_middle() {
        let right = Saved { dock_y: Some(300), dock_left: false };
        assert_eq!(corner(Layout::Bar, (460, 48), SCREEN, 1.0, &right, false), ((1460, 312), false));
        let left = Saved { dock_y: Some(300), dock_left: true };
        assert_eq!(corner(Layout::Bar, (460, 48), SCREEN, 1.0, &left, false), ((0, 312), false));
        // Scaled, the row keeps its place.
        assert_eq!(corner(Layout::Bar, (690, 72), SCREEN, 1.5, &right, false), ((1230, 318), false));
    }

    #[test]
    fn the_pill_is_short_while_dictating() {
        assert_eq!(Layout::Bar.size(true), (240.0, BAR_HEIGHT));
        assert_eq!(Layout::Bar.size(false), (460.0, BAR_HEIGHT));
        // The other shapes keep their size.
        assert_eq!(Layout::Editor.size(true), Layout::Editor.size(false));
        let right = Saved { dock_y: Some(300), dock_left: false };
        assert_eq!(corner(Layout::Bar, (240, 48), SCREEN, 1.0, &right, false), ((1680, 312), false));
    }

    #[test]
    fn a_shrinking_window_on_the_right_moves_before_it_resizes() {
        // Folding into the mark on the right: the window moves to the edge first.
        assert!(move_first(Some(((1460, 300), (460, 72))), (1848, 300), (72, 72)));
        // On the left the corner stays put, and growing always resizes first.
        assert!(!move_first(Some(((0, 300), (460, 72))), (0, 300), (72, 72)));
        assert!(!move_first(Some(((1848, 300), (72, 72))), (1460, 300), (460, 72)));
        // The editor above the row shrinking back to the bar keeps its left edge, so it resizes first.
        assert!(!move_first(Some(((1460, 92), (460, 280))), (1460, 300), (460, 72)));
        assert!(!move_first(None, (0, 0), (72, 72)));
    }

    #[test]
    fn the_editor_opens_above_when_there_is_no_room_below() {
        let high = Saved { dock_y: Some(100), dock_left: false };
        assert_eq!(corner(Layout::Editor, (460, 280), SCREEN, 1.0, &high, false), ((1460, 112), false));
        // Near the bottom the card goes above, and the bar's row stays at 912.
        let low = Saved { dock_y: Some(900), dock_left: false };
        assert_eq!(corner(Layout::Editor, (460, 280), SCREEN, 1.0, &low, false), ((1460, 680), true));
    }

    #[test]
    fn streaming_preview_keeps_the_recording_bar_at_its_anchor() {
        let size = (460, STREAMING_HEIGHT as i32);
        let high = Saved { dock_y: Some(100), dock_left: false };
        let low = Saved { dock_y: Some(900), dock_left: false };
        assert_eq!(corner(Layout::Bar, size, SCREEN, 1.0, &high, false), ((1460, 112), false));
        assert_eq!(corner(Layout::Bar, size, SCREEN, 1.0, &low, false), ((1460, 768), true));
    }

    #[test]
    fn a_problem_opens_under_the_mark_and_above_it_at_the_bottom() {
        let size = px(ALERT, 1.0);
        // Centred like the mark, keeping its row's top (872) when there is room below it.
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default(), true), (((1920 - size.0) / 2, 872), false));
        // At the bottom edge it grows upwards instead, so its lower edge stays on the mark's row (1040).
        let low = Saved { dock_y: Some(1010), dock_left: false };
        let (at, above) = corner(Layout::Compact, size, SCREEN, 1.0, &low, false);
        assert!(above);
        assert_eq!(at.1 + size.1, 1040);
    }

    #[test]
    fn captions_open_from_the_marks_own_row() {
        let size = (460, STREAMING_HEIGHT as i32);
        // Near the bottom the words open above, and the mark's row stays where it was (872..896).
        let (at, above) = corner(Layout::Compact, size, SCREEN, 1.0, &Saved::default(), true);
        assert!(above);
        assert_eq!(at.1 + size.1, 896);
        let high = Saved { dock_y: Some(100), dock_left: false };
        assert_eq!(corner(Layout::Compact, size, SCREEN, 1.0, &high, false), ((1460, 124), false));
    }

    #[test]
    fn a_position_from_a_missing_monitor_is_pulled_back_on_screen() {
        let second = Area { left: 1920, top: 0, right: 3840, bottom: 1040 };
        let lost = Saved { dock_y: Some(2000), dock_left: true };
        assert_eq!(corner(Layout::Docked, (48, 24), second, 1.0, &lost, false), ((1920, 1016), false));
    }
}
