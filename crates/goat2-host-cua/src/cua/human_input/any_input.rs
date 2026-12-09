//! The Linux (X11) and Windows backends of the human-input monitor: systems that report only the
//! time since the newest input of any kind, so the pointer names each event's kind.

#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::time::{Duration, Instant};

use super::{InputKind, PolledKind};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use super::{POLL, PollStop, polling_loop, wall_millis};

/// Where the pointer is and which buttons are held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerState {
    pub x: i32,
    pub y: i32,
    pub buttons: u32,
}

/// One "any input" source's bracketed poll: [PolledKind] finds each new newest event once, and
/// the pointer since the previous poll names its kind (moved or a button held: pointer, else
/// keyboard).
#[derive(Debug, Clone, Copy)]
pub struct AnyInputPoll {
    any: PolledKind,
    pointer: Option<PointerState>,
}

impl AnyInputPoll {
    pub fn new_at(
        start_mono: f64,
        after_mono: f64,
        seconds_since: f64,
        pointer: Option<PointerState>,
    ) -> Self {
        Self {
            any: PolledKind::new_at(start_mono, after_mono, seconds_since),
            pointer,
        }
    }

    /// The new event's estimated monotonic time and kind, or None when there is none.
    pub fn poll(
        &mut self,
        before_mono: f64,
        after_mono: f64,
        seconds_since: f64,
        pointer: Option<PointerState>,
    ) -> Option<(f64, InputKind)> {
        let pointer_used = match (self.pointer, pointer) {
            (_, Some(now)) if now.buttons != 0 => true,
            (Some(before), Some(now)) => before.x != now.x || before.y != now.y,
            _ => false,
        };
        if pointer.is_some() {
            self.pointer = pointer;
        }
        let event = self
            .any
            .poll_bracketed(before_mono, after_mono, seconds_since)?;
        let kind = if pointer_used {
            InputKind::Pointer
        } else {
            InputKind::Keyboard
        };
        Some((event, kind))
    }
}

/// Whether this Linux session's input can be read through X11: a display, and not a Wayland
/// session (where XWayland's idle time sees only X clients' input).
pub fn linux_x11_session(
    display: Option<&str>,
    wayland_display: Option<&str>,
    session_type: Option<&str>,
) -> bool {
    let set = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
    set(display)
        && !set(wayland_display)
        && !session_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("wayland"))
}

/// A system that reports the time since the newest input of any kind.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) trait AnySource {
    /// Seconds since the newest keyboard or pointer input, and the pointer now; None when the
    /// source is gone (the monitor then stops).
    fn sample(&mut self) -> Option<(f64, Option<PointerState>)>;
}

