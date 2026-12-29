//! The Linux (X11) and Windows backends of the human-input monitor. Both systems report only the
//! time since the newest input of any kind, so an event's kind is not known: it is reported as
//! keyboard or pointer ([EITHER]) and a covering agent span of either kind makes it the agents'
//! (ScreenPause::human_input_of_kinds). Guessing the kind from the core pointer would label the
//! driver's own pointer input (an MPX master on Linux, a background click on Windows) as a key and
//! pause or revoke a live view over the agent's own click.

#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::atomic::AtomicBool;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::time::{Duration, Instant};

use super::InputKind;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use super::{AliveGuard, POLL, PollStop, PolledKind, polling_loop, wall_millis};

/// The kinds a single-clock event may be.
pub const EITHER: &[InputKind] = &[InputKind::Keyboard, InputKind::Pointer];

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
    /// Seconds since the newest keyboard or pointer input; None when the source is gone (the
    /// monitor then stops).
    fn seconds_since_input(&mut self) -> Option<f64>;
}

/// Opens the source on the polling thread and polls it every [POLL] until the monitor is dropped,
/// `keep_running` returns `false`, or the source is lost; None when the source does not open
/// within 5 s. A worker whose start was given up on sees its ready message refused and closes the
/// source without polling.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) fn start_any_input<S: AnySource>(
    open: impl FnOnce() -> Option<S> + Send + 'static,
    keep_running: impl Fn() -> bool + Send + 'static,
    report: impl Fn(i64, &'static [InputKind]) + Send + 'static,
) -> Option<(PollStop, Arc<AtomicBool>)> {
    let stop = PollStop(Arc::new((Mutex::new(false), Condvar::new())));
    let alive = Arc::new(AtomicBool::new(true));
    let thread_stop = stop.0.clone();
    let thread_alive = alive.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("cua-human-input".into())
        .spawn(move || {
            let _alive_guard = AliveGuard(thread_alive);
            let Some(mut source) = open() else {
                let _ = ready_tx.send(false);
                return;
            };
            let epoch = Instant::now();
            let Some(s) = source.seconds_since_input() else {
                let _ = ready_tx.send(false);
                return;
            };
            let after = epoch.elapsed().as_secs_f64();
            let mut state = PolledKind::new_at(after, after, s);
            // A rendezvous send: it fails when start() already gave up, and then nothing polls.
            if ready_tx.send(true).is_err() {
                return;
            }
            let stop_on_loss = thread_stop.clone();
            let mut lost = false;
            polling_loop(
                thread_stop,
                POLL,
                || {},
                || {
                    if lost || !keep_running() {
                        return false;
                    }
                    let before = epoch.elapsed().as_secs_f64();
                    let Some(s) = source.seconds_since_input() else {
                        lost = true;
                        tracing::warn!(
                            target: "goat2_host::cua::human_input",
                            "the human-input source went away; the monitor stopped"
                        );
                        let (lock, wake) = &*stop_on_loss;
                        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                        wake.notify_all();
                        return false;
                    };
                    let after = epoch.elapsed().as_secs_f64();
                    if let Some(event_mono) = state.poll_bracketed(before, after, s) {
                        let age_ms = ((after - event_mono).max(0.0) * 1000.0).round() as i64;
                        report(wall_millis().saturating_sub(age_ms), EITHER);
                    }
                    true
                },
            );
        })
        .ok()?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Some((stop, alive)),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(super) mod x11 {
    use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use super::AnySource;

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
    type IoErrorHandler = unsafe extern "C" fn(*mut Display) -> c_int;
    type InitThreads = unsafe extern "C" fn() -> c_int;
    type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type CloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
    type DefaultRoot = unsafe extern "C" fn(*mut Display) -> Window;
    type SetIoExit = unsafe extern "C" fn(*mut Display, Option<IoExitHandler>, *mut c_void);
    type SetIoError = unsafe extern "C" fn(Option<IoErrorHandler>) -> Option<IoErrorHandler>;
    type SsQueryExtension = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
    type SsQueryInfo = unsafe extern "C" fn(*mut Display, Window, *mut XScreenSaverInfo) -> c_int;

    struct Lib {
        open_display: OpenDisplay,
        close_display: CloseDisplay,
        default_root: DefaultRoot,
        set_io_exit: SetIoExit,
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

    /// Process-wide Xlib setup, done once before this process's first Xlib call: XInitThreads (a
    /// monitor restarted while an old worker is still inside Xlib runs two threads in libX11) and
    /// an I/O error handler that returns for the monitor's own displays, whose exit handler then
    /// marks them lost, and hands every other display to the handler that was there before.
    /// Xlib's default I/O error handler prints and exits the process (libX11 1.8.7, observed).
    static XLIB_READY: OnceLock<bool> = OnceLock::new();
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

    impl Lib {
        /// libX11 (1.7+, for XSetIOErrorExitHandler) and libXss. The handles stay loaded for the
        /// life of the process, as Xlib expects.
        fn load() -> Option<Self> {
            let x11 = library(c"libX11.so.6")?;
            let xss = library(c"libXss.so.1")?;
            let init_threads = symbol(x11, c"XInitThreads")?;
            let set_io_error = symbol(x11, c"XSetIOErrorHandler")?;
            let open_display = symbol(x11, c"XOpenDisplay")?;
            let close_display = symbol(x11, c"XCloseDisplay")?;
            let default_root = symbol(x11, c"XDefaultRootWindow")?;
            let set_io_exit = symbol(x11, c"XSetIOErrorExitHandler")?;
            let ss_query_extension = symbol(xss, c"XScreenSaverQueryExtension")?;
            let ss_query_info = symbol(xss, c"XScreenSaverQueryInfo")?;
            // SAFETY: each symbol is cast to its documented Xlib / Xss C signature; XInitThreads
            // and XSetIOErrorHandler run once, before this process opens any display.
            unsafe {
                let ready = *XLIB_READY.get_or_init(|| {
                    let init = std::mem::transmute::<*mut c_void, InitThreads>(init_threads);
                    let set = std::mem::transmute::<*mut c_void, SetIoError>(set_io_error);
                    let threads = init() != 0;
                    PREVIOUS.get_or_init(|| set(Some(io_error)));
                    threads
                });
                if !ready {
                    return None;
                }
                Some(Self {
                    open_display: std::mem::transmute::<*mut c_void, OpenDisplay>(open_display),
                    close_display: std::mem::transmute::<*mut c_void, CloseDisplay>(close_display),
                    default_root: std::mem::transmute::<*mut c_void, DefaultRoot>(default_root),
                    set_io_exit: std::mem::transmute::<*mut c_void, SetIoExit>(set_io_exit),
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
        // SAFETY: flag is the AtomicBool the X11Source registered; it is never freed while the
        // display may still call this (closed displays first, lost ones leak it).
        unsafe { (*flag.cast::<AtomicBool>()).store(true, Ordering::Release) };
    }

    pub(in crate::cua::human_input) struct X11Source {
        lib: Lib,
        display: *mut Display,
        root: Window,
        lost: Option<Box<AtomicBool>>,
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
            let (mut event_base, mut error_base) = (0, 0);
            // SAFETY: a live display; the flag outlives it (see Drop).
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
                lost: Some(lost),
            };
            (usable && !source.is_lost()).then_some(source)
        }

        fn is_lost(&self) -> bool {
            self.lost
                .as_ref()
                .is_some_and(|l| l.load(Ordering::Acquire))
        }
    }

    impl AnySource for X11Source {
        fn seconds_since_input(&mut self) -> Option<f64> {
            if self.is_lost() {
                return None;
            }
            let mut info = XScreenSaverInfo::default();
            // SAFETY: a live display, its root window and a local XScreenSaverInfo.
            let ok = unsafe { (self.lib.ss_query_info)(self.display, self.root, &mut info) } != 0;
            (ok && !self.is_lost()).then_some(info.idle as f64 / 1000.0)
        }
    }

    impl Drop for X11Source {
        fn drop(&mut self) {
            if self.is_lost() {
                // The dead display is never closed, and its exit-handler data still points at the
                // flag: leak it (one byte per lost server) rather than leave Xlib a dangling one.
                if let Some(flag) = self.lost.take() {
                    Box::leak(flag);
                }
            } else {
                // SAFETY: the display is live and closed once, on the thread that opened it; after
                // this Xlib no longer holds the flag.
                unsafe { (self.lib.close_display)(self.display) };
            }
            let mut ours = OURS.lock().unwrap_or_else(|e| e.into_inner());
            ours.retain(|d| *d != self.display as usize);
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) mod win32 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    use super::AnySource;

    pub(in crate::cua::human_input) struct Win32Source;

    impl Win32Source {
        pub(in crate::cua::human_input) fn open() -> Option<Self> {
            let mut source = Self;
            source.seconds_since_input().map(|_| source)
        }
    }

    impl AnySource for Win32Source {
        fn seconds_since_input(&mut self) -> Option<f64> {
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
            Some(f64::from(idle_ms) / 1000.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_clock_event_may_be_either_kind() {
        assert_eq!(EITHER, &[InputKind::Keyboard, InputKind::Pointer]);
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
        let monitor = super::super::InputMonitor::start(move |at, kinds| {
            let _ = tx.send((at, kinds));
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
        assert_eq!(next(), EITHER);
        std::thread::sleep(super::super::POLL * 3); // discipline-allow: test-fixed-sleep bounded gap between two synthetic inputs
        xdotool(&["key", "shift"]);
        assert_eq!(next(), EITHER);
        // The same input is not reported twice.
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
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
