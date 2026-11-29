//! B2 only: dispatch a native Unicode Edit write once or keep the confirmed text recoverable.
use super::{handle, replace_selection, text_box, wide, Spot};
use crate::deliver::ConfirmedWrite::{self, Inserted, Refused, Unknown};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, IsWindowUnicode,
    SendMessageTimeoutW, GA_ROOT, GWL_STYLE, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, WM_GETTEXTLENGTH,
};

const EM_GETSEL: u32 = 0x00B0;
const EM_GETLIMITTEXT: u32 = 0x00D5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub count: usize,
    pub start: usize,
    pub end: usize,
    limit: usize,
    style: i32,
}

fn layout(control: HWND) -> Option<Layout> {
    let query = |msg| {
        let mut result = 0;
        // Only scalar data. In particular EM_GETSEL's optional output pointers are null.
        (unsafe {
            SendMessageTimeoutW(
                control,
                msg,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                100,
                Some(&mut result),
            )
        }
        .0 != 0)
            .then_some(result)
    };
    let count = query(WM_GETTEXTLENGTH)?;
    let limit = query(EM_GETLIMITTEXT)?;
    let packed = u32::try_from(query(EM_GETSEL)?).ok()?;
    // -1 means the selection does not fit in the packed result. Do not guess.
    if packed == u32::MAX || limit == 0 {
        return None;
    }
    let (start, end) = ((packed & 0xffff) as usize, (packed >> 16) as usize);
    let style = unsafe { GetWindowLongW(control, GWL_STYLE) };
    (start <= end && end <= count).then_some(Layout {
        count,
        start,
        end,
        limit,
        style,
    })
}

fn owning_thread(spot: &Spot, control: HWND) -> Option<u32> {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(control, Some(&mut pid)) };
    (thread != 0
        && pid != 0
        && pid == spot.process
        && unsafe { GetAncestor(control, GA_ROOT) } == handle(spot.window))
    .then_some(thread)
}

/// Do not read the user's existing text. The start/end of the value are provable UTF-16
/// boundaries; an interior Win32 offset alone is not (it can split a surrogate pair).
pub fn write_confirmed_edit(
    spot: &Spot,
    text: &str,
    valid_focus_and_round: &dyn Fn() -> bool,
) -> Option<ConfirmedWrite> {
    write_with_boundaries(spot, text, valid_focus_and_round, |layout| {
        layout.start == 0 && (layout.end == 0 || layout.end == layout.count)
            || layout.start == layout.count && layout.end == layout.count
    })
}

// Only the owned fixture module may provide a proof using its disposable field's synthetic
// text. The real Desktop route above never reads contents or grants an interior boundary.
pub(super) fn write_with_boundaries(
    spot: &Spot,
    text: &str,
    valid_focus_and_round: &dyn Fn() -> bool,
    boundaries_verified: impl FnOnce(Layout) -> bool,
) -> Option<ConfirmedWrite> {
    if spot.focus == 0 {
        return None;
    }
    let control = handle(spot.focus);
    let Some(thread) = owning_thread(spot, control) else {
        return Some(Refused);
    };
    let mut name = [0u16; 64];
    let len = unsafe { GetClassNameW(control, &mut name) } as usize;
    if len == 0 {
        return Some(Refused);
    }
    let class = String::from_utf16_lossy(&name[..len]).to_ascii_lowercase();
    if class != "edit" {
        // Rich Edit/ANSI selection semantics and transformations are not established here.
        return class.starts_with("richedit").then_some(Refused);
    }
    if !valid_focus_and_round()
        || !unsafe { IsWindowUnicode(control) }.as_bool()
        || text_box(spot).is_none()
        || text.contains(['\0', '\r', '\n'])
    {
        return Some(Refused);
    }
    let Some(before) = layout(control) else {
        return Some(Refused);
    };
    const MULTILINE: i32 = 0x0004;
    const AUTO_HSCROLL: i32 = 0x0080;
    const AUTO_VSCROLL: i32 = 0x0040;
    const TRANSFORMS_TEXT: i32 = 0x0008 | 0x0010 | 0x0400 | 0x2000;
    let scroll = if before.style & MULTILINE == 0 {
        AUTO_HSCROLL
    } else {
        AUTO_VSCROLL
    };
    if before.style & scroll == 0 || before.style & TRANSFORMS_TEXT != 0 {
        return Some(Refused);
    }
    let encoded = wide(text);
    let units = encoded.len() - 1;
    let remaining = before.count - (before.end - before.start);
    let Some(expected) = remaining.checked_add(units) else {
        return Some(Refused);
    };
    if expected > before.limit || expected > u16::MAX as usize || !boundaries_verified(before) {
        return Some(Refused);
    }
    // Recheck selection, limit, length, class/editability and identity immediately before the
    // single write. Win32 has no transaction covering these separate messages.
    if !valid_focus_and_round()
        || owning_thread(spot, control) != Some(thread)
        || text_box(spot).is_none()
        || layout(control) != Some(before)
        || !valid_focus_and_round()
    {
        return Some(Refused);
    }
    if !replace_selection(control, &encoded, SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT) {
        return Some(Unknown);
    }
    let caret = before.start + units;
    // Length and caret are integrity signals, not proof of text in an arbitrary external app.
    // A timed-out write may still have changed the target: never feed a fallback.
    let confirmed = owning_thread(spot, control) == Some(thread)
        && layout(control).is_some_and(|after| {
            after.count == expected
                && after.start == caret
                && after.end == caret
                && after.limit == before.limit
                && after.style == before.style
        });
    Some(if confirmed { Inserted } else { Unknown })
}
