//! A person's own keyboard and pointer use while computer use runs. The monitor exists only while
//! the engine holds it (`ensure_input_monitor_locked`, dropped on stop), so nothing polls while
//! computer use is idle, and nothing listens after the monitor is dropped.
//!
//! - macOS: port of the polling path of v1
//!   apps/desktop/native/computer-use-helper/HumanInput.swift @ 916b5ccc1b2 (InputActivity,
//!   PolledKind). Each kind's newest event is read every [POLL] from the window server
//!   (CGEventSourceSecondsSinceLastEventType, HID system state), which needs no grant.
//! - Linux (X11): the MIT-SCREEN-SAVER extension's time since the last user input
//!   (XScreenSaverQueryInfo, libXss) plus XQueryPointer for the kind, both loaded at run time so
//!   a host without X still starts. Xlib would exit the process when the X server goes away; the
//!   monitor needs libX11 1.7's XSetIOErrorExitHandler to stop on its own instead, and refuses to
//!   start without it. No X display, a Wayland session (XWayland only sees X clients' input) or a
//!   missing library start nothing: `None`, reported by the caller.
//! - Windows: GetLastInputInfo (the session's last keyboard or pointer input) plus GetCursorPos
//!   and the mouse buttons' state for the kind.
//!
//! Linux and Windows report one "any input" time, so each new event's kind comes from the pointer:
//! moved or a button held is pointer, else keyboard ([AnyInputPoll]). Input the driver posts
//! itself is told apart by the screen pause from the agents' call spans (cua::leases::ScreenPause,
//! v1 agentInputLog.ts), as on macOS.

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

use super::input_log::InputKind;

mod any_input;
pub use any_input::{EITHER, linux_x11_session};

/// v1 PolledKind.interval (25 ms): short enough that a person's key and an agent's next one
/// rarely share a poll.
pub const POLL: Duration = Duration::from_millis(25);
/// Tolerance on bracketed monotonic event-time comparisons so WindowServer timer quantization
/// never re-reports the same pre-existing event while genuine new events fire on the next tick.
const POLL_SLACK_SECS: f64 = 0.005;

/// One kind's monotonic bracketed poll of its newest event (v1 PolledKind), kept free of the
/// system so it can be tested: the system keeps only each kind's newest event, so a poll reports
/// at most one.
///
/// Interval bracketing proof: sampling monotonic `before` and `after` around `seconds_since(s)`
/// bounds the true event time `E` to `[before - s, after - s]`. Keeping `latest_upper` at least
/// `start_mono` and at least `after_prev - s_prev` guarantees that an unchanged event (or any
/// event before monitor start) always satisfies `before - s <= E <= latest_upper`, regardless of
/// CoreGraphics IPC latency jitter, thread preemption, or wall-clock NTP adjustments.
#[derive(Debug, Clone, Copy)]
pub struct PolledKind {
    latest_upper: f64,
}

impl PolledKind {
    /// Initializes the baseline at monitor start (`start_mono`). Events at or before `start_mono`
    /// (or matching the newest event already present at `after_mono`) will never be reported.
    pub fn new_at(start_mono: f64, after_mono: f64, seconds_since: f64) -> Self {
        let floor = if start_mono.is_finite() {
            start_mono
        } else {
            0.0
        };
        let initial_upper =
            if seconds_since.is_finite() && seconds_since >= 0.0 && after_mono.is_finite() {
                floor.max(after_mono - seconds_since)
            } else {
                floor
            };
        Self {
            latest_upper: initial_upper,
        }
    }

    /// Evaluates one bracketed sample `(before_mono, after_mono, seconds_since)` and returns the
    /// estimated monotonic event time when a genuinely new post-start event occurred, or `None`
    /// when the event is unchanged, predates monitor start, or falls within jitter slack.
    pub fn poll_bracketed(
        &mut self,
        before_mono: f64,
        after_mono: f64,
        seconds_since: f64,
    ) -> Option<f64> {
        if !before_mono.is_finite()
            || !after_mono.is_finite()
            || !seconds_since.is_finite()
            || seconds_since < 0.0
            || after_mono < before_mono
        {
            return None;
        }
        let lower = before_mono - seconds_since;
        let upper = after_mono - seconds_since;
        if !lower.is_finite() || !upper.is_finite() || lower <= self.latest_upper + POLL_SLACK_SECS
        {
            return None;
        }
        self.latest_upper = upper;
        Some(((lower + upper) * 0.5).min(after_mono))
    }
}

