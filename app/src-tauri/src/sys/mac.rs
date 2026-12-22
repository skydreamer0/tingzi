//! macOS: AppKit for the frontmost program and the pasteboard, Quartz events for keys,
//! the keychain for the service key, and a launch agent for starting at login.
//!
//! macOS has no Tingzi Zhuyin input method, so the choices the Windows text service reads are
//! accepted and dropped here.

use crate::deliver::Spot;
use crate::dialogs::Kind;
use core_foundation::base::{CFRelease, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplicationActivationOptions, NSApplicationActivationPolicy, NSPasteboard, NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;
use std::ffi::c_void;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::Manager;

/// The system's name, for messages that send the user to its settings.
pub const SYSTEM: &str = "macOS";
pub fn claude_console(_: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    Err(std::io::ErrorKind::Unsupported.into())
}
pub fn read_claude_editor_file(_: &std::path::Path, _: &std::path::Path, _: usize) -> std::io::Result<Vec<u8>> {
    Err(std::io::ErrorKind::Unsupported.into())
}
/// What the settings page is told, so it can word itself for this system.
pub const PLATFORM: &str = "macos";
/// How the installer for this system is named on the Releases page: its start and end. None when there is none yet, so the page is opened instead.
pub const UPDATE_INSTALLER: Option<(&str, &str)> = None;
/// Where the service key is kept, as the user knows it.
pub const KEY_STORE: &str = "鑰匙圈";
/// The modifier keys as the user reads them, in the order a shortcut is written: Control, Option, Shift and Command.
pub const MODIFIER_KEYS: [&str; 4] = ["Control", "Option", "Shift", "Command"];
/// The system page that lists keyboards and input sources.
pub const LANGUAGE_SETTINGS: &str = "x-apple.systempreferences:com.apple.Keyboard-Settings.extension";

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CGEventKeyboardSetUnicodeString(event: *mut c_void, length: std::ffi::c_ulong, string: *const u16);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
}

/// The keys and buttons held now, whichever program they were pressed in.
const COMBINED_STATE: i32 = 0;
const SHIFT: u64 = 0x0002_0000;
const CONTROL: u64 = 0x0004_0000;
const OPTION: u64 = 0x0008_0000;
const COMMAND: u64 = 0x0010_0000;

// ---- Text

/// Character-level script conversion from the system's own tables.
pub fn convert_script(text: &str, simplified: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    autoreleasepool(|_| {
        let transform = NSString::from_str(if simplified { "Hant-Hans" } else { "Hans-Hant" });
        #[allow(unused_unsafe)]
        let mapped = unsafe { NSString::from_str(text).stringByApplyingTransform_reverse(&transform, false) };
        mapped.map_or_else(|| text.to_string(), |mapped| mapped.to_string())
    })
}

// ---- Where the keyboard is

/// The process of the program in front, when there is one.
fn frontmost() -> Option<u32> {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let program = unsafe { NSWorkspace::sharedWorkspace().frontmostApplication() }?;
        #[allow(unused_unsafe)]
        let process = unsafe { program.processIdentifier() };
        u32::try_from(process).ok()
    })
}

/// The program in front. macOS does not show another program's windows or fields without the
/// accessibility permission, so the program stands for its window and no control is named.
pub fn spot() -> Spot {
    let process = frontmost().unwrap_or(0);
    Spot { window: process as isize, process, focus: 0 }
}

/// A PID alone is not a native text/caret identity. Keep B2 text in its preview
/// until a verified, range-addressed macOS writer is available.
pub struct LiveField;

#[derive(Debug)]
pub(crate) struct FieldElement(usize);

impl Drop for FieldElement {
    fn drop(&mut self) { unsafe { CFRelease(self.0 as *const c_void); } }
}
impl PartialEq for FieldElement {
    fn eq(&self, other: &Self) -> bool {
        unsafe { CFEqual(self.0 as *const c_void, other.0 as *const c_void) != 0 }
    }
}
impl Eq for FieldElement {}

pub(crate) fn capture_field_identity(target: Spot) -> Option<super::FieldIdentity> {
    static QUERYING: AtomicBool = AtomicBool::new(false);
    if target.process == 0 || QUERYING.swap(true, Ordering::SeqCst) { return None; }
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let spawn = std::thread::Builder::new().name("field-identity".into()).spawn(move || {
        struct Lease;
        impl Drop for Lease { fn drop(&mut self) { QUERYING.store(false, Ordering::SeqCst); } }
        let _lease = Lease;
        let result = ax_field_identity(target);
        let _ = send.send(result);
    });
    if spawn.is_err() { QUERYING.store(false, Ordering::SeqCst); return None; }
    receive.recv_timeout(Duration::from_millis(350)).ok().flatten()
}