/// Opens the source on the polling thread and polls it every [POLL] until the monitor is dropped
/// or the source is lost; None when the source does not open (no thread keeps running then).
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) fn start_any_input<S: AnySource>(
    open: impl FnOnce() -> Option<S> + Send + 'static,
    report: impl Fn(i64, InputKind) + Send + 'static,
) -> Option<PollStop> {
    let stop = PollStop(Arc::new((Mutex::new(false), Condvar::new())));
    let thread_stop = stop.0.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("cua-human-input".into())
        .spawn(move || {
            let Some(mut source) = open() else {
                let _ = ready_tx.send(false);
                return;
            };
            let epoch = Instant::now();
            let Some((s, pointer)) = source.sample() else {
                let _ = ready_tx.send(false);
                return;
            };
            let after = epoch.elapsed().as_secs_f64();
            let mut state = AnyInputPoll::new_at(after, after, s, pointer);
            let _ = ready_tx.send(true);
            let stop_on_loss = thread_stop.clone();
            let mut lost = false;
            polling_loop(
                thread_stop,
                POLL,
                || {},
                || {
                    if lost {
                        return;
                    }
                    let before = epoch.elapsed().as_secs_f64();
                    let Some((s, pointer)) = source.sample() else {
                        lost = true;
                        tracing::warn!(
                            target: "goat2_host::cua::human_input",
                            "the human-input source went away; the monitor stopped"
                        );
                        let (lock, wake) = &*stop_on_loss;
                        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                        wake.notify_all();
                        return;
                    };
                    let after = epoch.elapsed().as_secs_f64();
                    if let Some((event_mono, kind)) = state.poll(before, after, s, pointer) {
                        let age_ms = ((after - event_mono).max(0.0) * 1000.0).round() as i64;
                        report(wall_millis().saturating_sub(age_ms), kind);
                    }
                },
            );
        })
        .ok()?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Some(stop),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(super) mod x11 {
    use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use super::{AnySource, PointerState};

    type Display = c_void;
    type Window = c_ulong;

    #[repr(C)]
    #[derive(Default)]
    struct XScreenSaverInfo {
        window: Window,
        state: c_int,
        kind: c_int,
        til_or_since: c_ulong,
        idle: c_ulong,
        event_mask: c_ulong,
    }

    type IoExitHandler = unsafe extern "C" fn(*mut Display, *mut c_void);
    type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type CloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
    type DefaultRoot = unsafe extern "C" fn(*mut Display) -> Window;
    type SetIoExit = unsafe extern "C" fn(*mut Display, Option<IoExitHandler>, *mut c_void);
    type SsQueryExtension = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
    type SsQueryInfo = unsafe extern "C" fn(*mut Display, Window, *mut XScreenSaverInfo) -> c_int;
    type IoErrorHandler = unsafe extern "C" fn(*mut Display) -> c_int;
    type SetIoError = unsafe extern "C" fn(Option<IoErrorHandler>) -> Option<IoErrorHandler>;
    type QueryPointer = unsafe extern "C" fn(
        *mut Display,
        Window,
        *mut Window,
        *mut Window,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_uint,
    ) -> c_int;

    struct Lib {
        open_display: OpenDisplay,
        close_display: CloseDisplay,
        default_root: DefaultRoot,
        query_pointer: QueryPointer,
        set_io_exit: SetIoExit,
        set_io_error: SetIoError,
        ss_query_extension: SsQueryExtension,
        ss_query_info: SsQueryInfo,
    }

    fn library(name: &CStr) -> Option<*mut c_void> {
        // SAFETY: dlopen of a system library by soname; a null handle means it is not installed.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        (!handle.is_null()).then_some(handle)
    }

    fn symbol(handle: *mut c_void, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: dlsym on a live handle from dlopen; null means the symbol is missing.
        let sym = unsafe { libc::dlsym(handle, name.as_ptr()) };
        (!sym.is_null()).then_some(sym)
    }

    impl Lib {
        /// libX11 (1.7+, for XSetIOErrorExitHandler) and libXss. The handles stay loaded for the
        /// life of the process, as Xlib expects.
        fn load() -> Option<Self> {
            let x11 = library(c"libX11.so.6")?;
            let xss = library(c"libXss.so.1")?;
            let open_display = symbol(x11, c"XOpenDisplay")?;
            let close_display = symbol(x11, c"XCloseDisplay")?;
            let default_root = symbol(x11, c"XDefaultRootWindow")?;
            let query_pointer = symbol(x11, c"XQueryPointer")?;
            let set_io_exit = symbol(x11, c"XSetIOErrorExitHandler")?;
            let set_io_error = symbol(x11, c"XSetIOErrorHandler")?;
            let ss_query_extension = symbol(xss, c"XScreenSaverQueryExtension")?;
            let ss_query_info = symbol(xss, c"XScreenSaverQueryInfo")?;
            // SAFETY: each symbol is cast to its documented Xlib / Xss C signature.
            unsafe {
                Some(Self {
                    open_display: std::mem::transmute::<*mut c_void, OpenDisplay>(open_display),
                    close_display: std::mem::transmute::<*mut c_void, CloseDisplay>(close_display),
                    default_root: std::mem::transmute::<*mut c_void, DefaultRoot>(default_root),
                    query_pointer: std::mem::transmute::<*mut c_void, QueryPointer>(query_pointer),
                    set_io_exit: std::mem::transmute::<*mut c_void, SetIoExit>(set_io_exit),
                    set_io_error: std::mem::transmute::<*mut c_void, SetIoError>(set_io_error),
                    ss_query_extension: std::mem::transmute::<*mut c_void, SsQueryExtension>(
                        ss_query_extension,
                    ),
                    ss_query_info: std::mem::transmute::<*mut c_void, SsQueryInfo>(ss_query_info),
                })
            }
        }
    }

    /// Marks the connection lost instead of exiting the process. Xlib calls it inside the failing
    /// request, on the polling thread; after it no Xlib call touches the display again.
    unsafe extern "C" fn connection_lost(_display: *mut Display, flag: *mut c_void) {
        // SAFETY: flag is the boxed AtomicBool owned by the X11Source that registered it.
        unsafe { (*flag.cast::<AtomicBool>()).store(true, Ordering::Release) };
    }

    /// The monitor's own displays (as addresses) and the I/O error handler that was in place
    /// before ours. Xlib's I/O error handler is process-wide and its default prints and exits
    /// before the per-display exit handler runs, so ours returns for the monitor's displays (the
    /// exit handler then marks them lost) and hands every other display to the previous handler.
    static OURS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static PREVIOUS: OnceLock<Option<IoErrorHandler>> = OnceLock::new();

    unsafe extern "C" fn io_error(display: *mut Display) -> c_int {
        let ours = OURS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&(display as usize));
        match PREVIOUS.get().copied().flatten() {
            // SAFETY: the handler Xlib had before ours, called as Xlib would have.
            Some(previous) if !ours => unsafe { previous(display) },
            _ => 0,
        }
    }

    pub(in crate::cua::human_input) struct X11Source {
        lib: Lib,
        display: *mut Display,
        root: Window,
        lost: Box<AtomicBool>,
    }

    impl X11Source {
        pub(in crate::cua::human_input) fn open() -> Option<Self> {
            let env = |k: &str| std::env::var(k).ok();
            if !super::linux_x11_session(
                env("DISPLAY").as_deref(),
                env("WAYLAND_DISPLAY").as_deref(),
                env("XDG_SESSION_TYPE").as_deref(),
            ) {
                tracing::debug!(
                    target: "goat2_host::cua::human_input",
                    "no X11 session (headless or Wayland); human-input monitoring is off"
                );
                return None;
            }
            let Some(lib) = Lib::load() else {
                tracing::debug!(
                    target: "goat2_host::cua::human_input",
                    "libX11 1.7+ or libXss is missing; human-input monitoring is off"
                );
                return None;
            };
            // SAFETY: XOpenDisplay(NULL) opens $DISPLAY; null means no server answered.
            let display = unsafe { (lib.open_display)(std::ptr::null()) };
            if display.is_null() {
                return None;
            }
            let lost = Box::new(AtomicBool::new(false));
            let flag: *mut c_void = (&*lost as *const AtomicBool).cast_mut().cast();
            OURS.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(display as usize);
            // SAFETY: installs io_error once per process, keeping the previous handler to chain.
            PREVIOUS.get_or_init(|| unsafe { (lib.set_io_error)(Some(io_error)) });
            let (mut event_base, mut error_base) = (0, 0);
            // SAFETY: a live display; the flag outlives it (the source drops it after closing).
            let usable = unsafe {
                (lib.set_io_exit)(display, Some(connection_lost), flag);
                (lib.ss_query_extension)(display, &mut event_base, &mut error_base) != 0
            };
            // SAFETY: a live display.
            let root = unsafe { (lib.default_root)(display) };
            let source = Self {
                lib,
                display,
                root,
                lost,
            };
            (usable && !source.is_lost()).then_some(source)
        }

        fn is_lost(&self) -> bool {
            self.lost.load(Ordering::Acquire)
        }

        fn pointer(&self) -> Option<PointerState> {
            let (mut root, mut child) = (0, 0);
            let (mut x, mut y, mut wx, mut wy, mut mask) = (0, 0, 0, 0, 0);
            // SAFETY: a live display and its root window; the out-params are locals.
            let same_screen = unsafe {
                (self.lib.query_pointer)(
                    self.display,
                    self.root,
                    &mut root,
                    &mut child,
                    &mut x,
                    &mut y,
                    &mut wx,
                    &mut wy,
                    &mut mask,
                )
            };
            // Button1Mask..Button5Mask are 1 << 8 .. 1 << 12.
            (same_screen != 0 && !self.is_lost()).then_some(PointerState {
                x,
                y,
                buttons: mask & 0x1f00,
            })
        }
    }

    impl AnySource for X11Source {
        fn sample(&mut self) -> Option<(f64, Option<PointerState>)> {
            if self.is_lost() {
                return None;
            }
            let mut info = XScreenSaverInfo::default();
            // SAFETY: a live display, its root window and a local XScreenSaverInfo.
            let ok = unsafe { (self.lib.ss_query_info)(self.display, self.root, &mut info) } != 0;
            if !ok || self.is_lost() {
                return None;
            }
            let pointer = self.pointer();
            if self.is_lost() {
                return None;
            }
            Some((info.idle as f64 / 1000.0, pointer))
        }
    }

    impl Drop for X11Source {
        fn drop(&mut self) {
            if !self.is_lost() {
                // SAFETY: the display is live and closed once, on the thread that opened it.
                unsafe { (self.lib.close_display)(self.display) };
            }
            let mut ours = OURS.lock().unwrap_or_else(|e| e.into_inner());
            ours.retain(|d| *d != self.display as usize);
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) mod win32 {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
        VK_XBUTTON1, VK_XBUTTON2,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    use super::{AnySource, PointerState};

    pub(in crate::cua::human_input) struct Win32Source;

    impl Win32Source {
        pub(in crate::cua::human_input) fn open() -> Option<Self> {
            let mut source = Self;
            source.sample().map(|_| source)
        }
    }

    impl AnySource for Win32Source {
        fn sample(&mut self) -> Option<(f64, Option<PointerState>)> {
            let mut info = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            // SAFETY: a local LASTINPUTINFO with cbSize set, as the API requires.
            if unsafe { GetLastInputInfo(&mut info) } == 0 {
                return None;
            }
            // Both are 32-bit milliseconds that wrap every 49.7 days: subtract modulo 2^32.
            // SAFETY: GetTickCount has no preconditions.
            let idle_ms = unsafe { GetTickCount() }.wrapping_sub(info.dwTime);
            let mut at = POINT { x: 0, y: 0 };
            // SAFETY: a local POINT. It fails on a secure desktop; the kind then falls back.
            let pointer = (unsafe { GetCursorPos(&mut at) } != 0).then(|| {
                let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                    .iter()
                    .enumerate()
                    // SAFETY: reads one key's state; the high bit set (negative) means down.
                    .filter(|(_, vk)| unsafe { GetAsyncKeyState(i32::from(**vk)) } < 0)
                    .fold(0u32, |mask, (i, _)| mask | (1 << i));
                PointerState {
                    x: at.x,
                    y: at.y,
                    buttons,
                }
            });
            Some((f64::from(idle_ms) / 1000.0, pointer))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: PointerState = PointerState {
        x: 10,
        y: 20,
        buttons: 0,
    };

    #[test]
    fn a_new_input_with_a_still_pointer_is_a_key() {
        let mut poll = AnyInputPoll::new_at(100.0, 100.0, 5.0, Some(AT));
        // Nothing new: the newest input is from before the start.
        assert_eq!(poll.poll(100.025, 100.026, 5.026, Some(AT)), None);
        let (at, kind) = poll
            .poll(101.010, 101.011, 0.0105, Some(AT))
            .expect("new input");
        assert!((at - 101.0).abs() < 0.002);
        assert_eq!(kind, InputKind::Keyboard);
        // The same input is not reported twice.
        assert_eq!(poll.poll(101.035, 101.036, 0.0355, Some(AT)), None);
    }

    #[test]
    fn a_moved_pointer_or_a_held_button_is_pointer_input() {
        let mut poll = AnyInputPoll::new_at(100.0, 100.0, 5.0, Some(AT));
        let moved = PointerState { x: 14, ..AT };
        assert_eq!(
            poll.poll(101.010, 101.011, 0.0105, Some(moved))
                .map(|e| e.1),
            Some(InputKind::Pointer)
        );
        let held = PointerState {
            buttons: 1 << 8,
            ..moved
        };
        assert_eq!(
            poll.poll(102.010, 102.011, 0.0105, Some(held)).map(|e| e.1),
            Some(InputKind::Pointer)
        );
        // Released in place, then a key: keyboard again.
        let _ = poll.poll(102.5, 102.501, 5.0, Some(moved));
        assert_eq!(
            poll.poll(103.010, 103.011, 0.0105, Some(moved))
                .map(|e| e.1),
            Some(InputKind::Keyboard)
        );
    }

    #[test]
    fn a_pointer_move_without_new_input_reports_nothing() {
        // The agent's window hover never moves the real pointer; a pointer that moved with no
        // newer input time (another reader's warp) is not a person's event.
        let mut poll = AnyInputPoll::new_at(100.0, 100.0, 5.0, Some(AT));
        let moved = PointerState { x: 99, ..AT };
        assert_eq!(poll.poll(100.025, 100.026, 5.026, Some(moved)), None);
    }

    #[test]
    fn an_unreadable_pointer_keeps_the_last_one_and_counts_as_a_key() {
        let mut poll = AnyInputPoll::new_at(100.0, 100.0, 5.0, Some(AT));
        assert_eq!(
            poll.poll(101.010, 101.011, 0.0105, None).map(|e| e.1),
            Some(InputKind::Keyboard)
        );
        let moved = PointerState { y: 30, ..AT };
        assert_eq!(
            poll.poll(102.010, 102.011, 0.0105, Some(moved))
                .map(|e| e.1),
            Some(InputKind::Pointer)
        );
    }

    #[test]
    fn only_an_x11_session_without_wayland_is_read() {
        assert!(linux_x11_session(Some(":0"), None, Some("x11")));
        assert!(linux_x11_session(Some(":1"), None, None));
        assert!(!linux_x11_session(None, None, None), "headless");
        assert!(!linux_x11_session(Some(" "), None, None), "empty DISPLAY");
        assert!(
            !linux_x11_session(Some(":0"), Some("wayland-0"), None),
            "XWayland"
        );
        assert!(
            !linux_x11_session(Some(":0"), None, Some("Wayland")),
            "Wayland session"
        );
    }

    /// Live X11 check, run by hand under Xvfb (it needs a display, xdotool and libXss):
    /// xvfb-run -a cargo test -p goat2-host-cua --lib live_x11 -- --ignored
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs an X11 display, xdotool and libXss"]
    fn live_x11_reports_a_key_and_a_pointer_move_once_each() {
        let (tx, rx) = std::sync::mpsc::channel();
        let monitor = super::super::InputMonitor::start(move |at, kind| {
            let _ = tx.send((at, kind));
        })
        .expect("monitor starts on an X11 display");
        let xdotool = |args: &[&str]| {
            assert!(
                std::process::Command::new("xdotool")
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        let next = || rx.recv_timeout(Duration::from_secs(5)).expect("an event").1;
        // Input within the first poll counts as from before the start (PolledKind slack).
        std::thread::sleep(super::super::POLL * 3); // discipline-allow: test-fixed-sleep bounded gap after the monitor starts
        xdotool(&["mousemove", "40", "50"]);
        assert_eq!(next(), InputKind::Pointer);
        // Wait out one poll so the key lands on a still pointer.
        std::thread::sleep(super::super::POLL * 3); // discipline-allow: test-fixed-sleep bounded gap between two synthetic inputs
        xdotool(&["key", "shift"]);
        assert_eq!(next(), InputKind::Keyboard);
        drop(monitor);
        // Nothing more is reported after the monitor is dropped.
        xdotool(&["mousemove", "80", "90"]);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    /// Live X11 server loss, run by hand: the monitor stops and the process lives on (default
    /// Xlib would exit it). Xvfb :97 & DISPLAY=:97 LIVE_X11_SERVER_PID=$! cargo test -p
    /// goat2-host-cua --lib live_x11_server_loss -- --ignored
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs an X11 server this test may kill (LIVE_X11_SERVER_PID)"]
    fn live_x11_server_loss_stops_the_monitor_without_exiting() {
        let pid = std::env::var("LIVE_X11_SERVER_PID").expect("LIVE_X11_SERVER_PID");
        let monitor = super::super::InputMonitor::start(|_, _| {}).expect("monitor starts");
        assert!(
            std::process::Command::new("kill")
                .arg(&pid)
                .status()
                .unwrap()
                .success()
        );
        // Bounded wait for the server to be gone, then for the monitor thread to stop on its own.
        let deadline = Instant::now() + Duration::from_secs(10);
        let threads = || {
            std::fs::read_dir("/proc/self/task")
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| {
                    std::fs::read_to_string(e.path().join("comm"))
                        .is_ok_and(|n| n.trim() == "cua-human-input")
                })
                .count()
        };
        while threads() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20)); // discipline-allow: test-fixed-sleep bounded poll for thread exit
        }
        assert_eq!(
            threads(),
            0,
            "the monitor stopped after the server went away"
        );
        drop(monitor);
    }
}