/// v1 InputActivity.keyboard: keyDown (10), flagsChanged (12).
#[cfg(target_os = "macos")]
const KEYBOARD: &[u32] = &[10, 12];
/// v1 PointerTap.types: mouseMoved (5), left/right/other down (1, 3, 25), scrollWheel (22),
/// left/right/other dragged (6, 7, 27).
#[cfg(target_os = "macos")]
const POINTER: &[u32] = &[5, 1, 3, 25, 22, 6, 7, 27];

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

/// Seconds since the newest event of any of these types (HID system state).
#[cfg(target_os = "macos")]
fn seconds_since(types: &[u32]) -> f64 {
    const HID_SYSTEM_STATE: i32 = 1;
    types
        .iter()
        // SAFETY: a read-only query of the window server's event times.
        .map(|t| unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, *t) })
        .fold(f64::INFINITY, f64::min)
}

/// Seconds since the last hardware key, mouse button or scroll event, which can change what is on
/// screen. Moving the pointer cannot and does not count. None where the system does not say.
pub fn seconds_since_a_press() -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        // Left, right and other button down and up, key down and up, scroll wheel.
        const PRESSES: &[u32] = &[1, 2, 3, 4, 25, 26, 10, 11, 22];
        Some(seconds_since(PRESSES))
    }
    #[cfg(not(target_os = "macos"))]
    None
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn wall_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Polls both kinds on its own thread and reports each new event as (wall ms, kind).
pub struct InputMonitor {
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    _stop: PollStop,
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    alive: Arc<AtomicBool>,
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
pub(super) struct PollStop(pub(super) Arc<(Mutex<bool>, Condvar)>);

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
impl Drop for PollStop {
    fn drop(&mut self) {
        let (lock, wake) = &*self.0;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        wake.notify_all();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
pub(super) struct AliveGuard(pub(super) Arc<AtomicBool>);

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn polling_loop(
    stop: Arc<(Mutex<bool>, Condvar)>,
    interval: Duration,
    mut waiting: impl FnMut(),
    mut poll: impl FnMut() -> bool,
) {
    let (lock, wake) = &*stop;
    let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*stopped {
        waiting();
        let (guard, result) = wake
            .wait_timeout(stopped, interval)
            .unwrap_or_else(|e| e.into_inner());
        stopped = guard;
        if *stopped {
            break;
        }
        if result.timed_out() {
            drop(stopped);
            if !poll() {
                break;
            }
            stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl InputMonitor {
    /// True while the background polling thread is still running.
    pub fn is_alive(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
        {
            self.alive.load(Ordering::Acquire)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            false
        }
    }

    /// True when OS-level host human-input polling is implemented on this platform (it can still
    /// not start: a headless or Wayland Linux session, a missing X library).
    pub const fn is_supported() -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        ))
    }

    /// Pure platform support check for [InputMonitor::is_supported] (testable across OS targets).
    #[cfg(test)]
    pub(crate) fn is_supported_for_os(os: &str) -> bool {
        matches!(os, "macos" | "linux" | "windows")
    }

    /// Starts polling; returns `None` when OS-level human-input monitoring is unavailable on this
    /// platform or the polling thread cannot start (then nothing pauses on a person's input, which
    /// the caller reports honestly).
    #[allow(dead_code)]
    pub fn start(report: impl Fn(i64, &'static [InputKind]) + Send + 'static) -> Option<Self> {
        Self::start_while(|| true, report)
    }

    /// Starts polling and automatically exits the polling thread once `keep_running` returns
    /// `false` so idle hosts never keep a 40 Hz polling thread alive after live-control ends.
    pub fn start_while(
        keep_running: impl Fn() -> bool + Send + 'static,
        report: impl Fn(i64, &'static [InputKind]) + Send + 'static,
    ) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            any_input::start_any_input(any_input::x11::X11Source::open, keep_running, report)
                .map(|(stop, alive)| Self { _stop: stop, alive })
        }
        #[cfg(target_os = "windows")]
        {
            any_input::start_any_input(any_input::win32::Win32Source::open, keep_running, report)
                .map(|(stop, alive)| Self { _stop: stop, alive })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            let _ = (keep_running, report);
            tracing::debug!(
                target: "goat2_host::cua::human_input",
                os = std::env::consts::OS,
                "OS-level human-input monitoring is unavailable on this platform"
            );
            None
        }
        #[cfg(target_os = "macos")]
        {
            let stop = PollStop(Arc::new((Mutex::new(false), Condvar::new())));
            let alive = Arc::new(AtomicBool::new(true));
            let thread_stop = stop.0.clone();
            let thread_alive = alive.clone();
            static KINDS: [InputKind; 2] = [InputKind::Keyboard, InputKind::Pointer];
            let kinds = [(&KINDS[0], KEYBOARD), (&KINDS[1], POINTER)];
            std::thread::Builder::new()
                .name("cua-human-input".into())
                .spawn(move || {
                    let _alive_guard = AliveGuard(thread_alive);
                    let epoch = Instant::now();
                    let mut polled: Vec<(&'static InputKind, &[u32], PolledKind)> = kinds
                        .iter()
                        .map(|(kind, types)| {
                            let s = seconds_since(types);
                            let after = epoch.elapsed().as_secs_f64();
                            (*kind, *types, PolledKind::new_at(after, after, s))
                        })
                        .collect();
                    polling_loop(
                        thread_stop,
                        POLL,
                        || {},
                        || {
                            if !keep_running() {
                                return false;
                            }
                            for (kind, types, state) in polled.iter_mut() {
                                let before = epoch.elapsed().as_secs_f64();
                                let s = seconds_since(types);
                                let after = epoch.elapsed().as_secs_f64();
                                if let Some(event_mono) = state.poll_bracketed(before, after, s) {
                                    let now_ms = wall_millis();
                                    let age_ms =
                                        ((after - event_mono).max(0.0) * 1000.0).round() as i64;
                                    report(
                                        now_ms.saturating_sub(age_ms),
                                        std::slice::from_ref(*kind),
                                    );
                                }
                            }
                            true
                        },
                    );
                })
                .ok()?;
            Some(Self { _stop: stop, alive })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_stop_wakes_long_poll_wait() {
        let shared = Arc::new((Mutex::new(false), Condvar::new()));
        let stop = PollStop(shared.clone());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let thread_shared = shared.clone();
        let worker = std::thread::spawn(move || {
            polling_loop(
                thread_shared,
                Duration::from_secs(5),
                || {
                    ready_tx.send(()).unwrap();
                },
                || panic!("unexpected poll"),
            );
            done_tx.send(()).unwrap();
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(shared.0.lock().unwrap());
        drop(stop);
        done_rx
            .recv_timeout(Duration::from_millis(50))
            .expect("worker did not wake");
        worker.join().unwrap();
    }

    #[test]
    fn polling_loop_exits_promptly_when_poll_returns_false() {
        let shared = Arc::new((Mutex::new(false), Condvar::new()));
        let _stop = PollStop(shared.clone());
        let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ticks_worker = ticks.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            polling_loop(
                shared,
                Duration::from_millis(5),
                || {},
                move || ticks_worker.fetch_add(1, Ordering::SeqCst) < 1,
            );
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("polling_loop did not stop when poll returned false");
        worker.join().unwrap();
        assert_eq!(ticks.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn platform_support_covers_the_three_desktop_oses() {
        assert!(InputMonitor::is_supported_for_os("macos"));
        assert!(InputMonitor::is_supported_for_os("windows"));
        assert!(InputMonitor::is_supported_for_os("linux"));
        assert!(!InputMonitor::is_supported_for_os("freebsd"));
        assert_eq!(
            InputMonitor::is_supported(),
            cfg!(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "windows"
            ))
        );
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    #[test]
    fn unsupported_os_monitor_returns_none_honestly_without_spawning_polling_thread() {
        #[cfg(target_os = "linux")]
        fn monitor_threads() -> usize {
            std::fs::read_dir("/proc/self/task")
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| {
                    std::fs::read_to_string(entry.path().join("comm"))
                        .is_ok_and(|name| name.trim() == "cua-human-input")
                })
                .count()
        }
        #[cfg(target_os = "linux")]
        let before = monitor_threads();
        assert!(
            InputMonitor::start(|_, _| {}).is_none(),
            "non-macOS InputMonitor::start must return None honestly when OS polling is unavailable"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(monitor_threads(), before);
    }

    /// v1 ComputerUseHelperInput.test.ts: an event before the start, or read twice, is not
    /// reported; each later newest event is, once.
    #[test]
    fn a_kind_reports_each_new_newest_event_once() {
        let mut kind = PolledKind::new_at(100.0, 100.0, 2.0);
        // Pre-start event (E = 98.0) is never reported.
        assert_eq!(kind.poll_bracketed(100.025, 100.026, 2.0255), None);
        // Event within 5 ms slack of start is ignored.
        assert_eq!(kind.poll_bracketed(100.025, 100.026, 0.022), None);
        // Genuine post-start event at E = 101.0 is reported once.
        let first = kind
            .poll_bracketed(101.010, 101.011, 0.0105)
            .expect("new post-start event");
        assert!((first - 101.0).abs() < 0.002);
        // Re-reading the same event E = 101.0 is ignored.
        assert_eq!(kind.poll_bracketed(101.035, 101.036, 0.0355), None);
        // Non-finite / negative / inverted brackets are ignored.
        assert_eq!(kind.poll_bracketed(101.1, 101.2, f64::NAN), None);
        assert_eq!(kind.poll_bracketed(101.1, 101.2, f64::INFINITY), None);
        assert_eq!(kind.poll_bracketed(101.1, 101.2, -0.1), None);
        assert_eq!(kind.poll_bracketed(101.2, 101.1, 0.01), None);
        // Subsequent genuine event at E = 102.5 is reported once.
        let second = kind
            .poll_bracketed(102.520, 102.521, 0.0205)
            .expect("second post-start event");
        assert!((second - 102.5).abs() < 0.002);
    }

    #[test]
    fn polled_kind_ignores_ipc_latency_jitter_and_pre_start_events() {
        // Reproduces live macOS false-positive pause: cold initial CGEventSource query took 5 ms
        // (start=10.000, after=10.005, s=2.005 -> pre-existing event E=8.000); warm tick 1 took
        // 0.1 ms (before=10.025, after=10.0251, s=2.0251 -> same unchanged event E=8.000).
        // Old unbracketed wall-clock subtraction saw (10.025 - 2.0251) - (10.000 - 2.005) = +4.9 ms
        // > 1 ms slack and falsely fired!
        let mut kind = PolledKind::new_at(10.005, 10.005, 2.005);
        assert_eq!(
            kind.poll_bracketed(10.025, 10.0251, 2.0251),
            None,
            "cold-vs-warm IPC latency drop must not re-report pre-start event"
        );
        // A 50 ms preempted poll on a new event E=10.040 has lower=9.990 <= 10.005 so it does not
        // speculatively fire, and the very next warm poll (25 ms later) detects E=10.040 once.
        assert_eq!(kind.poll_bracketed(10.050, 10.100, 0.060), None);
        let fired = kind
            .poll_bracketed(10.125, 10.1251, 0.0851)
            .expect("genuine post-start event E=10.040 fires on warm poll");
        assert!((fired - 10.040).abs() < 0.002);
        // Subsequent polls of that same E=10.040 (even after another jittery poll) must not re-fire.
        assert_eq!(
            kind.poll_bracketed(10.150, 10.1501, 0.1101),
            None,
            "subsequent warm poll must not re-report E=10.040"
        );
    }
}
