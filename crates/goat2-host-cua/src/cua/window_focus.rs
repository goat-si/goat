//! How a person's typing reaches a window that is not in front (Windows).
//!
//! Windows keeps a focus per thread, also for a window in the background. A click gives it to the box that was clicked,
//! and a window that gives the front back loses it. The driver posts a key to the focused box. Without one it posts it
//! to the frame, which drops it in most apps, and still calls it sent. A window that comes to the front gives the focus
//! back to its box, with the selection, so there the key arrives.

use std::time::Duration;

use super::live_control::TypingFocus;

/// Windows takes the focus away up to a few ms after the front was given back, and a click that was posted gives it a
/// little later too.
const SETTLES: Duration = Duration::from_millis(100);

/// Where the keyboard focus of a window is.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only Windows tells where it is")
)]
pub(super) enum Focus {
    Nowhere,
    /// The window itself. It gets a posted key without the focus too, as a console or a game does.
    Frame,
    Control,
}

pub(super) enum Way {
    /// Also where no control ever had the focus: such a window may take its keys itself.
    Background {
        in_control: bool,
    },
    Foreground,
    ClickFirst,
}

pub(super) async fn way_to_type(window_id: u64, focus: TypingFocus) -> Way {
    let mut now = keyboard_focus(window_id);
    let clicked = focus.clicked.is_some_and(|at| at.elapsed() < SETTLES);
    let gone = focus.seen && focus.front_turn.is_none();
    if now == Some(Focus::Nowhere) && (clicked || gone) {
        tokio::time::sleep(SETTLES).await;
        now = keyboard_focus(window_id);
    }
    let there = matches!(now, Some(Focus::Frame | Focus::Control));
    // The driver asks Windows the same before it types in front, so without an answer it would refuse every key there.
    if let Some(given_back) = focus.front_turn.filter(|_| now.is_some()) {
        if !there || given_back.elapsed() < SETTLES {
            return Way::Foreground;
        }
    } else if gone && now == Some(Focus::Nowhere) {
        return Way::ClickFirst;
    }
    Way::Background {
        in_control: now == Some(Focus::Control),
    }
}

/// None when Windows tells nothing about it, and for a classic console. Other systems never do.
pub(super) fn keyboard_focus(window_id: u64) -> Option<Focus> {
    #[cfg(windows)]
    return win::keyboard_focus(window_id);
    #[cfg(not(windows))]
    {
        let _ = window_id;
        None
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GUITHREADINFO, GetClassNameW, GetGUIThreadInfo, GetWindowThreadProcessId,
        IsChild,
    };

    use super::Focus;

    unsafe extern "system" fn add_thread(window: HWND, threads: LPARAM) -> i32 {
        // SAFETY: "threads" is the list that [keyboard_focus] passes, and it outlives the enumeration.
        let threads = unsafe { &mut *(threads as *mut Vec<u32>) };
        // SAFETY: asks for the thread only. A stale handle gives 0.
        let thread = unsafe { GetWindowThreadProcessId(window, std::ptr::null_mut()) };
        // Thread 0 would mean whichever window is in front.
        if thread != 0 && !threads.contains(&thread) {
            threads.push(thread);
        }
        1
    }

    pub(super) fn keyboard_focus(window_id: u64) -> Option<Focus> {
        // Window 0 would list the windows of the whole desktop.
        let window = isize::try_from(window_id).ok().filter(|id| *id != 0)? as HWND;
        // Windows names the program in a classic console as its owner, which has no focus and is never active, not even
        // in front. The console takes posted keys all the same.
        let mut class = [0u16; 32];
        // SAFETY: the buffer is writable and its length is passed. A stale handle gives 0.
        let length = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
        let name = class.get(..usize::try_from(length).ok()?)?;
        if name.iter().copied().eq("ConsoleWindowClass".encode_utf16()) {
            return None;
        }
        // A web view can live on another thread than the window around it.
        let mut threads: Vec<u32> = Vec::new();
        let list = &raw mut threads as LPARAM;
        // SAFETY: "list" points to "threads" for both calls, and neither keeps it.
        unsafe {
            add_thread(window, list);
            EnumChildWindows(window, Some(add_thread), list);
        }
        let mut found = None;
        for thread in threads {
            // SAFETY: plain data, for which zero is valid.
            let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
            info.cbSize = size_of::<GUITHREADINFO>() as u32;
            // SAFETY: "info" is writable and names its size. The handles are only compared.
            unsafe {
                if GetGUIThreadInfo(thread, &mut info) == 0 {
                    continue;
                }
                if IsChild(window, info.hwndFocus) != 0 {
                    return Some(Focus::Control);
                }
            }
            if info.hwndFocus == window {
                found = Some(Focus::Frame);
            } else {
                found.get_or_insert(Focus::Nowhere);
            }
        }
        found
    }
}