fn ax_field_identity(target: Spot) -> Option<super::FieldIdentity> {
    unsafe {
        let application = AXUIElementCreateApplication(i32::try_from(target.process).ok()?);
        if application.is_null() { return None; }
        let application = FieldElement(application as usize);
        if AXUIElementSetMessagingTimeout(application.0 as *const c_void, 0.15) != 0 { return None; }
        let focused_name = CFString::from_static_string("AXFocusedUIElement");
        let mut focused = std::ptr::null();
        if AXUIElementCopyAttributeValue(application.0 as *const c_void, focused_name.as_concrete_TypeRef(), &mut focused) != 0
            || focused.is_null() { return None; }
        let element = FieldElement(focused as usize);
        if AXUIElementSetMessagingTimeout(focused, 0.15) != 0 { return None; }
        let mut process = 0;
        if AXUIElementGetPid(focused, &mut process) != 0 || process as u32 != target.process { return None; }
        let attribute = |name: &'static str| -> Option<String> {
            let name = CFString::from_static_string(name);
            let mut value = std::ptr::null();
            if AXUIElementCopyAttributeValue(focused, name.as_concrete_TypeRef(), &mut value) != 0 || value.is_null() { return None; }
            Some(CFString::wrap_under_create_rule(value as CFStringRef).to_string())
        };
        let role = attribute("AXRole")?;
        if !["AXTextField", "AXTextArea", "AXComboBox"].contains(&role.as_str()) { return None; }
        let subrole = attribute("AXSubrole");
        if subrole.as_deref() == Some("AXSecureTextField") || (role == "AXTextField" && subrole.is_none()) { return None; }
        let value_name = CFString::from_static_string("AXValue");
        let mut settable = 0;
        if AXUIElementIsAttributeSettable(focused, value_name.as_concrete_TypeRef(), &mut settable) != 0 || settable == 0 { return None; }
        Some(super::FieldIdentity::Ax { process: target.process, element: std::sync::Arc::new(element) })
    }
}
impl LiveField {
    pub fn capture(_: Spot) -> Option<Self> { None }
    pub fn drafts(&self) -> bool { false }
    pub fn apply(&self, _: &str, _: &str, _: &dyn Fn() -> bool) -> crate::deliver::ConfirmedWrite {
        crate::deliver::ConfirmedWrite::Refused
    }
}

/// There is no verified per-field native writer on this platform yet. B2 keeps the full
/// result available for manual copying; ordinary paste operations are unchanged.
pub fn write_confirmed_edit(
    _spot: &Spot, _text: &str, _valid_focus_and_round: &dyn Fn() -> bool,
) -> Option<crate::deliver::ConfirmedWrite> {
    None
}

/// macOS has no text box that can be written to from outside; text always goes through the pasteboard.
pub fn write_to_text_box(_: &Spot, _: &str) -> Option<crate::deliver::ConfirmedWrite> { None }

/// The number `spot` gives this program when it is in front, since windows are not told apart here.
pub fn window_id(_window: &tauri::WebviewWindow) -> isize {
    std::process::id() as isize
}

/// Whether this very window, not another one of this program, has the keyboard.
pub fn in_front(window: &tauri::WebviewWindow) -> bool {
    frontmost() == Some(std::process::id()) && window.is_focused().unwrap_or(false)
}

/// Whether the keyboard can go back to this program: it is still running.
pub fn can_return(spot: &Spot) -> bool {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let program = unsafe { NSRunningApplication::runningApplicationWithProcessIdentifier(spot.process as i32) };
        spot.process != 0 && program.is_some()
    })
}

/// Gives the keyboard to another program without waiting for it, so the window thread can call it.
pub fn hand_over(spot: &Spot) {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let program = unsafe { NSRunningApplication::runningApplicationWithProcessIdentifier(spot.process as i32) };
        if let Some(program) = program {
            #[allow(unused_unsafe)]
            let _ = unsafe { program.activateWithOptions(NSApplicationActivationOptions::empty()) };
        }
    });
}

/// Hands the keyboard back to the program recording started from, and waits until it is in front.
pub fn bring_forward(spot: &Spot) {
    hand_over(spot);
    for _ in 0..20 {
        if frontmost() == Some(spot.process) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // The program in front still has to give the keyboard to its own window.
    std::thread::sleep(Duration::from_millis(80));
}

pub fn modifier_held() -> bool {
    // SAFETY: reads the current key state; no pointers involved.
    unsafe { CGEventSourceFlagsState(COMBINED_STATE) & (SHIFT | CONTROL | OPTION | COMMAND) != 0 }
}

/// Whether the main mouse button is down, as it is for the length of a drag.
pub fn mouse_held() -> bool {
    // SAFETY: reads the current button state; no pointers involved.
    unsafe { CGEventSourceButtonState(COMBINED_STATE, 0) }
}

/// Whether macOS lets this app press keys in other programs. The first time it does not, macOS
/// shows its own request, which leads to Privacy & Security > Accessibility.
fn may_press_keys() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    // SAFETY: the dictionary lives until the call returns, and the key is a constant the system owns.
    unsafe {
        if AXIsProcessTrusted() != 0 {
            return true;
        }
        if !ASKED.swap(true, Ordering::SeqCst) {
            let prompt = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
            let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
            return AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) != 0;
        }
    }
    false
}

