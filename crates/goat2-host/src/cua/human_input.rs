//! A person's own keyboard and pointer use while computer use runs: port of the polling path of
//! v1 apps/desktop/native/computer-use-helper/HumanInput.swift @ 916b5ccc1b2 (InputActivity,
//! PolledKind). Each kind's newest event is read every [POLL] from the window server
//! (CGEventSourceSecondsSinceLastEventType, HID system state), which needs no grant; v1 used the
//! same polling for the keyboard, and for the pointer when it could not make a listen-only tap.
//! The driver's own background input does not pass through the HID system; anything else it
//! posts is told apart by the screen pause from the agents' call spans (cua::leases::ScreenPause,
//! v1 agentInputLog.ts). Nothing listens after the monitor is dropped.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::input_log::InputKind;

/// v1 PolledKind.interval (25 ms): short enough that a person's key and an agent's next one
/// rarely share a poll.
pub const POLL: Duration = Duration::from_millis(25);

/// One kind's poll of its newest event (v1 PolledKind), kept free of the system so it can be
/// tested: the system keeps only each kind's newest event, so a poll reports at most one.
#[derive(Debug, Clone, Copy)]
pub struct PolledKind {
    latest: f64,
}

impl PolledKind {
    /// Whatever happened before the monitor started is no one's concern here.
    pub fn new(newest_at_start: f64) -> Self {
        Self {
            latest: newest_at_start,
        }
    }

    /// The time to report for the kind's newest event, or None when it was already reported.
    pub fn poll(&mut self, newest: f64) -> Option<f64> {
        // A millisecond of slack: the same event read twice must not count as a new one.
        if !newest.is_finite() || newest <= self.latest + 0.001 {
            return None;
        }
        self.latest = newest;
        Some(newest)
    }
}

/// v1 InputActivity.keyboard: keyDown (10), flagsChanged (12).
const KEYBOARD: &[u32] = &[10, 12];
/// v1 PointerTap.types: mouseMoved (5), left/right/other down (1, 3, 25), scrollWheel (22),
/// left/right/other dragged (6, 7, 27).
const POINTER: &[u32] = &[5, 1, 3, 25, 22, 6, 7, 27];

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

/// Seconds since the newest event of any of these types (HID system state); infinite off macOS.
fn seconds_since(types: &[u32]) -> f64 {
    #[cfg(target_os = "macos")]
    {
        const HID_SYSTEM_STATE: i32 = 1;
        types
            .iter()
            // SAFETY: a read-only query of the window server's event times.
            .map(|t| unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, *t) })
            .fold(f64::INFINITY, f64::min)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = types;
        f64::INFINITY
    }
}

fn wall_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Polls both kinds on its own thread and reports each new event as (wall ms, kind).
pub struct InputMonitor {
    stop: Arc<AtomicBool>,
}

impl InputMonitor {
    /// Starts polling; None when the thread cannot start (then nothing pauses on a person's
    /// input, which the caller reports).
    pub fn start(report: impl Fn(i64, InputKind) + Send + 'static) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let kinds = [
            (InputKind::Keyboard, KEYBOARD),
            (InputKind::Pointer, POINTER),
        ];
        std::thread::Builder::new()
            .name("cua-human-input".into())
            .spawn(move || {
                let now = wall_seconds();
                let mut polled: Vec<(InputKind, &[u32], PolledKind)> = kinds
                    .iter()
                    .map(|(kind, types)| {
                        (*kind, *types, PolledKind::new(now - seconds_since(types)))
                    })
                    .collect();
                while !thread_stop.load(Ordering::Acquire) {
                    std::thread::sleep(POLL);
                    let now = wall_seconds();
                    for (kind, types, state) in polled.iter_mut() {
                        if let Some(at) = state.poll(now - seconds_since(types)) {
                            report((at * 1000.0) as i64, *kind);
                        }
                    }
                }
            })
            .ok()?;
        Some(Self { stop })
    }
}

impl Drop for InputMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// v1 ComputerUseHelperInput.test.ts: an event before the start, or read twice, is not
    /// reported; each later newest event is, once.
    #[test]
    fn a_kind_reports_each_new_newest_event_once() {
        let mut kind = PolledKind::new(100.0);
        assert_eq!(kind.poll(99.0), None);
        assert_eq!(kind.poll(100.0005), None);
        assert_eq!(kind.poll(101.0), Some(101.0));
        assert_eq!(kind.poll(101.0), None);
        assert_eq!(kind.poll(f64::NAN), None);
        assert_eq!(kind.poll(f64::INFINITY), None);
        assert_eq!(kind.poll(102.5), Some(102.5));
    }
}
