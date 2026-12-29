//! RAII lifecycle, permission-guide, secure-input, in-flight and native overlay guards.

use super::*;

/// Closes a shown guide however the wait ends, also when the call's future is dropped (Stop,
/// the cell's deadline: H3b review P2-2): the close then runs on its own task.
pub(super) struct ShownGuide {
    pub(super) guide: Arc<dyn PermissionGuide>,
    pub(super) id: Option<String>,
}

impl ShownGuide {
    /// Keep `id` as the shown guide; the previous one is closed on its own task, so a drop
    /// in the middle can never leave it open (H3b light check P3-1).
    pub(super) fn replace(&mut self, id: Option<String>) {
        let old = std::mem::replace(&mut self.id, id);
        drop(ShownGuide {
            guide: self.guide.clone(),
            id: old,
        });
    }
}

impl Drop for ShownGuide {
    fn drop(&mut self) {
        if let Some(id) = self.id.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let guide = self.guide.clone();
            runtime.spawn(async move { guide.close(&id).await });
        }
    }
}

/// Watches secure input for the whole length of a capture or tree read: a thread polls it every
/// 5 ms from before the driver is asked until the watch is read (or dropped with a cancelled
/// call), so a secure field focused for a moment between the checks before and after still drops
/// the result. Reported turn-ons are also latched by count, so one that came and went between two
/// samples is never missed; the macOS system flag has no such report and is only polled.
pub(super) struct SecureWatch {
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The turn-on counter and its value when the watch started.
    pub(super) rises: Option<(Arc<std::sync::atomic::AtomicU64>, u64)>,
}

impl SecureWatch {
    #[cfg(any(target_os = "macos", test))]
    pub(super) const POLL: Duration = Duration::from_millis(5);

    #[cfg(test)]
    pub(super) fn start(probe: fn() -> bool) -> Self {
        Self::start_latched(probe, None)
    }

    /// Passive latch without a 200 Hz background thread, used on platforms where OS-level
    /// `secure_input_active()` is always `false` and driver-reported secure input is tracked
    /// atomically via `rises` + start/finish probes.
    #[cfg_attr(any(target_os = "macos", test), allow(dead_code))]
    pub(super) fn start_latched_passive(
        initial_active: bool,
        rises: Option<Arc<std::sync::atomic::AtomicU64>>,
    ) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let rises = rises.map(|counter| {
            let at = counter.load(Ordering::SeqCst);
            (counter, at)
        });
        Self {
            stop: std::sync::Arc::new(AtomicBool::new(true)),
            seen: std::sync::Arc::new(AtomicBool::new(initial_active)),
            rises,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn start_latched(
        probe: impl Fn() -> bool + Send + Sync + 'static,
        rises: Option<Arc<std::sync::atomic::AtomicU64>>,
    ) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let rises = rises.map(|counter| {
            let at = counter.load(Ordering::SeqCst);
            (counter, at)
        });
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let seen = std::sync::Arc::new(AtomicBool::new(probe()));
        let (thread_stop, thread_seen) = (stop.clone(), seen.clone());
        let spawned = std::thread::Builder::new()
            .name("cua-secure-watch".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    if probe() {
                        thread_seen.store(true, Ordering::Release);
                    }
                    std::thread::sleep(Self::POLL);
                }
            });
        if spawned.is_err() {
            // No watcher means no proof: the frame is refused.
            seen.store(true, Ordering::Release);
        }
        Self { stop, seen, rises }
    }

    /// Stops the watch; true when secure input was on at any sample, including a last one now,
    /// or was reported on at any moment since the watch started.
    pub(super) fn finish(self, probe: impl FnOnce() -> bool) -> bool {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::Release);
        let reported_on = self
            .rises
            .as_ref()
            .is_some_and(|(counter, at)| counter.load(Ordering::SeqCst) != *at);
        self.seen.load(Ordering::Acquire) || reported_on || probe()
    }
}

/// One agent input call's span in the screen pause, ended when dropped.
pub(super) struct CallSpan {
    pub(super) pause: Arc<std::sync::Mutex<ScreenPause>>,
    pub(super) owner: String,
    pub(super) call: String,
    pub(super) window_yield: Arc<super::window_yield::WindowYield>,
}

