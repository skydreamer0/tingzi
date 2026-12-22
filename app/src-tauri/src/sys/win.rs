//! Windows: Win32 for windows, keys and dialogs, the registry for choices shared with the Zhuyin
//! text service, and Credential Manager for the service key.

use crate::deliver::Spot;
use crate::dialogs::Kind;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HWND, LPARAM, TRUE, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Globalization::{LCMapStringEx, LCMAP_SIMPLIFIED_CHINESE, LCMAP_TRADITIONAL_CHINESE};
use windows::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};
use windows::Win32::Storage::Packaging::Appx::{GetPackageFamilyName, GetPackagesByPackageFamily};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent, WaitForMultipleObjects,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, UIA_EditControlTypeId};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    VK_C, VK_V,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, MessageBoxW, SendMessageTimeoutW, SetForegroundWindow, GUITHREADINFO, GWL_STYLE, IDOK, MB_DEFBUTTON2,
    MB_ICONQUESTION, MB_OKCANCEL, MB_TOPMOST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WS_EX_TOPMOST,
};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

/// The system's name, for messages that send the user to its settings.
pub const SYSTEM: &str = "Windows";

/// Only the new native, interactive Claude Code session gets a separate console window.
pub fn claude_console(command: &mut Command) -> std::io::Result<std::process::Child> {
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    command.creation_flags(CREATE_NEW_CONSOLE).spawn()
}

/// Open once, reject reparse points/hard links, and check the final name of the very handle
/// we read. Never truncate or modify a host file. All other files/parent directories are refused.
pub fn read_claude_editor_file(file: &Path, temp: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::ffi::OsString;
    use std::io::{Error, ErrorKind, Read};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION, GETFINALPATHNAMEBYHANDLE_FLAGS};
    let reject = || Error::new(ErrorKind::InvalidData,"not this session's editor draft");
    let root = temp.canonicalize()?;
    let parent = file.parent().ok_or_else(reject)?.canonicalize()?;
    if !file.is_absolute() || !parent.starts_with(&root) {return Err(reject());}
    let name=file.file_name().and_then(|p|p.to_str()).ok_or_else(reject)?;
    if !name.strip_prefix("claude-prompt-").and_then(|s|s.strip_suffix(".md")).is_some_and(|id|
        !id.is_empty() && id.len()<=128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'-' || c==b'_')) { return Err(reject()); }
    let f=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x0020_0000).open(file)?;
    let h=HANDLE(f.as_raw_handle());
    let mut info=BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(h,&mut info) }.map_err(|_|reject())?;
    if info.nNumberOfLinks!=1 || info.dwFileAttributes & (0x400|0x10)!=0 || !f.metadata()?.is_file() || f.metadata()?.len()>limit as u64 {return Err(reject());}
    let mut name_buf=vec![0u16;32768];
    let n=unsafe { GetFinalPathNameByHandleW(h,&mut name_buf,GETFINALPATHNAMEBYHANDLE_FLAGS(0)) } as usize;
    if n==0 || n>=name_buf.len() || PathBuf::from(OsString::from_wide(&name_buf[..n])) != parent.join(name) {return Err(reject());}
    let mut bytes=Vec::new(); f.take(limit as u64+1).read_to_end(&mut bytes)?;
    if bytes.len()>limit {return Err(reject());}
    Ok(bytes)
}
#[cfg(test)]
mod native_editor_file_tests {
    use super::*;
    #[test] fn read_only_the_host_draft_in_this_private_temp_tree() {
        let t=tempfile::tempdir().unwrap();
        let sub=t.path().join("host"); std::fs::create_dir(&sub).unwrap();
        let p=sub.join("claude-prompt-test01.md"); std::fs::write(&p,"合成草稿").unwrap();
        assert_eq!(read_claude_editor_file(&p,t.path(),128).unwrap(),"合成草稿".as_bytes());
        assert!(read_claude_editor_file(&p,t.path(),2).is_err());
        let outside=tempfile::tempdir().unwrap();
        assert!(read_claude_editor_file(&p,outside.path(),128).is_err());
        let wrong=sub.join("settings.json");std::fs::write(&wrong,"{}").unwrap();
        assert!(read_claude_editor_file(&wrong,t.path(),128).is_err());
        let link=sub.join("claude-prompt-second.md");std::fs::hard_link(&p,&link).unwrap();
        assert!(read_claude_editor_file(&link,t.path(),128).is_err());
        assert_eq!(std::fs::read(&p).unwrap(),"合成草稿".as_bytes());
    }
}

/// What the settings page is told, so it can word itself for this system.
pub const PLATFORM: &str = "windows";
/// How the installer for this system is named on the Releases page: its start and end. None when there is none yet, so the page is opened instead.
pub const UPDATE_INSTALLER: Option<(&str, &str)> = Some(("Tingzi-Setup-", "-x64.exe"));
/// Where the service key is kept, as the user knows it.
pub const KEY_STORE: &str = "Windows 認證管理員";
/// The modifier keys as the user reads them, in the order a shortcut is written: Control, Alt, Shift and the Windows key.
pub const MODIFIER_KEYS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Win"];
/// The system page that lists keyboards and input languages.
pub const LANGUAGE_SETTINGS: &str = "ms-settings:regionlanguage";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn handle(value: isize) -> HWND {
    HWND(value as *mut core::ffi::c_void)
}

// ---- Text

/// Character-level script conversion from Windows; one-to-many characters follow the system table.
pub fn convert_script(text: &str, simplified: bool) -> String {
    let source: Vec<u16> = text.encode_utf16().collect();
    if source.is_empty() {
        return String::new();
    }
    let flag = if simplified { LCMAP_SIMPLIFIED_CHINESE } else { LCMAP_TRADITIONAL_CHINESE };
    let mut mapped = vec![0u16; source.len() * 2 + 1];
    // SAFETY: both buffers outlive the call and their lengths are passed with them.
    let written = unsafe { LCMapStringEx(PCWSTR::null(), flag, &source, Some(&mut mapped), None, None, None) };
    if written <= 0 {
        return text.to_string();
    }
    String::from_utf16_lossy(&mapped[..written as usize])
}

// ---- Where the keyboard is

/// The foreground window, the process that owns it, and the control with the caret.
pub fn spot() -> Spot {
    // SAFETY: these calls only read window manager state; the struct is sized as the API requires.
    unsafe {
        let window = GetForegroundWindow();
        let mut process = 0u32;
        let thread = GetWindowThreadProcessId(window, Some(&mut process));
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let focus = if thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() { info.hwndFocus.0 as isize } else { 0 };
        Spot { window: window.0 as isize, process, focus }
    }
}

/// The control with the caret, when it is a standard Windows text box that can be written to.
fn text_box(spot: &Spot) -> Option<HWND> {
    let control = handle(spot.focus);
    let mut name = [0u16; 64];
    // SAFETY: the buffer length travels with the slice; the other calls only read state.
    unsafe {
        if spot.focus == 0 || !IsWindow(control).as_bool() || !IsWindowEnabled(control).as_bool() {
            return None;
        }
        let length = GetClassNameW(control, &mut name) as usize;
        let class = String::from_utf16_lossy(&name[..length]).to_ascii_lowercase();
        const READ_ONLY: i32 = 0x0800;
        const PASSWORD: i32 = 0x0020;
        let style = GetWindowLongW(control, GWL_STYLE);
        ((class == "edit" || class.starts_with("richedit")) && style & (READ_ONLY | PASSWORD) == 0).then_some(control)
    }
}

#[path = "win/b2_edit.rs"]
mod b2_edit;
pub use b2_edit::{write_confirmed_edit, LiveField};

pub(crate) fn capture_field_identity(target: Spot) -> Option<super::FieldIdentity> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static QUERYING: AtomicBool = AtomicBool::new(false);
    if let Some(control) = text_box(&target) {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(control, Some(&mut process)) };
        if thread != 0 && process == target.process && target.process != 0
            && unsafe { windows::Win32::UI::WindowsAndMessaging::GetAncestor(control, windows::Win32::UI::WindowsAndMessaging::GA_ROOT) } == handle(target.window)
        {
            return Some(super::FieldIdentity::Native { spot: target, thread });
        }
        return None;
    }
    if target != spot() || QUERYING.swap(true, Ordering::SeqCst) { return None; }
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let spawn = std::thread::Builder::new().name("field-identity".into()).spawn(move || {
        struct Lease;
        impl Drop for Lease {
            fn drop(&mut self) { QUERYING.store(false, Ordering::SeqCst); }
        }
        let _lease = Lease;
        let result = automation_field_identity(target);
        let _ = send.send(result);
    });
    if spawn.is_err() { QUERYING.store(false, Ordering::SeqCst); return None; }
    receive.recv_timeout(std::time::Duration::from_millis(300)).ok().flatten()
}