/// Presses Command+V. False when macOS has not been told this app may press keys.
pub fn press_paste() -> bool {
    /// The key in V's place on a US keyboard; programs read it together with Command.
    const V: u16 = 9;
    press_with_command(V)
}

/// Presses Command+C, so the program in front copies what is selected. False when the keys could not be sent.
pub fn press_copy() -> bool {
    /// The key in C's place on a US keyboard.
    const C: u16 = 8;
    press_with_command(C)
}

fn press_with_command(letter: u16) -> bool {
    if !may_press_keys() {
        return false;
    }
    const WHOLE_SYSTEM: u32 = 0;
    // SAFETY: each event is checked, used and released here; a null source means the default one.
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), letter, true);
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), letter, false);
        let made = !down.is_null() && !up.is_null();
        if made {
            CGEventSetFlags(down, COMMAND);
            CGEventSetFlags(up, COMMAND);
            CGEventPost(WHOLE_SYSTEM, down);
            CGEventPost(WHOLE_SYSTEM, up);
        }
        for event in [down, up] {
            if !event.is_null() {
                CFRelease(event as *const c_void);
            }
        }
        made
    }
}

/// Claudio `typeText`: posts key events that carry the characters themselves, 40 characters at
/// a time, to the program in front. False when macOS has not let this app press keys.
pub fn type_text(text: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    if !may_press_keys() {
        return false;
    }
    let characters: Vec<&str> = text.graphemes(true).collect();
    characters.chunks(40).all(|chunk| {
        let units: Vec<u16> = chunk.concat().encode_utf16().collect();
        post_key(0, Some(&units))
    })
}

/// Claudio `sendKey(BACKSPACE_KEY)`, `count` times.
pub fn press_backspaces(count: usize) -> bool {
    /// The Delete (backspace) key.
    const BACKSPACE: u16 = 51;
    if !may_press_keys() {
        return false;
    }
    (0..count).all(|_| post_key(BACKSPACE, None))
}

fn post_key(key: u16, characters: Option<&[u16]>) -> bool {
    /// kCGHIDEventTap, where Claudio posts its keys.
    const HID: u32 = 0;
    // SAFETY: each event is checked, used and released here; a null source means the default one.
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), key, true);
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), key, false);
        let made = !down.is_null() && !up.is_null();
        if made {
            for event in [down, up] {
                if let Some(units) = characters {
                    CGEventKeyboardSetUnicodeString(event, units.len() as std::ffi::c_ulong, units.as_ptr());
                }
                CGEventPost(HID, event);
            }
        }
        for event in [down, up] {
            if !event.is_null() {
                CFRelease(event as *const c_void);
            }
        }
        made
    }
}

/// Claudio's cues: "Tink" when recording starts, "Pop" when it stops. Plays without waiting.
pub fn play_cue(start: bool) {
    let name = if start { "Tink" } else { "Pop" };
    let player = Command::new("/usr/bin/afplay")
        .arg(format!("/System/Library/Sounds/{name}.aiff"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut player) = player {
        // Reap the player so it does not linger as a finished process.
        std::thread::spawn(move || player.wait());
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(process: i32) -> *const c_void;
    fn AXUIElementGetPid(element: *const c_void, process: *mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, seconds: f32) -> i32;
    fn AXUIElementCreateSystemWide() -> *const c_void;
    fn AXUIElementCopyAttributeValue(element: *const c_void, attribute: CFStringRef, value: *mut *const c_void) -> i32;
    fn AXUIElementIsAttributeSettable(element: *const c_void, attribute: CFStringRef, settable: *mut u8) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events: u64,
        callback: extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
        info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut c_void) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: CFStringRef);
    fn CFRunLoopRun();
}

/// Claudio's `browserBundleIDs`: browsers whose web text fields the system does not expose.
const BROWSERS: [&str; 19] = [
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "com.google.Chrome",
    "com.google.Chrome.canary",
    "com.google.Chrome.beta",
    "com.google.Chrome.dev",
    "com.apple.Safari",
    "com.apple.SafariTechnologyPreview",
    "com.microsoft.edgemac",
    "com.brave.Browser",
    "com.brave.Browser.beta",
    "com.brave.Browser.nightly",
    "company.thebrowser.Browser",
    "company.thebrowser.dia",
    "com.operasoftware.Opera",
    "com.vivaldi.Vivaldi",
    "com.kagi.kagimacOS",
    "io.zen-browser.zen",
];

fn browser_frontmost() -> bool {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let Some(program) = (unsafe { NSWorkspace::sharedWorkspace().frontmostApplication() }) else { return false };
        #[allow(unused_unsafe)]
        let id = unsafe { program.bundleIdentifier() };
        id.is_some_and(|id| BROWSERS.contains(&id.to_string().as_str()))
    })
}