impl Drop for CallSpan {
    fn drop(&mut self) {
        self.window_yield.end_open(&self.call);
        self.pause
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_input_ended(&self.owner, &self.call, now_ms());
    }
}

impl Drop for SecureWatch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Tracks an active computer-use driver call so the fd 3 Esc listener ignores routine Esc
/// presses when computer use is idle and immediately halts in-flight calls when active.
pub(super) struct InFlightGuard {
    pub(super) counter: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    pub(super) thread: ThreadId,
    pub(super) activity: ActivityHandle,
}

impl InFlightGuard {
    pub(super) fn enter(
        counter: &Arc<std::sync::atomic::AtomicUsize>,
        threads: &Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
        thread: ThreadId,
        activity: ActivityHandle,
    ) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_insert(0) += 1;
        activity.publish();
        Self {
            counter: counter.clone(),
            threads: threads.clone(),
            thread,
            activity,
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.counter
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = threads.get_mut(&self.thread) {
            if *count <= 1 {
                threads.remove(&self.thread);
            } else {
                *count -= 1;
            }
        }
        drop(threads);
        self.activity.publish();
    }
}

/// RAII guard that holds `NativeOverlayBridge::capturing > 0` across a screenshot capture
/// so no concurrent `CursorPhaseEvent` or settings redraw can overtake the capture hide on fd 3.
///
/// Fail closed: the overlay comes back only through `finish_and_send`, which the observe path
/// calls after the capture settled AND `SecureWatch` + `evaluate_capture_privacy` returned
/// `Allowed`. Every other exit (`suppress`, `abort_hide_unconfirmed`, or dropping the guard
/// when a task cancels mid-hide or mid-capture) leaves the capture window without a redraw,
/// clears the bridge's active owner and sends an explicit hide; a drop after `get_window_state`
/// was dispatched also marks `capture_cancel_dirty` so the overlay stays redacted until the
/// unsettled driver is shut down.
pub(super) struct CaptureOverlayGuard {
    pub(super) bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    pub(super) active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    pub(super) capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    pub(super) finished: bool,
    pub(super) hide_confirmed: bool,
    pub(super) capture_started: bool,
}

impl CaptureOverlayGuard {
    pub(super) fn enter_and_enqueue(
        bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
        active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
        capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
        driver: &CuaDriver,
    ) -> (Self, PendingOverlayWait, Value) {
        let mut guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let (hide_cmd, _was_visible) = guard.begin_capture();
        let wait = driver.enqueue_overlay_wait(hide_cmd.clone());
        drop(guard);
        (
            Self {
                bridge,
                active_kill,
                capture_cancel_dirty,
                finished: false,
                hide_confirmed: false,
                capture_started: false,
            },
            wait,
            hide_cmd,
        )
    }

    pub(super) fn mark_hide_confirmed(&mut self) {
        self.hide_confirmed = true;
    }

    /// Called right before `get_window_state` is dispatched.
    pub(super) fn mark_capture_started(&mut self) {
        self.capture_started = true;
    }

    /// Leaves the capture window without a redraw and without a privacy hide (the driver is
    /// being dropped, which resets the bridge anyway).
    pub(super) fn disarm_without_restore(mut self) {
        self.finished = true;
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_capture(!self.hide_confirmed);
    }

    /// The helper did not confirm the capture hide: the panel may still be on screen.
    pub(super) fn abort_hide_unconfirmed(mut self) {
        self.finished = true;
        Self::suppress_bridge(&self.bridge, &self.active_kill, true, "capture");
    }

    /// Leaves the capture window and keeps the overlay hidden (capture error, privacy refusal).
    pub(super) fn suppress(mut self, reason: &'static str) {
        self.finished = true;
        Self::suppress_bridge(
            &self.bridge,
            &self.active_kill,
            !self.hide_confirmed,
            reason,
        );
    }