fn automation_field_identity(target: Spot) -> Option<super::FieldIdentity> {
    use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype};
    use windows::Win32::UI::Accessibility::{IUIAutomationValuePattern, UIA_ValuePatternId};
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() { return None; }
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) { unsafe { windows::Win32::System::Com::CoUninitialize(); } }
        }
        let _apartment = Apartment;
        let automation = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let field = automation.GetFocusedElement().ok()?;
        let child_process = u32::try_from(field.CurrentProcessId().ok()?).ok()?;
        if (child_process != 0 && child_process != target.process)
            || field.CurrentControlType().ok()? != UIA_EditControlTypeId
            || field.CurrentIsPassword().ok()?.as_bool()
            || !field.CurrentIsEnabled().ok()?.as_bool()
            || !field.CurrentHasKeyboardFocus().ok()?.as_bool()
        { return None; }
        let value = field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?;
        if value.CurrentIsReadOnly().ok()?.as_bool() { return None; }
        let walker = automation.RawViewWalker().ok()?;
        let mut ancestor = field.clone();
        let mut bound = false;
        for _ in 0..32 {
            let native = ancestor.CurrentNativeWindowHandle().ok()?;
            if !native.0.is_null() {
                let reported_process = u32::try_from(ancestor.CurrentProcessId().ok()?).ok()?;
                let mut native_process = 0;
                let thread = GetWindowThreadProcessId(native, Some(&mut native_process));
                let root = windows::Win32::UI::WindowsAndMessaging::GetAncestor(native, windows::Win32::UI::WindowsAndMessaging::GA_ROOT);
                if thread != 0 && automation_owner_matches(target, child_process, reported_process, native_process, root.0 as isize) {
                    bound = true;
                    break;
                }
            }
            let parent = walker.GetParentElement(&ancestor).ok()?;
            if automation.CompareElements(&ancestor, &parent).ok()?.as_bool() { return None; }
            ancestor = parent;
        }
        if !bound { return None; }
        let array = field.GetRuntimeId().ok()?;
        if array.is_null() { return None; }
        struct Array(*mut windows::Win32::System::Com::SAFEARRAY);
        impl Drop for Array { fn drop(&mut self) { unsafe { let _ = SafeArrayDestroy(self.0); } } }
        let _array = Array(array);
        if SafeArrayGetDim(array) != 1 || SafeArrayGetElemsize(array) != 4
            || SafeArrayGetVartype(array).ok()? != windows::Win32::System::Variant::VT_I4
        { return None; }
        let first = SafeArrayGetLBound(array, 1).ok()?;
        let last = SafeArrayGetUBound(array, 1).ok()?;
        let count = last.checked_sub(first)?.checked_add(1)?;
        if !(1..=64).contains(&count) { return None; }
        let mut runtime = Vec::with_capacity(count as usize);
        for index in first..=last {
            let mut value = 0i32;
            SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast()).ok()?;
            runtime.push(value);
        }
        (spot() == target).then_some(super::FieldIdentity::Accessibility { process: target.process, runtime })
    }
}

fn automation_owner_matches(target: Spot, child_process: u32, ancestor_process: u32, native_process: u32, root: isize) -> bool {
    target.process != 0 && target.window != 0
        && (child_process == 0 || child_process == target.process)
        && (ancestor_process == 0 || ancestor_process == target.process)
        && native_process == target.process && root == target.window
}

#[path = "win/profile_presence.rs"]
mod profile_presence;
pub use profile_presence::tingzi_profile_at_focus;

/// None means no write was attempted. A failed dispatched write is never safe to retry.
pub fn write_to_text_box(spot: &Spot, text: &str) -> Option<crate::deliver::ConfirmedWrite> {
    let control = text_box(spot)?;
    Some(if replace_selection(control, &wide(text), SMTO_ABORTIFHUNG) {
        crate::deliver::ConfirmedWrite::Inserted
    } else { crate::deliver::ConfirmedWrite::Unknown })
}

fn replace_selection(
    control: HWND,
    text: &[u16],
    flags: windows::Win32::UI::WindowsAndMessaging::SEND_MESSAGE_TIMEOUT_FLAGS,
) -> bool {
    const REPLACE_SELECTION: u32 = 0x00C2;
    // SAFETY: the text is null-terminated and outlives the call; Windows copies it across processes
    // for this message. A message sent to one control cannot land in another application.
    let done = unsafe {
        SendMessageTimeoutW(control, REPLACE_SELECTION, WPARAM(1), LPARAM(text.as_ptr() as isize), flags, 1000, None)
    };
    done.0 != 0
}

/// The number `spot` gives this window when it is in front; 0 when there is none.
pub fn window_id(window: &tauri::WebviewWindow) -> isize {
    window.hwnd().map_or(0, |handle| handle.0 as isize)
}

/// Whether this very window, not another one of this program, has the keyboard.
pub fn in_front(window: &tauri::WebviewWindow) -> bool {
    let id = window_id(window);
    id != 0 && spot().window == id
}

/// Whether the keyboard can go back to this window: it is still the same one, on screen and not minimised.
/// A closed Start menu or search window still counts as visible to Windows but is cloaked, so nobody can see it.
/// The taskbar is only ever passed through, on the way to the tray menu or another program.
pub fn can_return(spot: &Spot) -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    let window = handle(spot.window);
    let mut process = 0u32;
    let mut cloaked = 0u32;
    let mut class = [0u16; 64];
    // SAFETY: any handle value is accepted, and the results go into our own buffers.
    let length = unsafe {
        if spot.window == 0 || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() { return false; }
        let asked = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), std::mem::size_of::<u32>() as u32);
        if asked.is_ok() && cloaked != 0 { return false; }
        GetWindowThreadProcessId(window, Some(&mut process));
        GetClassNameW(window, &mut class)
    };
    process == spot.process && !is_taskbar(&String::from_utf16_lossy(&class[..length.max(0) as usize]))
}

fn is_taskbar(class: &str) -> bool {
    ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland"].contains(&class)
}

/// Gives the keyboard to another window without waiting for it, so the window thread can call it.
pub fn hand_over(spot: &Spot) {
    // SAFETY: any handle value is accepted; failure only leaves focus where it is.
    unsafe {
        let _ = SetForegroundWindow(handle(spot.window));
    }
}

/// Hands the keyboard back to the window recording started from.
pub fn bring_forward(spot: &Spot) {
    hand_over(spot);
    std::thread::sleep(std::time::Duration::from_millis(80));
}

fn held(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads the current key state; no pointers involved.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

pub fn modifier_held() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(held)
}

/// Whether the main mouse button is down, as it is for the length of a drag.
pub fn mouse_held() -> bool {
    held(VK_LBUTTON)
}