/// Claudio `focusedElementIsEditable`, line for line.
pub fn focused_field_editable() -> bool {
    // SAFETY: every object copied here is released here; a failed copy leaves the pointer null.
    unsafe {
        let system = AXUIElementCreateSystemWide();
        if system.is_null() {
            return browser_frontmost();
        }
        let focused_name = CFString::from_static_string("AXFocusedUIElement");
        let mut focused: *const c_void = std::ptr::null();
        let found = AXUIElementCopyAttributeValue(system, focused_name.as_concrete_TypeRef(), &mut focused) == 0 && !focused.is_null();
        CFRelease(system);
        let mut role = String::new();
        if found {
            let role_name = CFString::from_static_string("AXRole");
            let mut value: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(focused, role_name.as_concrete_TypeRef(), &mut value) == 0 && !value.is_null() {
                role = CFString::wrap_under_create_rule(value as CFStringRef).to_string();
            }
        }
        let editable = if ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"].contains(&role.as_str()) {
            true
        } else if browser_frontmost() {
            true
        } else if found {
            let value_name = CFString::from_static_string("AXValue");
            let mut settable = 0u8;
            AXUIElementIsAttributeSettable(focused, value_name.as_concrete_TypeRef(), &mut settable) == 0
                && settable != 0
                && !["AXScrollArea", "AXWebArea", "AXGroup", "AXButton", "AXList", "AXImage", "AXUnknown", ""].contains(&role.as_str())
        } else {
            false
        };
        if !focused.is_null() {
            CFRelease(focused);
        }
        editable
    }
}

/// The whole text of the focused field (its AXValue), for the real-machine check of live typing.
/// None when the field has no text value.
pub fn focused_field_text() -> Option<String> {
    // SAFETY: every object copied here is released here; a failed copy leaves the pointer null.
    unsafe {
        let system = AXUIElementCreateSystemWide();
        if system.is_null() {
            return None;
        }
        let focused_name = CFString::from_static_string("AXFocusedUIElement");
        let mut focused: *const c_void = std::ptr::null();
        let found = AXUIElementCopyAttributeValue(system, focused_name.as_concrete_TypeRef(), &mut focused) == 0 && !focused.is_null();
        CFRelease(system);
        if !found {
            return None;
        }
        let value_name = CFString::from_static_string("AXValue");
        let mut value: *const c_void = std::ptr::null();
        let copied = AXUIElementCopyAttributeValue(focused, value_name.as_concrete_TypeRef(), &mut value) == 0 && !value.is_null();
        CFRelease(focused);
        if !copied {
            return None;
        }
        if core_foundation::base::CFGetTypeID(value) != CFString::type_id() {
            CFRelease(value);
            return None;
        }
        Some(CFString::wrap_under_create_rule(value as CFStringRef).to_string())
    }
}

type KeySeen = Box<dyn Fn(u16, bool) -> bool + Send + Sync>;
static KEYS_SEEN: OnceLock<KeySeen> = OnceLock::new();
static KEY_TAP: std::sync::atomic::AtomicPtr<c_void> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Claudio's session event tap: key presses and releases go to `seen` with their key code and
/// whether they went down; true swallows the event. Right Option, Right Command and Caps Lock
/// arrive as modifier changes, which Claudio's tap does not listen to; here they are read from the
/// modifier flags. Installed once. False when macOS refused the tap (no accessibility permission).
pub fn watch_keys(seen: impl Fn(u16, bool) -> bool + Send + Sync + 'static) -> bool {
    if KEYS_SEEN.set(Box::new(seen)).is_err() {
        return true;
    }
    let (sender, installed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        const SESSION: u32 = 1;
        const HEAD: u32 = 0;
        const DEFAULT: u32 = 0;
        const KEY_DOWN: u64 = 10;
        const KEY_UP: u64 = 11;
        const FLAGS_CHANGED: u64 = 12;
        let mask = (1 << KEY_DOWN) | (1 << KEY_UP) | (1 << FLAGS_CHANGED);
        // SAFETY: the callback is a plain function; this thread runs the tap's run loop forever.
        unsafe {
            let mut tap = CGEventTapCreate(SESSION, HEAD, DEFAULT, mask, key_tap, std::ptr::null_mut());
            let _ = sender.send(!tap.is_null());
            // Claudio: without the accessibility permission, ask once and try again every 3 seconds.
            if tap.is_null() {
                let _ = may_press_keys();
            }
            while tap.is_null() {
                std::thread::sleep(Duration::from_secs(3));
                tap = CGEventTapCreate(SESSION, HEAD, DEFAULT, mask, key_tap, std::ptr::null_mut());
            }
            KEY_TAP.store(tap, Ordering::SeqCst);
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            CFRunLoopRun();
        }
    });
    installed.recv().unwrap_or(false)
}

/// Whether the key tap is running.
pub fn keys_watched() -> bool {
    !KEY_TAP.load(Ordering::SeqCst).is_null()
}