    pub(super) fn suppress_bridge(
        bridge: &std::sync::Mutex<NativeOverlayBridge>,
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        hide_unconfirmed: bool,
        reason: &str,
    ) {
        let mut bridge = bridge.lock().unwrap_or_else(|e| e.into_inner());
        // Clear first: cancel_capture(true) then records that the panel may still be visible.
        bridge.clear_active_for_suppression();
        bridge.cancel_capture(hide_unconfirmed);
        hide_active_overlay_with_reason(active_kill, reason);
    }

    /// Restores the overlay after the picture was allowed; the caller has already checked that
    /// no overlay suppression applies.
    pub(super) fn finish_and_send(
        mut self,
        read_config: impl FnOnce() -> HostCursorConfig,
        driver: &CuaDriver,
    ) -> bool {
        self.finished = true;
        let mut guard = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
        let config = read_config();
        if let Some(cmd) = guard.end_capture(&config) {
            driver.send_overlay(cmd);
            true
        } else {
            false
        }
    }
}

impl Drop for CaptureOverlayGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if self.capture_started {
            self.capture_cancel_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Self::suppress_bridge(
            &self.bridge,
            &self.active_kill,
            !self.hide_confirmed,
            "capture_cancelled",
        );
    }
}

/// RAII guard that records the active input tool verb on `NativeOverlayBridge` and clears it
/// when the input call completes or is cancelled.
pub(super) struct OverlayToolGuard {
    pub(super) bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    pub(super) thread: ThreadId,
    pub(super) target_id: String,
}

impl Drop for OverlayToolGuard {
    fn drop(&mut self) {
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_target_tool(&self.thread, &self.target_id, None);
    }
}

/// RAII drop guard armed when `send_input_raw` transitions the native overlay to `"acting"`.
/// Disarmed on normal completion (which transitions directly to `"resting"`), and on early
/// drop/cancellation sends `"resting"` (or `"hide"` if emergency-stopped/paused/locked, stop
/// fenced or capture-cancel dirty) via `active_kill`'s `overlay_tx` without needing to acquire
/// `inner`.
pub(super) struct OverlayActingGuard {
    pub(super) armed: bool,
    pub(super) active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    pub(super) pause: Arc<std::sync::Mutex<ScreenPause>>,
    pub(super) session_locked: Arc<std::sync::atomic::AtomicBool>,
    pub(super) capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    pub(super) unconfirmed_stop_fenced: Arc<std::sync::atomic::AtomicBool>,
    /// Secure input probe (a password field is focused somewhere): sampled at drop time.
    pub(super) secure_input: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(super) resting_command: Value,
}

impl OverlayActingGuard {
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OverlayActingGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (emergency_stopped, paused) = {
            let pause = self.pause.lock().unwrap_or_else(|e| e.into_inner());
            (pause.is_emergency_stopped(), pause.is_paused())
        };
        let locked = self
            .session_locked
            .load(std::sync::atomic::Ordering::Acquire);
        let redacted = self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
            || self
                .unconfirmed_stop_fenced
                .load(std::sync::atomic::Ordering::Acquire);
        if let Some(kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if emergency_stopped {
                kill.send_overlay_hide();
            } else if locked {
                kill.send_overlay_hide_with_reason("screen_locked");
            } else if paused {
                kill.send_overlay_hide_with_reason("human_input");
            } else if redacted {
                kill.send_overlay_hide_with_reason("capture_cancelled");
            } else if (self.secure_input)() {
                kill.send_overlay_hide_with_reason("secure_input");
            } else {
                kill.send_overlay_command(self.resting_command.clone());
            }
        }
    }
}

#[cfg(test)]
mod passive_watch_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn passive_secure_watch_catches_initial_rises_and_finish_without_spawning_thread() {
        let rises = Arc::new(AtomicU64::new(0));
        let quiet = SecureWatch::start_latched_passive(false, Some(rises.clone()));
        assert!(!quiet.finish(|| false));

        let rises = Arc::new(AtomicU64::new(0));
        let latched = SecureWatch::start_latched_passive(false, Some(rises.clone()));
        rises.fetch_add(1, Ordering::SeqCst);
        assert!(latched.finish(|| false));

        let initial = SecureWatch::start_latched_passive(true, None);
        assert!(initial.finish(|| false));

        let end_probe = SecureWatch::start_latched_passive(false, None);
        assert!(end_probe.finish(|| true));
    }
}
