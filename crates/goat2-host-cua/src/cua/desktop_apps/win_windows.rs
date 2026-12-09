//! Windows side of the zero-prompt `@` picker listing, running apps: the processes that own a
//! visible top-level window, with those windows' titles and the foreground app.
//!
//! Window titles need no permission on Windows, so they are listed whenever a window shows. A
//! running app's id is its `.exe` path, the same id a Start Menu shortcut to it gets
//! (`start_menu`), so the two rows merge. Windows of the shell's own hosts
//! (`ApplicationFrameHost.exe` frames packaged apps) are left out: the process says nothing
//! about which app the frame shows.

use std::collections::HashMap;

use super::start_menu::exe_stem;
use super::{DesktopAppWindow, RunningAppInfo};

/// Shell processes whose windows are not an app a person would name.
const SHELL_HOSTS: &[&str] = &[
    "applicationframehost",
    "lockapp",
    "pickerhost",
    "searchhost",
    "searchui",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "textinputhost",
];

/// One visible, unowned, titled top-level window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RawWindow {
    pub pid: u32,
    pub window_id: u64,
    pub title: String,
}

/// Groups windows by process into running apps (one per pid, in first-window order) and their
/// window lists. `exe_of` answers a pid's full image path; a pid without one is skipped.
pub(super) fn group_windows(
    windows: &[RawWindow],
    exe_of: &dyn Fn(u32) -> Option<String>,
    foreground_pid: Option<u32>,
) -> (Vec<RunningAppInfo>, HashMap<u32, Vec<DesktopAppWindow>>) {
    let mut running = Vec::new();
    let mut by_pid: HashMap<u32, Vec<DesktopAppWindow>> = HashMap::new();
    // Whether each pid seen so far is a listed app (decided on its first window).
    let mut listed: HashMap<u32, bool> = HashMap::new();
    for w in windows {
        let keep = *listed.entry(w.pid).or_insert_with(|| {
            let Some(exe) = exe_of(w.pid) else {
                return false;
            };
            let Some(stem) = exe_stem(&exe) else {
                return false;
            };
            if SHELL_HOSTS.contains(&stem.to_lowercase().as_str()) {
                return false;
            }
            running.push(RunningAppInfo {
                name: stem,
                bundle_id: Some(exe.clone()),
                path: Some(exe),
                pid: Some(w.pid),
                frontmost: foreground_pid == Some(w.pid),
            });
            true
        });
        if keep {
            by_pid.entry(w.pid).or_default().push(DesktopAppWindow {
                window_id: w.window_id,
                title: w.title.clone(),
            });
        }
    }
    (running, by_pid)
}

#[cfg(test)]
#[path = "win_windows_tests.rs"]
mod tests;

#[cfg(windows)]
pub(super) use self::ffi::{foreground_pid, image_path, visible_windows};

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    use super::RawWindow;

    /// Window handles as an integer, the same declaration `cua/uipi.rs` gives
    /// `GetWindowThreadProcessId` (one signature per extern name).
    type Hwnd = isize;
    type Handle = *mut c_void;

    /// Most top-level windows read in one listing.
    const MAX_WINDOWS: usize = 1_024;
    const GW_OWNER: u32 = 4;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: i32 = 0x0000_0080;
    const DWMWA_CLOAKED: u32 = 14;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    /// Longest title read (the contract trims labels far below this).
    const MAX_TITLE_UNITS: usize = 1_024;
    /// Longest image path read (the NT path limit).
    const MAX_PATH_UNITS: u32 = 32_768;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(Hwnd, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
        fn GetWindowTextW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn GetForegroundWindow() -> Hwnd;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(hwnd: Hwnd, attr: u32, out: *mut c_void, size: u32) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            buf: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    /// Visible, unowned, uncloaked, titled top-level windows that are not tool windows, in
    /// z-order (top first), at most [MAX_WINDOWS].
    pub fn visible_windows() -> Vec<RawWindow> {
        let mut sink: Vec<RawWindow> = Vec::new();
        // SAFETY: EnumWindows calls on_window synchronously on this thread before returning;
        // lparam points at sink, which outlives the call and is touched only by on_window.
        unsafe {
            EnumWindows(on_window, &mut sink as *mut Vec<RawWindow> as isize);
        }
        sink
    }

    unsafe extern "system" fn on_window(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: lparam is the &mut Vec<RawWindow> visible_windows passed in.
        let sink = unsafe { &mut *(lparam as *mut Vec<RawWindow>) };
        if sink.len() >= MAX_WINDOWS {
            return 0;
        }
        // SAFETY: hwnd came from EnumWindows; every call below only reads window state.
        if let Some(w) = unsafe { read_window(hwnd) } {
            sink.push(w);
        }
        1
    }

    unsafe fn read_window(hwnd: Hwnd) -> Option<RawWindow> {
        // SAFETY (whole body): read-only user32/dwmapi queries on a window handle EnumWindows
        // handed out; buffers are sized and passed with their lengths.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || GetWindow(hwnd, GW_OWNER) != 0 {
                return None;
            }
            if GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW != 0 {
                return None;
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0
            {
                return None;
            }
            let mut buf = vec![0u16; MAX_TITLE_UNITS];
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len <= 0 {
                return None;
            }
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title.trim().is_empty() {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            Some(RawWindow {
                pid,
                window_id: hwnd as usize as u64,
                title,
            })
        }
    }

    /// The pid that owns the foreground window, when there is one.
    pub fn foreground_pid() -> Option<u32> {
        // SAFETY: read-only user32 queries; a null window yields no pid.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd == 0 {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            (pid != 0).then_some(pid)
        }
    }

    /// The full image path of `pid` (limited query rights: works for other users' and
    /// elevated processes only where Windows allows it, and never prompts).
    pub fn image_path(pid: u32) -> Option<String> {
        // The buffer is allocated before the handle is opened, so nothing can unwind between
        // OpenProcess and CloseHandle.
        let mut buf = vec![0u16; MAX_PATH_UNITS as usize];
        let mut size = MAX_PATH_UNITS;
        // SAFETY: the handle is checked for null, used for one sized query and closed.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(process);
            (ok != 0 && size > 0).then(|| String::from_utf16_lossy(&buf[..size as usize]))
        }
    }
}