extern "C" fn key_tap(_proxy: *mut c_void, kind: u32, event: *mut c_void, _info: *mut c_void) -> *mut c_void {
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const FLAGS_CHANGED: u32 = 12;
    const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
    const KEYCODE: u32 = 9;
    // SAFETY: the event is valid for the length of the callback.
    unsafe {
        if kind == DISABLED_BY_TIMEOUT || kind == DISABLED_BY_USER_INPUT {
            let tap = KEY_TAP.load(Ordering::SeqCst);
            if !tap.is_null() {
                CGEventTapEnable(tap, true);
            }
            return event;
        }
        let code = CGEventGetIntegerValueField(event, KEYCODE) as u16;
        let down = match kind {
            KEY_DOWN => true,
            KEY_UP => false,
            FLAGS_CHANGED => {
                let flags = CGEventGetFlags(event);
                match code {
                    61 => flags & 0x40 != 0,       // right Option (NX_DEVICERALTKEYMASK)
                    54 => flags & 0x10 != 0,       // right Command (NX_DEVICERCMDKEYMASK)
                    57 => flags & 0x1_0000 != 0,   // Caps Lock: its lock state
                    _ => return event,
                }
            }
            _ => return event,
        };
        if KEYS_SEEN.get().is_some_and(|seen| seen(code, down)) {
            return std::ptr::null_mut();
        }
        event
    }
}

/// The new shortcut is a Windows right Alt, not a macOS Option binding.
pub fn set_right_alt_tap(enabled: bool, _: impl Fn() + Send + Sync + 'static) -> bool { !enabled }
pub fn right_alt_target_ready() -> bool { false }
pub fn watch_foreground() -> bool { false }
pub fn foreground_generation() -> u64 { 0 }

pub fn set_english_lock_programs(programs: &[String]) -> std::io::Result<()> {
    if programs.is_empty() { Ok(()) }
    else { Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "English lock requires Windows TSF")) }
}

/// A number that changes whenever any program writes to the pasteboard.
pub fn clipboard_serial() -> u64 {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let count = unsafe { NSPasteboard::generalPasteboard().changeCount() };
        u64::try_from(count).unwrap_or(0)
    })
}

// ---- Programs

/// The name a program goes by: its application bundle, such as Safari.app, or the file itself
/// when it is not in one. Helpers live in bundles inside the program's own, so the outermost counts.
fn program_name(path: &Path) -> Option<String> {
    let bundle = path.iter().map(|part| part.to_string_lossy()).find(|part| part.ends_with(".app"));
    bundle.map(|name| name.into_owned()).or_else(|| path.file_name().map(|file| file.to_string_lossy().into_owned()))
}

/// The name of the program a process runs, such as Safari.app. None when macOS will not say.
pub fn program(process: u32) -> Option<String> {
    if process == 0 {
        return None;
    }
    let mut path = vec![0u8; 4096];
    // SAFETY: the buffer and its length travel together.
    let length = unsafe { libc::proc_pidpath(process as i32, path.as_mut_ptr().cast(), path.len() as u32) };
    if length <= 0 {
        return None;
    }
    program_name(Path::new(std::ffi::OsStr::from_bytes(&path[..length as usize])))
}

/// The processes of the programs in the Dock, which are the ones that can have a window on screen.
pub fn processes_on_screen() -> Vec<u32> {
    autoreleasepool(|_| {
        #[allow(unused_unsafe)]
        let programs = unsafe { NSWorkspace::sharedWorkspace().runningApplications() };
        let mut processes = Vec::new();
        for index in 0..programs.count() {
            let program = programs.objectAtIndex(index);
            #[allow(unused_unsafe)]
            let (policy, process) = unsafe { (program.activationPolicy(), program.processIdentifier()) };
            if policy == NSApplicationActivationPolicy::Regular {
                processes.extend(u32::try_from(process).ok());
            }
        }
        processes
    })
}

/// None: on macOS the Codex recogniser reads the installed version itself.
pub fn codex_version() -> Option<String> {
    None
}

/// Whether the keyboard is in the Codex desktop app. Telling its message box from its other
/// fields needs the accessibility permission, so any field in Codex counts here.
pub fn in_codex_message_box(process: u32) -> bool {
    program(process).is_some_and(|name| name.eq_ignore_ascii_case("Codex.app"))
}

/// The macOS release, such as `macOS 15.1`.
pub fn system_version() -> String {
    let answer = Command::new("sw_vers").arg("-productVersion").output();
    let version = answer.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string()).unwrap_or_default();
    if version.is_empty() { "macOS".into() } else { format!("macOS {version}") }
}

// ---- Dialogs

/// The product's name on this system, where it has no Zhuyin input method.
pub const TITLE: &str = "聽字・語音輸入";

