//! Read-only verification of the current thread/window's TSF observation. It is
//! presentation state only, not a credential or permission to record or insert.
use super::*;
use windows::Win32::System::Threading::SYNCHRONIZATION_ACCESS_RIGHTS;

fn owner() -> Option<(u32, u32, u32, u32)> {
    unsafe {
        let window = GetForegroundWindow();
        if window.0.is_null() { return None; }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, Some(&mut pid));
        if thread == 0 || pid == 0 { return None; }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // Skip window movement, system/popup menus and any unknown focus.
        if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndFocus.0.is_null() || info.flags.0 & 0x1e != 0 {
            return None;
        }
        if GetWindowThreadProcessId(info.hwndFocus, None) != thread || GetForegroundWindow() != window {
            return None;
        }
        // Win32 cross-bitness HWNDs are interoperable in their lower 32 bits.
        Some((pid, thread, window.0 as usize as u32, info.hwndFocus.0 as usize as u32))
    }
}

pub fn tingzi_profile_at_focus() -> bool {
    let Some(before @ (pid, thread, window, focus)) = owner() else { return false };
    let name = wide(&format!(r"Local\TingziProfileV1-{pid}-{thread}-{window}-{focus}"));
    let Ok(handle) = (unsafe { OpenEventW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, PCWSTR(name.as_ptr())) }) else { return false };
    let active = unsafe {
        let current = WaitForMultipleObjects(&[handle], false, 0) == WAIT_OBJECT_0;
        let _ = CloseHandle(handle);
        current
    };
    active && owner() == Some(before)
}