fn key(code: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Presses Ctrl+V. False when the keys could not be sent.
pub fn press_paste() -> bool {
    press_with_control(VK_V)
}

/// Presses Ctrl+C, so the program in front copies what is selected. False when the keys could not be sent.
pub fn press_copy() -> bool {
    press_with_control(VK_C)
}

fn press_with_control(letter: VIRTUAL_KEY) -> bool {
    let strokes = [key(VK_CONTROL, false), key(letter, false), key(letter, true), key(VK_CONTROL, true)];
    // SAFETY: the slice and the element size describe the same array.
    let sent = unsafe { SendInput(&strokes, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == strokes.len()
}

/// Types `text` at the caret of the program in front, as key presses that carry the characters
/// themselves (Claudio posts `keyboardSetUnicodeString` events, 40 characters at a time). It goes
/// through neither the clipboard nor the input method. False when not every key could be sent.
///
/// Unlike Claudio's batches, each character is sent alone and the next waits until the program
/// has taken it (see `pressed`). Sent as one batch, " hello wrld" arrived in Windows 11 Notepad as
/// ten "d": once the program falls behind, every queued press of this kind reads as the latest
/// character. macOS hands such key events straight to the field; on Windows an input method in
/// Chinese mode can still take them (in Edge, Microsoft Zhuyin moved "。" before English words),
/// so the program's input method is switched to direct input while typing, then back.
pub fn type_text(text: &str) -> bool {
    with_input_method_closed(|| {
        let mut field = FieldReader::focused();
        text.chars().all(|character| {
            let mut units = [0u16; 2];
            // A character outside the basic plane is two units; they go together, high one first.
            let strokes: Vec<INPUT> = character
                .encode_utf16(&mut units)
                .iter()
                .flat_map(|&unit| {
                    [false, true].map(|up| INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VIRTUAL_KEY(0),
                                wScan: unit,
                                dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    })
                })
                .collect();
            pressed(&mut field, &strokes)
        })
    })
}

/// Sends one character's or one Backspace's key events and waits until the program has taken
/// them. When the field can be read, that means its text changed: in Windows 11 Notepad a round
/// trip through the window's message queue was not enough, and "hello" still arrived as "eello"
/// with no input method. Otherwise the program's queue is waited on and a few milliseconds more.
fn pressed(field: &mut Option<FieldReader>, strokes: &[INPUT]) -> bool {
    use std::time::{Duration, Instant};
    // Reading a long document for every key costs more as it grows; past this, stop reading.
    const SLOW_READ: Duration = Duration::from_millis(30);
    let read = |field: &FieldReader| {
        let started = Instant::now();
        let text = field.text();
        (text, started.elapsed() < SLOW_READ)
    };
    let before = field.as_ref().map(read);
    let sent = send_all(strokes);
    let mut waited = false;
    if let (Some(reader), Some((Some(before), true))) = (field.as_ref(), before) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(250) {
            std::thread::sleep(Duration::from_millis(1));
            let (now, quick) = read(reader);
            if !quick {
                break;
            }
            if now.is_some_and(|now| now != before) {
                waited = true;
                break;
            }
        }
    }
    if !waited {
        // The field is slow to read, cannot be read, or did not change (a length limit, or the
        // program rewrote it): the rest of this update waits on the program's queue instead, so
        // one stubborn field costs at most one long wait.
        *field = None;
        settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    sent
}

/// Runs `work` with the input method of the field in front closed (direct input), the way a user
/// switches it to English, and opens it again afterwards if it was open.
fn with_input_method_closed<T>(work: impl FnOnce() -> T) -> T {
    use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
    const WM_IME_CONTROL: u32 = 0x0283;
    const IMC_GETOPENSTATUS: usize = 0x0005;
    const IMC_SETOPENSTATUS: usize = 0x0006;
    const IMC_GETCONVERSIONMODE: usize = 0x0001;
    const IMC_SETCONVERSIONMODE: usize = 0x0002;
    let now = spot();
    let field = handle(if now.focus != 0 { now.focus } else { now.window });
    // SAFETY: the messages carry plain numbers; a window that is gone or hung only makes a call fail.
    let ime = unsafe { ImmGetDefaultIMEWnd(field) };
    let ask = |command: usize, value: isize| -> Option<usize> {
        let mut answer = 0usize;
        // SAFETY: as above.
        let done = unsafe {
            SendMessageTimeoutW(ime, WM_IME_CONTROL, WPARAM(command), LPARAM(value), SMTO_ABORTIFHUNG, 200, Some(&mut answer))
        };
        (done.0 != 0).then_some(answer)
    };
    let close = !ime.0.is_null() && ask(IMC_GETOPENSTATUS, 0).is_some_and(|open| open != 0);
    // Reopening brings Microsoft Zhuyin back in Chinese mode even when the user had it in English
    // mode, so the mode is noted first and put back after.
    let mode = if close { ask(IMC_GETCONVERSIONMODE, 0) } else { None };
    if close {
        let _ = ask(IMC_SETOPENSTATUS, 0);
        settle();
    }
    // Opened again however `work` ends, a panic included.
    struct Reopen<F: Fn()>(F);
    impl<F: Fn()> Drop for Reopen<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let _reopen = Reopen(|| {
        if close {
            settle();
            let _ = ask(IMC_SETOPENSTATUS, 1);
            if let Some(mode) = mode {
                let _ = ask(IMC_SETCONVERSIONMODE, mode as isize);
            }
        }
    });
    work()
}

/// Waits until the program in front has taken the keys sent so far: a moment for Windows to
/// deliver them, then two round trips through its message queue. The first can be answered just
/// before the program reads the key; the second only after it has handled it.
fn settle() {
    use windows::Win32::UI::WindowsAndMessaging::WM_NULL;
    std::thread::sleep(std::time::Duration::from_millis(1));
    // SAFETY: WM_NULL carries nothing; a window that is gone or hung only makes the call return early.
    unsafe {
        let window = GetForegroundWindow();
        for _ in 0..2 {
            let _ = SendMessageTimeoutW(window, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 100, None);
        }
    }
}

/// Presses Backspace `count` times, each one deleting the character before the caret.
pub fn press_backspaces(count: usize) -> bool {
    // One at a time, as characters are typed: Notepad dropped some of a batch of 19.
    let mut field = FieldReader::focused();
    (0..count).all(|_| pressed(&mut field, &[key(VK_BACK, false), key(VK_BACK, true)]))
}

/// Sends key events in batches of 40 key presses, as Claudio does, so no single call floods the queue.
fn send_all(strokes: &[INPUT]) -> bool {
    strokes.chunks(80).all(|batch| {
        // SAFETY: the slice and the element size describe the same array.
        let sent = unsafe { SendInput(batch, std::mem::size_of::<INPUT>() as i32) };
        sent as usize == batch.len()
    })
}

/// Claudio plays macOS "Tink" when recording starts and "Pop" when it stops. Windows has its own
/// pair for speech recognition turning on and off, which is used here. Plays without waiting.
pub fn play_cue(start: bool) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
    let folder = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let file = folder.join("Media").join(if start { "Speech On.wav" } else { "Speech Off.wav" });
    let path = HSTRING::from(file.as_os_str());
    // SAFETY: the path is a null-terminated string that outlives the call; PlaySound copies what it needs.
    unsafe {
        let _ = PlaySoundW(&path, windows::Win32::Foundation::HMODULE::default(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Browsers whose web text fields are not exposed as text controls, where Claudio assumes the
/// user is in one (its `isBrowserFrontmost`, here by Windows program name).
const BROWSERS: [&str; 9] =
    ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe", "zen.exe", "floorp.exe"];

/// Claudio `focusedElementIsEditable`, with UI Automation in place of the macOS accessibility API:
/// a text box or combo box (AXTextField, AXTextArea, AXSearchField, AXComboBox) or a document;
/// anything in a browser; otherwise a control whose value can be set, except the kinds Claudio
/// leaves out (scroll area, web area, group, button, list, image, unknown).
pub fn focused_field_editable() -> bool {
    use windows::Win32::UI::Accessibility::{
        IUIAutomationValuePattern, UIA_ButtonControlTypeId, UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId,
        UIA_DocumentControlTypeId, UIA_GroupControlTypeId, UIA_ImageControlTypeId, UIA_ListControlTypeId,
        UIA_PaneControlTypeId, UIA_ValuePatternId,
    };
    let browser = program(spot().process).is_some_and(|name| BROWSERS.contains(&name.to_ascii_lowercase().as_str()));
    // SAFETY: COM is initialised on this thread before use; every call returns an owned object or an error.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(automation) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return browser };
        let Ok(focused) = automation.GetFocusedElement() else { return browser };
        let Ok(kind) = focused.CurrentControlType() else { return browser };
        if [UIA_EditControlTypeId, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId].contains(&kind) {
            return true;
        }
        if browser {
            return true;
        }
        let settable = focused
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|value| value.CurrentIsReadOnly())
            .is_ok_and(|read_only| !read_only.as_bool());
        settable
            && ![
                UIA_PaneControlTypeId,
                UIA_GroupControlTypeId,
                UIA_ButtonControlTypeId,
                UIA_ListControlTypeId,
                UIA_ImageControlTypeId,
                UIA_CustomControlTypeId,
            ]
            .contains(&kind)
    }
}

/// The whole text of the focused field, for the real-machine check of live typing: its value, or
/// for a document its text. None when the field exposes neither.
pub fn focused_field_text() -> Option<String> {
    FieldReader::focused()?.text()
}

/// The focused control, read through UI Automation.
struct FieldReader(windows::Win32::UI::Accessibility::IUIAutomationElement);

impl FieldReader {
    fn focused() -> Option<Self> {
        // SAFETY: COM is initialised on this thread before use; every call returns an owned object or an error.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            automation.GetFocusedElement().ok().map(Self)
        }
    }

    /// Its value, or for a document its text.
    fn text(&self) -> Option<String> {
        use windows::Win32::UI::Accessibility::{
            IUIAutomationTextPattern, IUIAutomationValuePattern, UIA_TextPatternId, UIA_ValuePatternId,
        };
        // SAFETY: the element is a live COM object; every call returns an owned object or an error.
        unsafe {
            if let Ok(value) = self.0.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                if let Ok(text) = value.CurrentValue() {
                    return Some(text.to_string());
                }
            }
            let text = self.0.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
            Some(text.DocumentRange().ok()?.GetText(-1).ok()?.to_string())
        }
    }
}

type KeySeen = Box<dyn Fn(u16, bool) -> bool + Send + Sync>;
type AltTap = Box<dyn Fn() + Send + Sync>;
static KEYS_SEEN: std::sync::OnceLock<KeySeen> = std::sync::OnceLock::new();
static RIGHT_ALT_ACTION: std::sync::OnceLock<AltTap> = std::sync::OnceLock::new();
static RIGHT_ALT_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RIGHT_ALT: std::sync::Mutex<crate::record_gesture::RightAltTap<AltTarget>> =
    std::sync::Mutex::new(crate::record_gesture::RightAltTap::new());
static WATCH_RESULT: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();

/// Claudio still receives the original physical events and retains its provider gate.
pub fn watch_keys(seen: impl Fn(u16, bool) -> bool + Send + Sync + 'static) -> bool {
    let _ = KEYS_SEEN.set(Box::new(seen));
    watch_input().0
}

fn watch_input() -> (bool, bool) {
    use std::sync::atomic::Ordering::SeqCst;
    use windows::Win32::Foundation::{HINSTANCE, HMODULE};
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, SetWindowsHookExW, UnhookWindowsHookEx, MSG, WH_KEYBOARD_LL};
    *WATCH_RESULT.get_or_init(|| {
        let (sender, installed) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            // Both observers share the existing hook thread and its message pump.
            // 3 is EVENT_SYSTEM_FOREGROUND; out-of-context (0) callbacks run on this thread.
            unsafe {
                let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), HINSTANCE::default(), 0);
                let foreground = SetWinEventHook(3, 3, HMODULE::default(), Some(foreground_changed), 0, 0, 0);
                let focused = !foreground.0.is_null();
                if focused {
                    foreground_changed(foreground, 3, GetForegroundWindow(), 0, 0, 0, 0);
                }
                HOOKED.store(hook.is_ok(), SeqCst);
                let _ = sender.send((hook.is_ok(), focused));
                if hook.is_err() && !focused {
                    return;
                }
                let mut message = MSG::default();
                while GetMessageW(&mut message, HWND::default(), 0, 0).0 > 0 {}
                if let Ok(hook) = hook { let _ = UnhookWindowsHookEx(hook); }
                if focused { let _ = UnhookWinEvent(foreground); }
                HOOKED.store(false, SeqCst);
                FOREGROUND_GENERATION.store(0, SeqCst);
            }
        });
        installed.recv().unwrap_or((false, false))
    })
}

static HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FOREGROUND_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FOREGROUND_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

unsafe extern "system" fn foreground_changed(
    _: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32,
) {
    use std::sync::atomic::Ordering::SeqCst;
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if FOREGROUND_PID.swap(pid, SeqCst) != pid {
        FOREGROUND_GENERATION.fetch_add(1, SeqCst);
    }
}