/// Lets the user pick a file to open, or name one to save when `save_as` is given.
/// Blocks until the dialog closes; call it off the UI thread.
pub fn pick(_owner: isize, kind: Kind, save_as: Option<&str>) -> Option<PathBuf> {
    let (label, extension) = match kind {
        Kind::Wav => ("WAV 音檔", "wav"),
        Kind::Text => ("文字檔", "txt"),
        Kind::Table => ("Tab 分隔文字", "tsv"),
    };
    let dialog = rfd::FileDialog::new();
    match save_as {
        Some(name) => dialog.add_filter(label, &[extension]).set_file_name(name).save_file(),
        None if matches!(kind, Kind::Wav) => dialog.add_filter(label, &[extension]).pick_file(),
        // Word lists and tables may carry any extension, as they may on Windows.
        None => dialog.pick_file(),
    }
}

/// Asks a yes-or-no question; Cancel is the default so Return never confirms by accident.
pub fn confirm(_owner: isize, question: &str) -> bool {
    const GO_ON: &str = "繼續";
    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title(TITLE)
        .set_description(question)
        .set_buttons(rfd::MessageButtons::OkCancelCustom("取消".into(), GO_ON.into()))
        .show();
    answer == rfd::MessageDialogResult::Custom(GO_ON.into())
}

/// Opens a folder, a web address or a System Settings page with whatever macOS uses for it.
pub fn open(target: &str) -> bool {
    Command::new("open").arg(target).status().is_ok_and(|status| status.success())
}

/// Dialogs on macOS find their own place, so no window is named.
pub fn owner(_window: Option<tauri::WebviewWindow>) -> isize {
    0
}

/// The window's level set by Tauri is not cleared by other programs on macOS, so there is nothing to restore.
pub fn keep_on_top(_window: &tauri::WebviewWindow) -> bool {
    false
}

/// Tauri moves and resizes in two steps here; the caller does that when this returns false.
pub fn set_frame(_window: &tauri::WebviewWindow, _at: (i32, i32), _size: (i32, i32)) -> bool {
    false
}

/// Keep the user's typing target key. Tao's ordinary show() makes the capsule key as well.
pub fn reveal(window: &tauri::WebviewWindow) {
    let capsule = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(raw) = capsule.ns_window() else { return };
        // SAFETY: Tauri owns this NSWindow; the handle is live and only borrowed on AppKit's main thread.
        if let Some(native) = unsafe { raw.cast::<objc2_app_kit::NSWindow>().as_ref() } {
            if native.isMiniaturized() { native.deminiaturize(None); }
            native.orderFrontRegardless();
        }
    });
}

/// AppKit orders the capsule out through the existing Tauri path.
pub fn conceal(window: &tauri::WebviewWindow) {
    let _ = window.hide();
}

// ---- One running copy

/// The socket the running copy listens on, named after the single-instance name.
static SOCKET: OnceLock<PathBuf> = OnceLock::new();
mod singleton;
static LISTENER: Mutex<Option<singleton::Owner>> = Mutex::new(None);

pub fn first_instance(name: &str) -> std::io::Result<bool> {
    let dir = data();
    std::fs::create_dir_all(&dir)?;
    let socket = SOCKET.get_or_init(|| dir.join(format!("{name}.sock")));
    let Some(owner) = singleton::claim(socket)? else { return Ok(false) };
    *LISTENER.lock().map_err(|_| std::io::Error::other("instance listener unavailable"))? = Some(owner);
    Ok(true)
}

/// The installer that waits on this marker exists only on Windows.
pub fn set_busy_marker(_name: &str, _busy: bool) {}

/// Sends a named signal to the copy that is already running. False when it could not be reached.
pub fn signal(name: &str) -> bool {
    let Some(socket) = SOCKET.get() else { return false };
    // A simultaneous launch can observe the owner lock just before bind(). Retry
    // connection only, never a write whose delivery status is unknown.
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        match UnixStream::connect(socket) {
            Ok(mut running) => return running.write_all(name.as_bytes()).is_ok(),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)
                && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return false,
        }
    }
}

/// Listens for the named signals for the life of the app, and calls `raised` with a signal's place in `names`.
pub fn listen(names: Vec<String>, raised: impl Fn(usize) + Send + 'static) -> bool {
    let Some(owner) = LISTENER.lock().ok().and_then(|mut kept| kept.take()) else { return false };
    std::thread::Builder::new().spawn(move || {
        let owner = owner; // keep the file lock for the whole listener lifetime
        for arrived in owner.listener.incoming() {
            let Ok(mut arrived) = arrived else { continue };
            if let Ok(Some(index)) = singleton::signal_index(&mut arrived, &names) {
                raised(index);
            }
        }
    }).is_ok()
}

// ---- The service key

/// Every key is kept under this service, with its `name`, such as `RecognitionServiceKey`, as the account.
const KEYCHAIN_SERVICE: &str = "Tingzi";

pub fn secret_read(name: &str) -> Option<String> {
    let stored = security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, name).ok()?;
    String::from_utf8(stored).ok().filter(|key| !key.is_empty())
}

/// Stores `key` under `name` in this user's login keychain, replacing any earlier one.
pub fn secret_store(name: &str, key: &str) -> bool {
    security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, name, key.as_bytes()).is_ok()
}