pub fn watch_foreground() -> bool { watch_input().1 }

/// Zero indicates the observer has not proved continuity for the current foreground.
pub fn foreground_generation() -> u64 {
    use std::sync::atomic::Ordering::SeqCst;
    let gen = FOREGROUND_GENERATION.load(SeqCst);
    let mut pid = 0;
    // SAFETY: reads the foreground PID into our own stack slot.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); }
    if pid != 0 && pid == FOREGROUND_PID.load(SeqCst) && gen == FOREGROUND_GENERATION.load(SeqCst) { gen } else { 0 }
}

pub fn keys_watched() -> bool { HOOKED.load(std::sync::atomic::Ordering::SeqCst) }

/// The callback must only enqueue a UI-thread action. No Windows input is swallowed or injected.
pub fn set_right_alt_tap(enabled: bool, on_tap: impl Fn() + Send + Sync + 'static) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    RIGHT_ALT_ON.store(false, SeqCst);
    *RIGHT_ALT.lock().unwrap_or_else(|p| p.into_inner()) = crate::record_gesture::RightAltTap::new();
    if !enabled { return true; }
    let _ = RIGHT_ALT_ACTION.set(Box::new(on_tap));
    let (keys, foreground) = watch_input();
    let ready = keys && foreground && keys_watched();
    RIGHT_ALT_ON.store(ready, SeqCst);
    ready
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AltTarget {
    window: isize,
    focus: isize,
    layout: usize,
    visit: u64,
}

fn alt_target(check_other_keys: bool) -> Option<AltTarget> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    // Read the input layout of the destination, not the hook thread. An unknown/IME/substituted HKL
    // is not proof that the key is not AltGr; only the exact built-in US layout is accepted.
    unsafe {
        let window = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(window, None);
        if thread == 0 { return None; }
        let layout = GetKeyboardLayout(thread).0 as usize;
        if layout != 0x0409_0409 { return None; }
        let mut info = GUITHREADINFO { cbSize: core::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndFocus.0.is_null() || info.flags.0 & 0x1e != 0 {
            return None;
        }
        // Check async state only for OTHER keys at the initial down edge. In the low-level hook
        // the state of the key on this event has not been updated yet.
        if check_other_keys && (1..=254).any(|key| key != i32::from(crate::record_gesture::RIGHT_ALT)
            && key != 0x12 && GetAsyncKeyState(key) < 0) {
            return None;
        }
        let visit = foreground_generation();
        (visit != 0).then_some(AltTarget { window: window.0 as isize, focus: info.hwndFocus.0 as isize, layout, visit })
    }
}

/// Recheck in the UI-thread action, not the global hook. A menu, unknown field, or
/// password must not arm recording. The original provider's browser fallback is not used.
pub fn right_alt_target_ready() -> bool {
    use windows::Win32::System::Com::CoUninitialize;
    use windows::Win32::UI::Accessibility::{IUIAutomationValuePattern, UIA_ValuePatternId};
    let enabled = || RIGHT_ALT_ON.load(std::sync::atomic::Ordering::SeqCst);
    if !enabled() { return false; }
    let Some(origin) = alt_target(false) else { return false };
    let destination = spot();
    if destination.process == 0 || destination.window != origin.window || destination.focus != origin.focus {
        return false;
    }
    // SAFETY: only calls read-only UIA properties for the focus that Windows reports. Balance
    // our own initialization, including S_FALSE, but not a pre-existing different apartment.
    let writable = unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let confirmed = (|| {
            let automation = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let field = automation.GetFocusedElement().ok()?;
            let safe = field.CurrentProcessId().ok()? == destination.process as i32
                && field.CurrentHasKeyboardFocus().ok()?.as_bool()
                && field.CurrentIsEnabled().ok()?.as_bool()
                && !field.CurrentIsPassword().ok()?.as_bool();
            if !safe { return Some(false); }
            // Multiline native edit controls sometimes have no ValuePattern, so use the existing
            // type/style test for them only, after UIA independently verified the password flag.
            Some(text_box(&destination).is_some() ||
                field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|value| value.CurrentIsReadOnly())
                    .is_ok_and(|read_only| !read_only.as_bool()))
        })().unwrap_or(false);
        if com.is_ok() { CoUninitialize(); }
        confirmed
    };
    writable && enabled() && alt_target(false) == Some(origin)
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> windows::Win32::Foundation::LRESULT {
    use std::sync::atomic::Ordering::SeqCst;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED,
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    if code == HC_ACTION as i32 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let message = wparam.0 as u32;
        let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let up = message == WM_KEYUP || message == WM_SYSKEYUP;
        let physical = info.flags.0 & LLKHF_INJECTED.0 == 0;
        if down || up {
            // One dispatcher, independent subscriptions. A legacy action that deliberately
            // consumes the event must not also arm the public right-Alt observer.
            let private = physical && KEYS_SEEN.get().is_some_and(|seen| seen(info.vkCode as u16, down));
            if RIGHT_ALT_ON.load(SeqCst) {
                let key = crate::record_gesture::windows_alt_key(
                    u16::try_from(info.vkCode).unwrap_or(0), info.scanCode, info.flags.0 & LLKHF_EXTENDED.0 != 0,
                );
                let target = if key == crate::record_gesture::RIGHT_ALT && physical && !private { alt_target(down) } else { None };
                let tapped = RIGHT_ALT.lock().unwrap_or_else(|p| p.into_inner())
                    .observe(key, down, physical && !private, target, std::time::Instant::now());
                if tapped {
                    if let Some(callback) = RIGHT_ALT_ACTION.get() { callback(); }
                }
            }
            if private { return windows::Win32::Foundation::LRESULT(1); }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// A number that changes whenever any program writes to the clipboard.
pub fn clipboard_serial() -> u64 {
    // SAFETY: takes no arguments and only reads a counter.
    u64::from(unsafe { GetClipboardSequenceNumber() })
}

// ---- Programs

/// The file name of the program a process runs, such as Code.exe. None when Windows will not say.
pub fn program(process: u32) -> Option<String> {
    if process == 0 {
        return None;
    }
    let mut name = vec![0u16; 1024];
    let mut length = name.len() as u32;
    // SAFETY: the buffer and its length travel together; the handle is closed before returning.
    let found = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let found = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        found
    };
    found.ok()?;
    let path = PathBuf::from(String::from_utf16_lossy(&name[..length as usize]));
    path.file_name().map(|file| file.to_string_lossy().into_owned())
}

unsafe extern "system" fn note_window(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` is the vector `processes_on_screen` passed in, alive for the whole enumeration.
    let processes = &mut *(found.0 as *mut Vec<u32>);
    if IsWindowVisible(window).as_bool() {
        let mut process = 0u32;
        GetWindowThreadProcessId(window, Some(&mut process));
        if process != 0 && !processes.contains(&process) {
            processes.push(process);
        }
    }
    TRUE
}

/// The processes that have a window on screen now.
pub fn processes_on_screen() -> Vec<u32> {
    let mut processes: Vec<u32> = Vec::new();
    // SAFETY: the callback only reads window state and writes to the vector, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(note_window), LPARAM(&mut processes as *mut Vec<u32> as isize));
    }
    processes
}

const CODEX_PACKAGE: &str = "OpenAI.Codex_2p2nqsd0c76g0";

/// The version of the Codex desktop app installed for this user, as Codex writes it; the newest
/// when there is more than one. None when it is not installed.
pub fn codex_version() -> Option<String> {
    let family = wide(CODEX_PACKAGE);
    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: the first call only asks for sizes; the second is given buffers of exactly those sizes,
    // and the names it points to live in `text`, which outlives their use.
    let names: Vec<String> = unsafe {
        let _ = GetPackagesByPackageFamily(PCWSTR(family.as_ptr()), &mut count, None, &mut length, PWSTR::null());
        if count == 0 || length == 0 {
            return None;
        }
        let mut found = vec![PWSTR::null(); count as usize];
        let mut text = vec![0u16; length as usize];
        if GetPackagesByPackageFamily(PCWSTR(family.as_ptr()), &mut count, Some(found.as_mut_ptr()), &mut length, PWSTR(text.as_mut_ptr())) != ERROR_SUCCESS {
            return None;
        }
        found.iter().take(count as usize).filter(|name| !name.is_null()).filter_map(|name| name.to_string().ok()).collect()
    };
    names.iter().filter_map(|name| crate::codex::package_version(name)).max().map(crate::codex::version_text)
}

/// Whether `process` is the Codex desktop app, by the package Windows installed it from.
fn is_codex(process: u32) -> bool {
    // SAFETY: the handle is closed before returning and the buffer length is passed with the buffer.
    unsafe {
        let Ok(opened) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else { return false };
        let mut name = [0u16; 128];
        let mut length = name.len() as u32;
        let found = GetPackageFamilyName(opened, &mut length, PWSTR(name.as_mut_ptr())) == ERROR_SUCCESS;
        let _ = CloseHandle(opened);
        let end = name.iter().position(|&unit| unit == 0).unwrap_or(0);
        found && String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case(CODEX_PACKAGE)
    }
}

/// Whether the keyboard is in Codex's message box rather than, say, its search field.
pub fn in_codex_message_box(process: u32) -> bool {
    if !is_codex(process) {
        return false;
    }
    // SAFETY: COM is initialised on this thread before use; every call returns an owned object or an error.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(automation) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return false };
        let Ok(focused) = automation.GetFocusedElement() else { return false };
        let editable = focused.CurrentControlType().is_ok_and(|kind| kind == UIA_EditControlTypeId)
            && focused.CurrentIsEnabled().is_ok_and(|enabled| enabled.as_bool())
            && focused.CurrentIsPassword().is_ok_and(|password| !password.as_bool());
        let class = focused.CurrentClassName().map(|name| name.to_string()).unwrap_or_default();
        let id = focused.CurrentAutomationId().map(|name| name.to_string()).unwrap_or_default();
        editable && crate::codex::is_composer(&class, &id)
    }
}

/// The Windows edition and release as people know it, such as `Windows 11 24H2（組建 26100）`.
pub fn system_version() -> String {
    let key = RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let read = |name: &str| key.as_ref().ok().and_then(|key| key.get_value::<String, _>(name).ok()).unwrap_or_default();
    let build = read("CurrentBuild");
    // Windows 11 still calls itself Windows 10 in ProductName; its builds start at 22000.
    let name = if build.parse::<u32>().is_ok_and(|number| number >= 22000) { "Windows 11" } else { "Windows 10" };
    let release = read("DisplayVersion");
    match (release.is_empty(), build.is_empty()) {
        (_, true) => "Windows".into(),
        (true, false) => format!("{name}（組建 {build}）"),
        (false, false) => format!("{name} {release}（組建 {build}）"),
    }
}

// ---- Dialogs

/// The product's name on this system, for window titles and dialogs.
pub const TITLE: &str = "聽字・注音與語音輸入法";

fn filter(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Wav => ("WAV 音檔\0*.wav\0", "wav"),
        Kind::Text => ("文字檔 (*.txt)\0*.txt\0所有檔案 (*.*)\0*.*\0", "txt"),
        Kind::Table => ("Tab 分隔文字 (*.tsv)\0*.tsv\0所有檔案 (*.*)\0*.*\0", "tsv"),
    }
}

/// Lets the user pick a file to open, or name one to save when `save_as` is given.
/// `owner` is the window the dialog belongs to, or 0. Blocks until it closes; call it off the UI thread.
pub fn pick(owner: isize, kind: Kind, save_as: Option<&str>) -> Option<PathBuf> {
    let (filter, extension) = filter(kind);
    let (filter, extension) = (wide(filter), wide(extension));
    let mut chosen = vec![0u16; 32768];
    if let Some(name) = save_as {
        let name: Vec<u16> = name.encode_utf16().collect();
        chosen[..name.len()].copy_from_slice(&name);
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: handle(owner),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(chosen.as_mut_ptr()),
        nMaxFile: chosen.len() as u32,
        lpstrDefExt: PCWSTR(extension.as_ptr()),
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | if save_as.is_some() { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    // SAFETY: every pointer in the struct refers to a buffer that outlives the call.
    let picked = unsafe { if save_as.is_some() { GetSaveFileNameW(&mut dialog) } else { GetOpenFileNameW(&mut dialog) } };
    if !picked.as_bool() {
        return None;
    }
    let end = chosen.iter().position(|&unit| unit == 0)?;
    Some(PathBuf::from(String::from_utf16_lossy(&chosen[..end])))
}

/// Asks a yes-or-no question; Cancel is the default so Enter never confirms by accident.
pub fn confirm(owner: isize, question: &str) -> bool {
    let (text, title) = (wide(question), wide(TITLE));
    // SAFETY: both strings are null-terminated and outlive the call.
    let answer = unsafe {
        MessageBoxW(handle(owner), PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST)
    };
    answer == IDOK
}

/// Opens a folder, a web address or a Windows settings page with whatever Windows uses for it.
pub fn open(target: &str) -> bool {
    let (verb, target) = (wide("open"), wide(target));
    // SAFETY: both strings are null-terminated and outlive the call.
    let result = unsafe { ShellExecuteW(HWND::default(), PCWSTR(verb.as_ptr()), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    result.0 as usize > 32
}

/// The window a dialog should belong to, as a plain number; 0 when there is none.
pub fn owner(window: Option<tauri::WebviewWindow>) -> isize {
    window.and_then(|window| window.hwnd().ok()).map_or(0, |handle| handle.0 as isize)
}

/// Restore only our hidden/minimized capsule at its existing location without taking focus.
pub fn reveal(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else { return };
    reveal_capsule(handle(hwnd.0 as isize));
}

fn reveal_capsule(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_SHOWNOACTIVATE};
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

/// Native reveal does not update the framework's visibility cache. A subsequent
/// hide can therefore leave the transparent capsule visible to Windows.
pub fn conceal(window: &tauri::WebviewWindow) {
    let _ = window.hide();
    if let Ok(hwnd) = window.hwnd() {
        finish_hiding_capsule(handle(hwnd.0 as isize));
    }
}

fn finish_hiding_capsule(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_HIDEWINDOW, SWP_NOZORDER};
    // SAFETY: this is our capsule. Hide it in place, without activating another
    // window or queuing a delayed hide that could race the next recording.
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let flags = SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(hwnd, HWND::default(), 0, 0, 0, 0, flags);
        }
    }
}

/// Puts the window back above ordinary windows when something has taken that away, and says whether it had to.
/// The window is created always on top, but other programs, such as window managers, can clear the flag,
/// and asking Tauri again does nothing because it still believes the flag is set.
pub fn keep_on_top(window: &tauri::WebviewWindow) -> bool {
    let Ok(hwnd) = window.hwnd() else { return false };
    let hwnd = handle(hwnd.0 as isize);
    // SAFETY: the handle belongs to a window of this program; both calls only read or reorder it.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return false;
        }
        // Asynchronous, so a busy window thread never holds up the caller.
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS).is_ok()
    }
}

/// Moves and resizes the window in one step, in physical pixels, so no frame shows one without the other.
/// The caller falls back to two steps when this returns false.
pub fn set_frame(window: &tauri::WebviewWindow, at: (i32, i32), size: (i32, i32)) -> bool {
    let Ok(hwnd) = window.hwnd() else { return false };
    let hwnd = handle(hwnd.0 as isize);
    // SAFETY: the handle belongs to a window of this program; the call only moves and resizes it.
    unsafe { SetWindowPos(hwnd, HWND_TOPMOST, at.0, at.1, size.0, size.1, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER).is_ok() }
}

// ---- One running copy

fn local(name: &str) -> Vec<u16> {
    wide(&format!("Local\\{name}"))
}

/// Claims the single-instance name. False means another copy is already running.
pub fn first_instance(name: &str) -> std::io::Result<bool> {
    let name = local(name);
    // SAFETY: the name is null-terminated; the handle is kept for the life of the process on purpose.
    unsafe {
        let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr())).map_err(std::io::Error::other)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            Ok(false)
        } else {
            Ok(true)
        }
    }
}

/// Raises a named signal in the copy that is already running. False when it could not be reached.
pub fn signal(name: &str) -> bool {
    let name = local(name);
    // SAFETY: OpenEventW returns an owned handle. Keep it alive through SetEvent,
    // and close it on either success or failure.
    unsafe {
        let Ok(raw) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) else { return false };
        let event = OwnedHandle::from_raw_handle(raw.0);
        SetEvent(HANDLE(event.as_raw_handle())).is_ok()
    }
}

/// Holds a named marker while a recording or recognition runs, so the installer can wait for it
/// instead of stopping a dictation midway. Only its presence matters; it carries nothing.
pub fn set_busy_marker(name: &str, busy: bool) {
    static MARKER: std::sync::Mutex<Option<OwnedHandle>> = std::sync::Mutex::new(None);
    let mut held = MARKER.lock().unwrap_or_else(|e| e.into_inner());
    if !busy {
        held.take();
        return;
    }
    if held.is_some() {
        return;
    }
    let name = local(name);
    // SAFETY: the name is null-terminated. A successful create hands us one owned reference,
    // closed when the marker is dropped or the process ends.
    if let Ok(raw) = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) } {
        *held = Some(unsafe { OwnedHandle::from_raw_handle(raw.0) });
    }
}

/// Listens for the named signals for the life of the app, and calls `raised` with a signal's place in `names`.
pub fn listen(names: Vec<String>, raised: impl Fn(usize) + Send + 'static) -> bool {
    let mut owners = Vec::with_capacity(names.len());
    for name in &names {
        let name = local(name);
        // SAFETY: the name is null-terminated. Each successful create hands us
        // one owned reference, even if the named event already existed.
        let event = unsafe {
            let Ok(raw) = CreateEventW(None, false, false, PCWSTR(name.as_ptr())) else { return false };
            OwnedHandle::from_raw_handle(raw.0)
        };
        owners.push(event);
    }
    std::thread::Builder::new().spawn(move || {
        let events: Vec<HANDLE> = owners.iter().map(|event| HANDLE(event.as_raw_handle())).collect();
        loop {
            // SAFETY: owners is held by this thread until it exits, including wait failures.
            let woken = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
            let index = woken.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if index >= events.len() {
                return;
            }
            raised(index);
        }
    }).is_ok()
}

// ---- The service key

/// Where the key called `name` is kept in Credential Manager, such as `Tingzi/RecognitionServiceKey`.
fn secret_target(name: &str) -> String {
    format!("Tingzi/{name}")
}

pub fn secret_read(name: &str) -> Option<String> {
    let target = HSTRING::from(secret_target(name));
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: CredReadW fills `found` with a buffer Windows owns, which is read and then freed with CredFree.
    unsafe {
        CredReadW(&target, CRED_TYPE_GENERIC, 0, &mut found).ok()?;
        let blob = std::slice::from_raw_parts((*found).CredentialBlob, (*found).CredentialBlobSize as usize).to_vec();
        CredFree(found as *const _);
        String::from_utf8(blob).ok().filter(|key| !key.is_empty())
    }
}

/// Stores `key` under `name` for this Windows user, replacing any earlier one.
pub fn secret_store(name: &str, key: &str) -> bool {
    let mut target = wide(&secret_target(name));
    let mut blob = key.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: every pointer in `credential` points into buffers that live until the call returns.
    unsafe { CredWriteW(&credential, 0) }.is_ok()
}

pub fn secret_clear(name: &str) {
    // SAFETY: the target name is a valid string for the length of the call.
    let _ = unsafe { CredDeleteW(&HSTRING::from(secret_target(name)), CRED_TYPE_GENERIC, 0) };
}

// ---- Claude Code's own sign-in

/// Where Claude Code writes its sign-in on this system: the file named by the official client's
/// settings directory, or `CLAUDE_CONFIG_DIR` when the user gave Claude Code another one.
fn claude_login_path(config_dir: Option<&std::ffi::OsStr>, profile: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let dir = match config_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(profile?).join(".claude"),
    };
    Some(dir.join(".credentials.json"))
}

/// The stored sign-in of Claude Code: the bytes when a store was read, `None` when this computer
/// has none, an error when one is there but cannot be used. Read-only: this app never writes,
/// renews or clears it, and the bytes are never logged or sent anywhere but the service.
pub fn claude_code_login() -> std::io::Result<Option<Vec<u8>>> {
    let profile = std::env::var_os("USERPROFILE");
    let config = std::env::var_os("CLAUDE_CONFIG_DIR");
    let path = claude_login_path(config.as_deref(), profile.as_deref())
        .ok_or_else(super::login_file::unreadable)?;
    super::login_file::read(&path)
}

#[cfg(test)]
mod claude_login_path_tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn the_sign_in_file_follows_the_configured_directory() {
        let profile = OsStr::new(r"C:\Users\someone");
        let named = claude_login_path(Some(OsStr::new(r"D:\claude-work")), Some(profile)).unwrap();
        assert_eq!(named, PathBuf::from(r"D:\claude-work").join(".credentials.json"));
        let default = claude_login_path(None, Some(profile)).unwrap();
        assert_eq!(default, PathBuf::from(r"C:\Users\someone\.claude").join(".credentials.json"));
        assert_eq!(
            claude_login_path(Some(OsStr::new("")), Some(profile)).unwrap(),
            default,
            "an empty CLAUDE_CONFIG_DIR is not a directory"
        );
        assert_eq!(claude_login_path(None, None), None);
    }
}

// ---- Choices kept by the system

const ENGINE_KEY: &str = r"Software\Tingzi\Engine";
const LOOK_KEY: &str = r"Software\Tingzi\Appearance";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The Zhuyin text service's choices, which it reads from the registry when an application loads it:
/// keyboard layout, staged segmentation, candidate size, composition line size and status hint. None for one not set.
pub fn zhuyin_choices() -> [Option<u32>; 5] {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let number = |key: &str, name: &str| user.open_subkey(key).and_then(|key| key.get_value::<u32, _>(name)).ok();
    // 0.11.0 showed the status bar without saving a choice; the text service treats a bar the user has
    // moved as chosen, so the settings window shows the same (see windows/mode_button.h).
    let status_hint = number(ENGINE_KEY, "StatusBar").or_else(|| number(ENGINE_KEY, "StatusBarX").map(|_| 1));
    [
        number(ENGINE_KEY, "KeyboardLayout"),
        number(ENGINE_KEY, "StagedSegmentation"),
        number(LOOK_KEY, "CandidateDIP"),
        number(LOOK_KEY, "CompositionDIP"),
        status_hint,
    ]
}

/// `status_hint` None keeps the stored hint: the taskbar indicator may have changed it since the settings window read it.
pub fn store_zhuyin_choices(layout: u32, staged: u32, candidate_size: u32, line_size: u32, status_hint: Option<u32>) -> std::io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let (engine, _) = user.create_subkey(ENGINE_KEY)?;
    engine.set_value("KeyboardLayout", &layout)?;
    engine.set_value("StagedSegmentation", &staged)?;
    if let Some(status_hint) = status_hint {
        engine.set_value("StatusBar", &status_hint)?;
    }
    let (look, _) = user.create_subkey(LOOK_KEY)?;
    look.set_value("CandidateDIP", &candidate_size)?;
    look.set_value("CompositionDIP", &line_size)
}

/// Per-process TSF locks share the existing per-user engine key, with no file or schema migration.
pub fn set_english_lock_programs(programs: &[String]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use winreg::enums::REG_MULTI_SZ;
    use winreg::RegValue;
    let valid = |s: &str| {
        s.is_ascii() && (5..=96).contains(&s.len()) && s.to_ascii_lowercase().ends_with(".exe") &&
        s.as_bytes()[0].is_ascii_alphanumeric() &&
        s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b' ' | b'-'))
    };
    if programs.len() > 32 || !programs.iter().all(|s| valid(s)) {
        return Err(Error::new(ErrorKind::InvalidInput, "expected at most 32 executable basenames"));
    }
    let mut names: Vec<_> = programs.iter().map(|s| s.to_ascii_lowercase()).collect();
    names.sort_unstable();
    names.dedup();
    let bytes: Vec<u8> = if names.is_empty() { vec![0; 4] } else {
        names.iter().flat_map(|s| s.encode_utf16().chain(std::iter::once(0)))
            .chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
    };
    RegKey::predef(HKEY_CURRENT_USER).create_subkey(ENGINE_KEY)?.0
        .set_raw_value("EnglishLockPrograms", &RegValue { bytes: bytes.into(), vtype: REG_MULTI_SZ })
}

/// Tells the text service the choices it shares with the voice window: it converts committed Zhuyin
/// text, and draws its windows, by the same ones. Its status bar changes the script too, so a stored one
/// is replaced only when the user has just `chosen` it in the settings window.
pub fn share_with_text_service(simplified: bool, chosen: bool, appearance: u32) -> std::io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if chosen || shared_script().is_none() {
        user.create_subkey(ENGINE_KEY)?.0.set_value("SimplifiedOutput", &u32::from(simplified))?;
    }
    user.create_subkey(LOOK_KEY)?.0.set_value("Theme", &appearance)
}

/// Whether the text service writes Simplified characters, read the way it reads it; None when never stored.
pub fn shared_script() -> Option<bool> {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(ENGINE_KEY)
        .and_then(|key| key.get_value::<u32, _>("SimplifiedOutput")).ok().map(|value| value == 1)
}

/// `simplified` None was not sent by the settings window, so it is not compared.
pub fn shared_choices_match(simplified: Option<bool>, appearance: u32) -> bool {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    simplified.is_none_or(|script| shared_script() == Some(script))
        && user.open_subkey(LOOK_KEY).and_then(|key| key.get_value::<u32, _>("Theme")).ok() == Some(appearance)
}

pub fn login_state() -> std::io::Result<bool> {
    match RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).and_then(|run| run.get_value::<String, _>("Tingzi")) {
        Ok(value) => {
            let exe = std::env::current_exe()?;
            let value = value.trim();
            let target = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(value);
            if Path::new(target) == exe || installed_launcher().is_some_and(|path| Path::new(target) == path) {
                Ok(true)
            } else {
                Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "login entry target differs"))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn matches_registered_float(image: &Path, dll: &Path) -> bool {
    if dll.file_name().and_then(|part| part.to_str()).is_none_or(|part| !part.eq_ignore_ascii_case("TingziTextService64.dll")) {
        return false;
    }
    let Some(parent) = dll.parent() else { return false };
    let expected = parent.join("TingziFloat").join("TingziFloat.exe");
    // Missing/malformed registration, or two unverifiable paths, must never authorize a write.
    let (Ok(current), Ok(registered)) = (image.canonicalize(), expected.canonicalize()) else { return false };
    current == registered
}

/// The same machine-wide x64 registration used by the installer, not a guessed preview path.
pub fn is_registered_float() -> bool {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    const SERVICE: &str = r"SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\InprocServer32";
    let dll = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(SERVICE, KEY_READ | KEY_WOW64_64KEY)
        .and_then(|key| key.get_value::<String, _>(""));
    matches!((std::env::current_exe(), dll), (Ok(image), Ok(dll)) if matches_registered_float(&image, Path::new(&dll)))
}

/// Login commands always target the fixed product launcher. The x64 registration
/// is authoritative, but a non-installed build must never change this command.
fn installed_launcher() -> Option<PathBuf> {
    if !is_registered_float() { return None; }
    let image = std::env::current_exe().ok()?;
    let root = PathBuf::from(std::env::var_os("ProgramFiles")?).join("Tingzi");
    let cohort = image.parent()?.parent()?;
    if cohort != root && cohort.parent()? != root { return None; }
    let launcher = root.join("TingziLauncher.exe");
    launcher.is_file().then_some(launcher)
}

pub fn starts_at_login() -> bool {
    // Keep the upgrade behavior: an older application's entry still counts as present.
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).and_then(|run| run.get_value::<String, _>("Tingzi")).is_ok()
}

pub fn set_login_start(enabled: bool) -> std::io::Result<()> {
    let (run, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    if enabled {
        let program = installed_launcher()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "installed launcher not found"))?;
        run.set_value("Tingzi", &format!("\"{}\"", program.display()))
    } else {
        run.delete_value("Tingzi").or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
    }
}

/// The Windows accent colour as red, green and blue.
pub fn accent() -> Option<(u32, u32, u32)> {
    let stored: u32 = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Microsoft\Windows\DWM").ok()?.get_value("AccentColor").ok()?;
    // Windows stores the colour as alpha, blue, green, red.
    Some((stored & 0xff, (stored >> 8) & 0xff, (stored >> 16) & 0xff))
}

/// The proxy set in Windows' proxy settings for HTTPS traffic to `host`.
pub fn system_proxy(host: &str) -> Option<String> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let settings = user.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings").ok()?;
    let enabled: u32 = settings.get_value("ProxyEnable").ok()?;
    let server: String = settings.get_value("ProxyServer").ok()?;
    let bypass: String = settings.get_value("ProxyOverride").unwrap_or_default();
    crate::recognise::https_proxy(enabled != 0, &server, &bypass, host)
}

// ---- Folders and programs

/// The user's settings, words and window position.
pub fn data() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Tingzi")
}

/// The user's home folder.
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
}

/// The installed folder that holds the word list and the Zhuyin tools.
/// The app sits one level below it when installed; a development build uses the newest installed version.
pub fn install() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf()));
    if let Some(folder) = beside.filter(|folder| folder.join("phrases.txt").is_file()) {
        return Some(folder);
    }
    let programs = PathBuf::from(std::env::var_os("ProgramFiles")?).join("Tingzi");
    newest_version_folder(&programs)
}

/// The newest version folder under `programs`, compared by number so `v0.10.0` outranks `v0.9.0`.
/// Folders without a `v<num>.<num>...` name, such as a development build's, are not versions.
fn newest_version_folder(programs: &std::path::Path) -> Option<PathBuf> {
    let mut versions: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(programs)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let numbers: Option<Vec<u32>> = name.strip_prefix('v')?.split('.').map(|part| part.parse().ok()).collect();
            Some((numbers?, entry.path()))
        })
        .collect();
    versions.sort();
    versions.pop().map(|(_, folder)| folder)
}

/// The Whisper program inside one of the local recogniser's folders. With `gpu`, only the build that
/// uses an NVIDIA card; without, the plain build the app downloaded or the one set up by hand.
pub fn whisper_program(root: &Path, gpu: bool) -> Option<PathBuf> {
    let folders: &[&str] = if gpu { &["engine-gpu"] } else { &["engine-cpu", "whisper-v1.9.2"] };
    folders.iter().map(|folder| root.join(folder).join("Release").join("whisper-cli.exe")).find(|program| program.is_file())
}

/// The Visual C++ runtime that whisper.cpp's Windows builds need but do not include. The voice window carries it.
const WHISPER_RUNTIME: [&str; 4] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "vcomp140.dll"];

/// Puts the runtime the voice window carries into `folder`, beside the Whisper program, where Windows looks
/// before the system folder. The program then runs on a computer without the Visual C++ Redistributable,
/// or with an older one.
pub fn whisper_runtime(folder: &Path) {
    if let Some(carried) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf())) {
        copy_runtime(&carried, folder);
    }
}

/// Copies the runtime from `carried` into `folder`. A file already there with the same size is left alone.
pub fn copy_runtime(carried: &Path, folder: &Path) {
    for name in WHISPER_RUNTIME {
        let (from, to) = (carried.join(name), folder.join(name));
        let Ok(size) = std::fs::metadata(&from).map(|meta| meta.len()) else { continue };
        if std::fs::metadata(&to).map(|meta| meta.len()).ok() != Some(size) {
            let _ = std::fs::copy(&from, &to);
        }
    }
}

fn system_file(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join(name)
}

/// Whether this computer has an NVIDIA driver, which the downloadable graphics card build needs.
pub fn gpu_driver() -> bool {
    system_file("nvcuda.dll").is_file()
}

/// The archive tool that ships with Windows; it reads zip files.
pub fn tar() -> PathBuf {
    system_file("tar.exe")
}

/// Keep our whisper-cli and its descendants in an unnamed, non-inherited
/// job object: even a forced stop of the owning app closes its last handle.
/// On hosts which prohibit nested jobs the direct Child remains supervised.
pub fn whisper_lifetime(child: &std::process::Child) -> Option<std::os::windows::io::OwnedHandle> {
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // SAFETY: ownership of the newly created handle is transferred exactly once;
    // the PROCESS handle is only borrowed while child is alive.
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let owner = OwnedHandle::from_raw_handle(job.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(),
            std::mem::size_of_val(&limits) as u32).ok()?;
        AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())).ok()?;
        Some(owner)
    }
}

/// Keeps a console program from flashing a window of its own.
pub fn quiet(command: &mut Command) -> &mut Command {
    const NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(NO_WINDOW)
}

/// Nothing to prepare on Windows.
pub fn prepare(_app: &mut tauri::App) {}

/// The Zhuyin input method's learning file, which the voice window shares with it; its tables are
/// described in `docs/specs/learning-data.md`. Windows' own SQLite is used, as the input method does.
mod learning {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};

    #[link(name = "winsqlite3", kind = "raw-dylib")]
    extern "system" {
        fn sqlite3_open_v2(name: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
        fn sqlite3_exec(db: *mut c_void, sql: *const c_char, callback: *const c_void, argument: *mut c_void, error: *mut *mut c_char) -> c_int;
        fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, bytes: c_int, statement: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
        fn sqlite3_bind_text(statement: *mut c_void, index: c_int, text: *const c_char, bytes: c_int, destructor: isize) -> c_int;
        fn sqlite3_bind_int64(statement: *mut c_void, index: c_int, value: i64) -> c_int;
        fn sqlite3_step(statement: *mut c_void) -> c_int;
        fn sqlite3_column_int64(statement: *mut c_void, column: c_int) -> i64;
        fn sqlite3_column_text(statement: *mut c_void, column: c_int) -> *const c_char;
        fn sqlite3_finalize(statement: *mut c_void) -> c_int;
    }

    const OK: c_int = 0;
    const ROW: c_int = 100;
    const DONE: c_int = 101;
    const OPEN_READWRITE: c_int = 0x2;
    /// SQLite copies the text before the call returns.
    const TRANSIENT: isize = -1;

    pub enum Value<'a> {
        Number(i64),
        Text(&'a str),
    }

    pub struct Db(*mut c_void);

    impl Db {
        /// Opens the file only when the input method has made it; the voice window never creates it.
        pub fn open() -> Option<Db> {
            let file = super::data().join("preferences.sqlite3");
            if !file.is_file() {
                return None;
            }
            let name = CString::new(file.to_str()?).ok()?;
            let mut db = std::ptr::null_mut();
            let opened = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, OPEN_READWRITE, std::ptr::null()) };
            let db = Db(db);
            if opened != OK {
                return None;
            }
            unsafe { sqlite3_busy_timeout(db.0, 350) };
            Some(db)
        }

        pub fn exec(&self, sql: &str) -> bool {
            let Ok(sql) = CString::new(sql) else { return false };
            unsafe { sqlite3_exec(self.0, sql.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()) == OK }
        }

        /// Runs one statement, handing each row's columns to `row`. False when it failed.
        pub fn query(&self, sql: &str, values: &[Value], mut row: impl FnMut(&Row)) -> bool {
            let Ok(sql) = CString::new(sql) else { return false };
            let mut statement = std::ptr::null_mut();
            if unsafe { sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut()) } != OK {
                unsafe { sqlite3_finalize(statement) };
                return false;
            }
            let mut bound = true;
            for (index, value) in values.iter().enumerate() {
                let index = index as c_int + 1;
                let done = match value {
                    Value::Number(number) => unsafe { sqlite3_bind_int64(statement, index, *number) },
                    Value::Text(text) => unsafe { sqlite3_bind_text(statement, index, text.as_ptr().cast(), text.len() as c_int, TRANSIENT) },
                };
                bound &= done == OK;
            }
            let finished = bound
                && loop {
                    match unsafe { sqlite3_step(statement) } {
                        ROW => row(&Row(statement)),
                        DONE => break true,
                        _ => break false,
                    }
                };
            unsafe { sqlite3_finalize(statement) };
            finished
        }
    }

    impl Drop for Db {
        fn drop(&mut self) {
            unsafe { sqlite3_close(self.0) };
        }
    }

    pub struct Row(*mut c_void);

    impl Row {
        pub fn number(&self, column: c_int) -> i64 {
            unsafe { sqlite3_column_int64(self.0, column) }
        }

        pub fn text(&self, column: c_int) -> String {
            let text = unsafe { sqlite3_column_text(self.0, column) };
            if text.is_null() {
                return String::new();
            }
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        }
    }

    pub fn enabled(db: &Db) -> bool {
        let mut on = false;
        db.query("SELECT enabled FROM settings", &[], |row| on = row.number(0) == 1);
        on
    }
}

fn seconds_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// The words the Zhuyin input method committed over part of a dictation, newest first.
/// None when its learning file cannot be read or learning is off.
pub fn typed_fixes() -> Option<Vec<crate::learn::Fix>> {
    let db = learning::Db::open()?;
    if !learning::enabled(&db) {
        return None;
    }
    let mut fixes = Vec::new();
    // No table yet means no fix has been typed yet.
    db.query("SELECT at,said,typed,reading FROM fixes ORDER BY at DESC", &[], |row| {
        fixes.push(crate::learn::Fix { at: row.number(0).max(0) as u64, said: row.text(1), typed: row.text(2), reading: row.text(3) })
    });
    Some(fixes)
}

/// Tells the Zhuyin input method about text just dictated into a program, so that a word typed
/// over part of it can be recognised as a fix. Only the five latest from the last ten minutes are
/// kept, and nothing while its learning is off.
pub fn note_dictation(text: &str) {
    use learning::Value::{Number, Text};
    let Some(db) = learning::Db::open() else { return };
    if !learning::enabled(&db) || !db.exec("CREATE TABLE IF NOT EXISTS dictations(at INTEGER NOT NULL,text TEXT NOT NULL)") {
        return;
    }
    let now = seconds_now();
    db.query("INSERT INTO dictations VALUES(?,?)", &[Number(now), Text(text)], |_| {});
    db.query(
        "DELETE FROM dictations WHERE at<? OR rowid NOT IN (SELECT rowid FROM dictations ORDER BY at DESC,rowid DESC LIMIT 5)",
        &[Number(now - 600)],
        |_| {},
    );
}

/// Forgets the dictations noted for the input method, as when the user stops learning from fixes.
pub fn forget_dictations() {
    if let Some(db) = learning::Db::open() {
        db.exec("DELETE FROM dictations");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_version_folder_is_chosen_by_number_not_by_name() {
        let root = tempfile::tempdir().unwrap();
        for folder in ["v0.9.0", "v0.10.0", "v0.7.7", "dev"] {
            std::fs::create_dir_all(root.path().join(folder)).unwrap();
        }
        let newest = |root: &std::path::Path| {
            newest_version_folder(root).map(|folder| folder.file_name().unwrap().to_string_lossy().into_owned())
        };
        // By name, v0.9.0 sorts after v0.10.0, so an upgrade would pick the older copy to start at login.
        assert_eq!(newest(root.path()), Some("v0.10.0".to_string()));
        // A development folder is not a version; removing the newest one falls back to the next.
        std::fs::remove_dir(root.path().join("v0.10.0")).unwrap();
        assert_eq!(newest(root.path()), Some("v0.9.0".to_string()));
        for folder in ["v0.9.0", "v0.7.7"] {
            std::fs::remove_dir(root.path().join(folder)).unwrap();
        }
        assert_eq!(newest(root.path()), None, "only a development folder is left");
    }

    #[test]
    fn the_keyboard_only_goes_back_to_a_window_on_screen() {
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HMENU, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
        // A one-pixel popup owned by this test, off screen and unable to take focus.
        let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), PCWSTR::null(),
                WS_POPUP, -32000, -32000, 1, 1, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap()
        };
        let spot = Spot { window: hwnd.0 as isize, process: std::process::id(), focus: 0 };
        assert!(!can_return(&spot), "a hidden window");
        reveal_capsule(hwnd);
        assert!(can_return(&spot));
        assert!(!can_return(&Spot { process: spot.process.wrapping_add(1), ..spot }), "the handle now belongs to another program");
        let cloak = |on: i32| unsafe {
            use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
            DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&on as *const i32).cast(), std::mem::size_of::<i32>() as u32).unwrap();
        };
        cloak(1);
        assert!(!can_return(&spot), "a window Windows hides without calling it hidden, as it does the Start menu");
        cloak(0);
        assert!(can_return(&spot));
        unsafe { DestroyWindow(hwnd).unwrap() };
        assert!(!can_return(&spot), "a closed window");
        assert!(!can_return(&Spot::default()));
        assert!(is_taskbar("Shell_TrayWnd") && !is_taskbar("Notepad"));
    }

    #[test]
    fn a_natively_revealed_capsule_can_be_hidden_and_reopened() {
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HMENU, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
        // A one-pixel popup owned by this test, off screen and unable to take focus.
        let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), PCWSTR::null(),
                WS_POPUP, -32000, -32000, 1, 1, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap()
        };
        let visible = || unsafe { IsWindowVisible(hwnd).as_bool() };
        for _ in 0..2 {
            assert!(!visible());
            reveal_capsule(hwnd);
            assert!(visible());
            // The framework may still think this window is hidden after a native reveal.
            finish_hiding_capsule(hwnd);
            assert!(!visible(), "the transparent capsule is still visible to Windows");
            finish_hiding_capsule(hwnd);
        }
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn a_virtual_edit_with_no_pid_requires_an_owned_window_in_its_uia_ancestry() {
        let target = Spot { window: 10, process: 20, focus: 30 };
        assert!(automation_owner_matches(target, 0, 20, 20, 10));
        assert!(automation_owner_matches(target, 20, 20, 20, 10));
        assert!(automation_owner_matches(target, 0, 0, 20, 10));
        for (child, ancestor, native, root) in [(0, 0, 0, 0), (0, 20, 21, 10), (0, 20, 20, 11), (21, 20, 20, 10), (0, 21, 20, 10)] {
            assert!(!automation_owner_matches(target, child, ancestor, native, root));
        }
    }

    #[test]
    fn text_reaches_a_real_text_box_without_the_clipboard() {
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, GetWindowTextW, HMENU, WINDOW_EX_STYLE, WINDOW_STYLE};
        let class: Vec<u16> = "EDIT".encode_utf16().chain(std::iter::once(0)).collect();
        // Hidden text boxes owned by this test; nothing appears on screen and focus does not move.
        let make = |style: u32| unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), PCWSTR(class.as_ptr()), PCWSTR::null(), WINDOW_STYLE(style), 0, 0, 200, 40, HWND::default(), HMENU::default(), HINSTANCE::default(), None)
                .unwrap()
        };
        let read = |control: HWND| {
            let mut held = [0u16; 32];
            let length = unsafe { GetWindowTextW(control, &mut held) } as usize;
            String::from_utf16_lossy(&held[..length])
        };
        let spot = |control: HWND| Spot { window: control.0 as isize, process: std::process::id(), focus: control.0 as isize };
        let (open, locked) = (make(0), make(0x0800));
        let second = make(0);
        let identity = capture_field_identity(spot(open)).expect("owned native Edit identity");
        assert_eq!(capture_field_identity(spot(open)), Some(identity.clone()));
        assert_ne!(capture_field_identity(spot(second)), Some(identity));
        assert!(capture_field_identity(spot(locked)).is_none());
        assert_eq!(write_to_text_box(&spot(open), "語音"), Some(crate::deliver::ConfirmedWrite::Inserted));
        assert_eq!(write_to_text_box(&spot(open), "輸入"), Some(crate::deliver::ConfirmedWrite::Inserted));
        assert_eq!(read(open), "語音輸入");
        assert_eq!(write_to_text_box(&spot(locked), "不該寫入"), None);
        assert_eq!(read(locked), "");
        unsafe {
            let _ = DestroyWindow(open);
            let _ = DestroyWindow(locked);
            let _ = DestroyWindow(second);
        }
    }

    #[test]
    fn named_signal_drops_its_handle_after_notifying() {
        use windows::Win32::System::Threading::WaitForSingleObject;
        let name = format!("TingziTestSignalHandle-{}", std::process::id());
        let wide_name = local(&name);
        // SAFETY: the test owns the only persistent reference to a fresh auto-reset event.
        let owner = unsafe {
            OwnedHandle::from_raw_handle(CreateEventW(None, false, false, PCWSTR(wide_name.as_ptr())).unwrap().0)
        };
        assert!(signal(&name));
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(owner.as_raw_handle()), 0) }, WAIT_OBJECT_0);
        drop(owner);
        assert!(!signal(&name), "a sender kept the named event alive");
    }

    #[test]
    fn partial_listener_creation_drops_earlier_events() {
        let seed = format!("TingziTestPartialSignals-{}", std::process::id());
        let busy = format!("{seed}-mutex");
        let busy_name = local(&busy);
        // SAFETY: a private mutex forces the second CreateEventW to fail (different object type).
        let _mutex = unsafe {
            OwnedHandle::from_raw_handle(CreateMutexW(None, false, PCWSTR(busy_name.as_ptr())).unwrap().0)
        };
        listen(vec![seed.clone(), busy], |_| panic!("a partial listener must never run"));
        assert!(!signal(&seed), "the failed listener retained its first event");
    }

    #[test]
    fn same_named_preview_cannot_redirect_login_to_itself() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("installed");
        let preview = root.path().join("preview");
        for base in [&installed, &preview] {
            std::fs::create_dir_all(base.join("TingziFloat")).unwrap();
            std::fs::write(base.join("TingziFloat/TingziFloat.exe"), b"synthetic").unwrap();
            std::fs::write(base.join("TingziTextService64.dll"), b"synthetic").unwrap();
        }
        let reg = installed.join("TingziTextService64.dll");
        assert!(matches_registered_float(&installed.join("TingziFloat/TingziFloat.exe"), &reg));
        assert!(!matches_registered_float(&preview.join("TingziFloat/TingziFloat.exe"), &reg));
        assert!(!matches_registered_float(&preview.join("missing"), &reg));
        assert!(!matches_registered_float(&installed.join("TingziFloat/TingziFloat.exe"), &installed.join("another.dll")));
    }

    #[test]
    fn the_installed_codex_version_reads_as_a_version() {
        // Codex may or may not be installed where the tests run; when it is, the answer is numbers and dots.
        if let Some(version) = codex_version() {
            assert!(version.split('.').count() >= 3 && version.split('.').all(|part| part.parse::<u32>().is_ok()), "{version}");
        }
    }

    #[test]
    fn this_test_program_is_not_codex() {
        assert!(!is_codex(std::process::id()));
        assert!(program(std::process::id()).unwrap().to_lowercase().ends_with(".exe"));
    }
}

#[cfg(test)]
#[path = "win/b2_disposable_edit.rs"]
mod b2_disposable_edit;