pub fn secret_clear(name: &str) {
    let _ = security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, name);
}

// ---- Claude Code's own sign-in

/// Where Claude Code writes its sign-in when the Keychain refused it, which is also the only place
/// it writes when `CLAUDE_CONFIG_DIR` names another settings directory.
///
/// The Keychain entry itself is not read here: its service and account names depend on the
/// configuration directory, and reading another program's entry needs a Mac to confirm both the
/// names and the access prompt. Until that is verified, a Mac signed in only to the Keychain has no
/// sign-in source, and the app says so rather than guessing.
fn claude_login_path(config_dir: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let dir = match config_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(home?).join(".claude"),
    };
    Some(dir.join(".credentials.json"))
}

/// The stored sign-in of Claude Code: the bytes when a store was read, `None` when this computer
/// has none, an error when one is there but cannot be used. Read-only: this app never writes,
/// renews or clears it, and the bytes are never logged or sent anywhere but the service.
pub fn claude_code_login() -> std::io::Result<Option<Vec<u8>>> {
    let home = std::env::var_os("HOME");
    let config = std::env::var_os("CLAUDE_CONFIG_DIR");
    let path = claude_login_path(config.as_deref(), home.as_deref()).ok_or_else(super::login_file::unreadable)?;
    super::login_file::read(&path)
}

#[cfg(test)]
mod claude_login_path_tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn the_sign_in_file_follows_the_configured_directory() {
        let home = OsStr::new("/Users/someone");
        let named = claude_login_path(Some(OsStr::new("/tmp/claude-work")), Some(home)).unwrap();
        assert_eq!(named, PathBuf::from("/tmp/claude-work/.credentials.json"));
        let default = claude_login_path(None, Some(home)).unwrap();
        assert_eq!(default, PathBuf::from("/Users/someone/.claude/.credentials.json"));
        assert_eq!(claude_login_path(Some(OsStr::new("")), Some(home)).unwrap(), default);
        assert_eq!(claude_login_path(None, None), None);
    }
}

// ---- Choices kept by the system

/// The Zhuyin text service is Windows only, so nothing is stored for it and every choice reads as unset.
pub fn zhuyin_choices() -> [Option<u32>; 5] {
    [None; 5]
}

pub fn store_zhuyin_choices(_layout: u32, _staged: u32, _candidate_size: u32, _line_size: u32, _status_hint: Option<u32>) -> std::io::Result<()> {
    Ok(())
}

pub fn shared_script() -> Option<bool> {
    None
}

pub fn share_with_text_service(_simplified: bool, _chosen: bool, _appearance: u32) -> std::io::Result<()> {
    Ok(())
}

/// The launch agent that starts the app when the user logs in.
fn agent_file() -> PathBuf {
    home().join("Library").join("LaunchAgents").join("app.tingzi.voice.plist")
}

fn agent(program: &Path) -> String {
    let program = program.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>app.tingzi.voice</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

// macOS has no separate Zhuyin text service.
pub fn shared_choices_match(_simplified: Option<bool>, _appearance: u32) -> bool { true }

pub fn login_state() -> std::io::Result<bool> {
    match std::fs::metadata(agent_file()) {
        Ok(meta) if meta.is_file() => {
            let expected = agent(&std::env::current_exe()?);
            if meta.len() == expected.len() as u64 && std::fs::read(agent_file())? == expected.as_bytes() {
                Ok(true)
            } else {
                Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "login entry target differs"))
            }
        }
        Ok(_) => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid login entry")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Only Windows migrates the Run entry for a registered TSF package.
pub fn is_registered_float() -> bool { false }

/// macOS has no Tingzi TSF profile.
pub fn tingzi_profile_at_focus() -> bool { false }

pub fn starts_at_login() -> bool { agent_file().is_file() }

pub fn set_login_start(enabled: bool) -> std::io::Result<()> {
    let file = agent_file();
    if !enabled {
        return std::fs::remove_file(file).or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) });
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(file, agent(&std::env::current_exe()?))
}

/// The accent colour chosen in System Settings > Appearance, as red, green and blue.
pub fn accent() -> Option<(u32, u32, u32)> {
    let answer = Command::new("defaults").args(["read", "-g", "AppleAccentColor"]).output().ok()?;
    // macOS stores a number for each colour, and nothing at all for blue, the one it starts with.
    Some(match String::from_utf8_lossy(&answer.stdout).trim().parse::<i32>().unwrap_or(4) {
        -1 => (140, 140, 140),
        0 => (255, 82, 87),
        1 => (247, 130, 27),
        2 => (255, 198, 0),
        3 => (98, 186, 70),
        5 => (165, 80, 167),
        6 => (247, 79, 158),
        _ => (0, 122, 255),
    })
}

/// Reads `scutil --proxy`: whether an HTTPS proxy is on, its address, and the hosts that go direct,
/// joined with semicolons as Windows writes them.
fn read_proxy(listing: &str) -> Option<(bool, String, String)> {
    let mut enabled = false;
    let (mut server, mut port) = (None, None);
    let mut direct: Vec<&str> = Vec::new();
    for line in listing.lines() {
        let Some((name, value)) = line.split_once(" : ") else { continue };
        let (name, value) = (name.trim(), value.trim());
        match name {
            "HTTPSEnable" => enabled = value == "1",
            "HTTPSProxy" => server = Some(value),
            "HTTPSPort" => port = Some(value),
            // The hosts that go direct are numbered lines in a block of their own.
            _ if !name.is_empty() && name.bytes().all(|digit| digit.is_ascii_digit()) => direct.push(value),
            _ => {}
        }
    }
    let server = server?;
    Some((enabled, port.map_or_else(|| server.to_string(), |port| format!("{server}:{port}")), direct.join(";")))
}

/// The proxy set in System Settings > Network for HTTPS traffic to `host`.
pub fn system_proxy(host: &str) -> Option<String> {
    let answer = Command::new("scutil").arg("--proxy").output().ok()?;
    let (enabled, server, direct) = read_proxy(&String::from_utf8_lossy(&answer.stdout))?;
    crate::recognise::https_proxy(enabled, &server, &direct, host)
}

// ---- Folders and programs

/// The user's home folder.
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The user's settings, words and window position.
pub fn data() -> PathBuf {
    home().join("Library").join("Application Support").join("Tingzi")
}

/// The folder that holds the word list: the application's Resources, or the user's data folder
/// for a build that is run outside an application bundle.
pub fn install() -> Option<PathBuf> {
    let bundled = std::env::current_exe().ok().and_then(|program| Some(program.parent()?.parent()?.join("Resources")));
    [bundled, Some(data())].into_iter().flatten().find(|folder| folder.join("phrases.txt").is_file())
}

/// The Whisper program: one placed in the local recogniser's folder, or the one Homebrew installs.
/// The same program works with and without the graphics card.
pub fn whisper_program(root: &Path, _gpu: bool) -> Option<PathBuf> {
    [root.join("whisper-cli"), PathBuf::from("/opt/homebrew/bin/whisper-cli"), PathBuf::from("/usr/local/bin/whisper-cli")]
        .into_iter()
        .find(|program| program.is_file())
}

/// whisper-cli on macOS needs nothing placed beside it.
pub fn whisper_runtime(_folder: &Path) {}

/// whisper-cli on macOS needs nothing placed beside it.
pub fn copy_runtime(_carried: &Path, _folder: &Path) {}

/// Nothing to look for: no separate build is downloaded on macOS.
pub fn gpu_driver() -> bool {
    false
}

/// The archive tool that ships with macOS.
pub fn tar() -> PathBuf {
    PathBuf::from("/usr/bin/tar")
}

/// macOS has no Win32 kill-on-close jobs. The local worker owns and reaps the
/// child on orderly exit; the inherited scratch lock prevents early reclamation.
pub fn whisper_lifetime(_child: &std::process::Child) {}

/// Programs started from here never open a window of their own on macOS.
pub fn quiet(command: &mut Command) -> &mut Command {
    command
}

/// Makes the app a menu bar program: no Dock icon, and the keycap in view on every desktop.
pub fn prepare(app: &mut tauri::App) {
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    if let Some(window) = app.get_webview_window("capsule") {
        let _ = window.set_visible_on_all_workspaces(true);
    }
}

/// macOS has no Zhuyin input method, so there are no fixes typed with it.
pub fn typed_fixes() -> Option<Vec<crate::learn::Fix>> {
    None
}

pub fn note_dictation(_text: &str) {}

pub fn forget_dictations() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_goes_by_its_outermost_bundle() {
        let name = |path: &str| program_name(Path::new(path));
        assert_eq!(name("/Applications/Safari.app/Contents/MacOS/Safari").as_deref(), Some("Safari.app"));
        let helper = "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper";
        assert_eq!(name(helper).as_deref(), Some("Visual Studio Code.app"));
        assert_eq!(name("/opt/homebrew/bin/whisper-cli").as_deref(), Some("whisper-cli"));
        assert!(program(0).is_none());
    }

    #[test]
    fn the_network_proxy_is_read() {
        let listing = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n    1 : 169.254/16\n  }\n  HTTPEnable : 0\n  HTTPSEnable : 1\n  HTTPSPort : 8080\n  HTTPSProxy : 127.0.0.1\n}\n";
        assert_eq!(read_proxy(listing), Some((true, "127.0.0.1:8080".to_string(), "*.local;169.254/16".to_string())));
        assert_eq!(read_proxy("<dictionary> {\n  HTTPEnable : 0\n}\n"), None);
    }

    #[test]
    fn the_login_entry_names_the_program() {
        let entry = agent(Path::new("/Applications/Tingzi & Co.app/Contents/MacOS/Tingzi"));
        assert!(entry.contains("<string>/Applications/Tingzi &amp; Co.app/Contents/MacOS/Tingzi</string>"));
    }
}
