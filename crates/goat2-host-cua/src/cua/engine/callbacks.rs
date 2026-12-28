//! Driver callbacks, embedded daemon stop and human input signals, activity, session lock and cursor hub wiring.

use super::*;

/// Where the helper's physical Esc tap stands (NEW-P1-ESC). The desktop shell drops its bare
/// global Escape (which also fires on the Esc the driver synthesizes) while
/// `escape_tap_available` is true, so through a helper that flag must mean a tap that is running
/// now: the helper's `{"escapeTap": true}` frame on the overlay channel of the current driver
/// start. The hello's and the probes' `inputMonitoring` is a permission
/// (`CGPreflightListenEventAccess`) and `CGEvent.tapCreate` can still fail, so they never set it.
/// A helper older than the frame never reports one, so the flag stays false and the desktop keeps
/// its bare Escape fallback.
pub(super) struct HelperEscapeTap {
    /// The tap state comes from a helper's overlay channel (else the host-process rules apply).
    helper_mode: std::sync::atomic::AtomicBool,
    /// The last Input Monitoring permission a helper reported, so a newly granted one arms a single
    /// driver restart that makes the next helper start its tap.
    permission: std::sync::atomic::AtomicBool,
    /// The driver start whose overlay channel may report; an older channel's frames and close are
    /// ignored. Held while such a report writes `escape_tap_available`, so a closing old channel
    /// never overwrites a newer channel's report.
    epoch: std::sync::Mutex<u64>,
}

impl HelperEscapeTap {
    pub(super) fn new(helper_mode: bool) -> Self {
        Self {
            helper_mode: std::sync::atomic::AtomicBool::new(helper_mode),
            permission: std::sync::atomic::AtomicBool::new(false),
            epoch: std::sync::Mutex::new(0),
        }
    }

    pub(super) fn helper_mode(&self) -> bool {
        self.helper_mode.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn set_helper_mode(&self, through_helper: bool) {
        self.helper_mode
            .store(through_helper, std::sync::atomic::Ordering::SeqCst);
    }

    /// Records a helper's permission without arming a restart (its own start's hello).
    pub(super) fn record_permission(&self, granted: bool) {
        self.permission
            .store(granted, std::sync::atomic::Ordering::SeqCst);
    }

    fn epoch(&self) -> std::sync::MutexGuard<'_, u64> {
        self.epoch.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl CuaAppEngine {
    /// The overlay-channel tap reporter for the driver about to start. Each call begins a new
    /// channel epoch: through a helper the tap counts as gone until this start's channel reports
    /// `escapeTap: true`, and an older channel's frames and close no longer count. A report sets
    /// `escape_tap_available` and publishes it; it never arms a driver restart (the helper that
    /// reports already runs its tap). The channel's close reports false.
    pub(super) fn helper_escape_tap_reporter(&self) -> crate::cua::driver::EscapeTapCallback {
        let state = self.helper_escape_tap.clone();
        let epoch = {
            let mut current = state.epoch();
            *current += 1;
            if state.helper_mode() {
                self.escape_tap_available
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
            *current
        };
        self.publish_activity();
        let tap = self.escape_tap_available.clone();
        let activity = self.activity_handle();
        Arc::new(move |live: bool| {
            {
                let current = state.epoch();
                if *current != epoch {
                    return;
                }
                if live {
                    // Only a GOAT helper reports a tap, and it made it with Input Monitoring.
                    state.set_helper_mode(true);
                    state
                        .permission
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                } else if !state.helper_mode() {
                    return;
                }
                tap.store(live, std::sync::atomic::Ordering::SeqCst);
            }
            tracing::info!(
                target: "goat2_host::cua::engine",
                live,
                "helper escape tap reported"
            );
            activity.publish();
        })
    }

    /// A helper's Input Monitoring permission from its hello, a grants check or a status probe.
    /// Permission is no running tap, so it never makes `escape_tap_available` true. A missing
    /// permission means no tap can run, so the flag drops to false. A newly granted permission
    /// while no tap runs arms one driver restart so the next helper starts its tap (`DF-705`).
    pub(super) fn note_helper_input_monitoring(&self, granted: bool) {
        self.helper_escape_tap.set_helper_mode(true);
        let prev = self
            .helper_escape_tap
            .permission
            .swap(granted, std::sync::atomic::Ordering::SeqCst);
        if !granted {
            {
                let _epoch = self.helper_escape_tap.epoch();
                self.escape_tap_available
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
            self.publish_activity();
            return;
        }
        if !prev
            && !self
                .escape_tap_available
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.restart_driver
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.invalidate_readiness();
        }
    }

    /// Builds the `on_emergency_stop` and `on_human_input` callbacks shared by `McpStdio` helper
    /// channels and `EmbeddedDaemon` transport paths (`DF-705`, `WL-106`/`WL-207`), and the
    /// helper's Esc tap reporter for the driver start they are built for.
    pub(super) fn build_driver_callbacks(&self) -> DriverCallbacks {
        let stop_handle = self.stop_handle();
        let in_flight_calls = self.in_flight_calls.clone();
        let pending_approval_count = self.pending_approval_count.clone();
        let activity_estop = self.activity_handle();
        let on_emergency_stop: crate::cua::driver::EmergencyStopCallback =
            Arc::new(move |reason: String| {
                let in_flight = in_flight_calls.load(std::sync::atomic::Ordering::Acquire) > 0;
                let (has_session, within_lease) = activity_estop.has_live_session_or_lease();
                let has_pending_approval =
                    pending_approval_count.load(std::sync::atomic::Ordering::Acquire) > 0;
                if !in_flight && !within_lease && !has_session && !has_pending_approval {
                    tracing::debug!(
                        target: "goat2_host::cua::engine",
                        reason = %reason,
                        "ignoring helper/daemon personStop while computer use is idle"
                    );
                    return;
                }
                let (_now, normalized, newly_stopped, inflight_threads) =
                    stop_handle.trigger_emergency_stop_now(&reason);
                let cleanup = stop_handle.clone();
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        crate::cua::helper::HelperServiceManager::global()
                            .abort_all_recordings(&normalized)
                            .await;
                        let halted = {
                            let mut locked = cleanup.inner.lock().await;
                            let _ = locked.active_recordings.take_active();
                            locked.snapshot_deltas.clear();
                            locked.ephemeral_frames.purge_all();
                            cleanup
                                .finish_cleanup_locked(&mut locked, inflight_threads)
                                .await
                        };
                        if newly_stopped {
                            cleanup
                                .record_emergency_stop_for(&halted, &normalized)
                                .await;
                        }
                    });
                }
            });
        let pause_hi = self.pause.clone();
        let in_flight_hi = self.in_flight_calls.clone();
        let activity_hi = self.activity_handle();
        let cursor_phases_hi = self.cursor_phases.clone();
        let active_cursor_targets_hi = self.active_cursor_targets.clone();
        let active_kill_hi = self.active_kill.clone();
        let overlay_bridge_hi = self.overlay_bridge.clone();
        let live_frames_signal_hi = self.live_frames_signal.clone();
        let live_control_state_hi = self.live_control_state.clone();
        let window_yield_hi = self.window_yield.clone();
        let on_human_input: crate::cua::driver::HumanInputCallback = Arc::new(move |at, kind| {
            let has_live_lease = live_control_state_hi.has_any_lease();
            if !ORDINARY_INPUT_PAUSES && !has_live_lease {
                return;
            }
            let now = now_ms();
            let in_flight = in_flight_hi.load(std::sync::atomic::Ordering::Acquire) > 0;
            let (_, within_lease) = activity_hi.has_live_session_or_lease();
            if !within_lease && !in_flight && !has_live_lease {
                return;
            }
            let noted = {
                let mut pause = pause_hi.lock().unwrap_or_else(|e| e.into_inner());
                let judged = pause.human_input(now, &[(at, kind)]);
                if judged == crate::cua::leases::HumanInput::Paused {
                    window_yield_hi.note_human(super::window_yield::human_kind(kind));
                    true
                } else {
                    false
                }
            };
            if noted {
                // Privacy Rule 4: local desktop human input ALWAYS wins over remote live view.
                live_control_state_hi.revoke_remote();
                pause_all_cursors_with(
                    &cursor_phases_hi,
                    &active_cursor_targets_hi,
                    CursorHideReason::HumanInput,
                );
                let mut bridge = overlay_bridge_hi.lock().unwrap_or_else(|e| e.into_inner());
                bridge.clear_active_for_suppression();
                hide_active_overlay_with_reason(&active_kill_hi, "human_input");
                live_frames_signal_hi.bump();
            }
        });
        DriverCallbacks {
            on_emergency_stop: Some(on_emergency_stop),
            on_human_input: Some(on_human_input),
            on_escape_tap: Some(self.helper_escape_tap_reporter()),
        }
    }

    /// Triggers the active `EmbeddedDaemon` emergency-stop callback (or fails closed directly via
    /// `self.stop_handle()` when `self.embedded_callbacks` is `None`), respecting the
    /// active/pending-approval guard. Returns `true` when emergency stop was triggered
    /// (`WL-106`/`WL-207`).
    pub fn trigger_embedded_daemon_emergency_stop(&self, reason: &str) -> bool {
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (has_session, within_lease) = self.activity_handle().has_live_session_or_lease();
        let has_pending_approval = self
            .pending_approval_count
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        if !in_flight && !within_lease && !has_session && !has_pending_approval {
            tracing::debug!(
                target: "goat2_host::cua::engine",
                reason = %reason,
                "ignoring helper/daemon personStop while computer use is idle"
            );
            return false;
        }
        let cb = self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|c| c.on_emergency_stop.clone());
        if let Some(cb) = cb {
            cb(reason.to_owned());
            return true;
        }
        // Fail closed even when `embedded_callbacks` is `None` (e.g., pending approval before
        // driver spawn or after a transport drop): stop directly via `self.stop_handle()`.
        let stop_handle = self.stop_handle();
        let (_now, normalized, newly_stopped, inflight_threads) =
            stop_handle.trigger_emergency_stop_now(reason);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let halted = {
                    let mut locked = stop_handle.inner.lock().await;
                    stop_handle
                        .finish_cleanup_locked(&mut locked, inflight_threads)
                        .await
                };
                if newly_stopped {
                    stop_handle
                        .record_emergency_stop_for(&halted, &normalized)
                        .await;
                }
            });
        }
        true
    }

    /// Reports a human-input event into the active `EmbeddedDaemon` `on_human_input` callback
    /// (or handles it directly when `self.embedded_callbacks` is `None`), returning `true` when
    /// processed (`WL-106`/`WL-207`).
    pub fn report_embedded_daemon_human_input(
        &self,
        at: i64,
        kind: Option<crate::cua::input_log::InputKind>,
    ) -> bool {
        let cb = self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|c| c.on_human_input.clone());
        if let Some(cb) = cb {
            cb(at, kind);
            return true;
        }
        let has_live_lease = self.live_control_state.has_any_lease();
        if !ORDINARY_INPUT_PAUSES && !has_live_lease {
            return false;
        }
        let now = now_ms();
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (_, within_lease) = self.activity_handle().has_live_session_or_lease();
        if !within_lease && !in_flight && !has_live_lease {
            return false;
        }
        let _ = self.ingest_person_input(now, at, kind);
        true
    }

    /// Inspects an `EmbeddedDaemon` driver reply envelope for embedded safety signals
    /// (`personStop`, `emergency_stopped`, `aborted_by_user`, `humanInput`) and dispatches them.
    /// Returns `true` when a hard stop signal (`personStop` / `emergency_stopped` /
    /// `aborted_by_user`) was present in `structuredContent` (even when `isError` is `false`).
    pub(super) fn dispatch_embedded_daemon_signals_for_driver(
        &self,
        driver: &CuaDriver,
        envelope: &Value,
    ) -> bool {
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return false;
        }
        let Some(structured) = envelope
            .get("result")
            .and_then(|r| r.get("structuredContent"))
        else {
            return false;
        };
        let mut stopped = false;
        if let Some(person_stop) = structured
            .get("personStop")
            .filter(|v| !v.is_null() && v.as_bool() != Some(false))
        {
            let reason = person_stop
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(EMERGENCY_STOP_ESC_REASON);
            let _ = self.trigger_embedded_daemon_emergency_stop(reason);
            stopped = true;
        } else if matches!(
            structured
                .get("refusal")
                .and_then(|r| r.get("code"))
                .or_else(|| structured.get("code"))
                .and_then(Value::as_str),
            Some("emergency_stopped" | "aborted_by_user" | "input_cancelled")
        ) {
            let _ = self.trigger_embedded_daemon_emergency_stop(EMERGENCY_STOP_ESC_REASON);
            stopped = true;
        }
        if let Some(hi) = structured.get("humanInput") {
            let at = hi.get("at").and_then(Value::as_i64).unwrap_or_else(now_ms);
            let kind = match hi.get("kind").and_then(Value::as_str) {
                Some("keyboard") => Some(crate::cua::input_log::InputKind::Keyboard),
                Some("pointer") => Some(crate::cua::input_log::InputKind::Pointer),
                _ => None,
            };
            let _ = self.report_embedded_daemon_human_input(at, kind);
        }
        if let Some(secure_active) = structured
            .get("secureInput")
            .or_else(|| structured.get("secure_input_active"))
            .or_else(|| structured.get("secureField"))
            .and_then(Value::as_bool)
        {
            self.set_helper_secure_input_active(secure_active);
        }
        stopped
    }

    pub(super) fn dispatch_embedded_daemon_signals(&self, inner: &Inner, envelope: &Value) -> bool {
        inner
            .driver
            .as_ref()
            .is_some_and(|d| self.dispatch_embedded_daemon_signals_for_driver(d, envelope))
    }

    /// Attaches the host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn with_cursor_phases(self, phases: ScreenCursorPhases) -> Self {
        self.set_cursor_phases(phases);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn record_test_lease(&self, thread: &ThreadId) {
        let mut inner = self.inner.lock().await;
        inner.leases.record_use(
            thread,
            &AppNeed::App {
                pid: 42,
                window_id: 7,
                app: Some("com.apple.TextEdit".into()),
            },
            now_ms(),
        );
    }

    pub(super) fn activity_handle(&self) -> ActivityHandle {
        ActivityHandle {
            in_flight_calls: self.in_flight_calls.clone(),
            in_flight_threads: self.in_flight_threads.clone(),
            session_expiries: self.session_expiries.clone(),
            lease_expiries: self.lease_expiries.clone(),
            active_until: self.active_until.clone(),
            pause: self.pause.clone(),
            session_locked: self.session_locked.clone(),
            settings: self.settings.clone(),
            enabled_default: self.enabled_default.clone(),
            escape_tap_available: self.escape_tap_available.clone(),
            desk: self.desk.clone(),
            activity_tx: self.activity_tx.clone(),
            expiry_task: self.activity_expiry_task.clone(),
            live_frames_signal: self.live_frames_signal.clone(),
            foreground: self.foreground_mark.clone(),
        }
    }

    pub(super) fn publish_activity(&self) {
        self.activity_handle().publish();
    }

    /// Invalidates the cached readiness answer so the next check probes live.
    pub fn invalidate_readiness(&self) {
        *self.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn is_session_locked(&self) -> bool {
        self.session_locked
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// The window the agent holds in front, for the desktop shell's stage.
    pub fn watch_foreground(&self) -> tokio::sync::watch::Receiver<Option<ForegroundWindow>> {
        self.foreground_mark.subscribe()
    }

    /// Live snapshot of computer-use activity and safety state.
    pub fn cua_activity_state(&self) -> CuaActivityState {
        self.activity_handle().snapshot()
    }

    /// Subscribes to live computer-use activity and safety state transitions.
    pub fn watch_cua_activity(&self) -> tokio::sync::watch::Receiver<CuaActivityState> {
        self.publish_activity();
        self.activity_tx.subscribe()
    }

    /// Handles OS session lock / unlock (or wake / user-did-become-active) transitions.
    /// Always invalidates the readiness cache; on lock halts active sessions gracefully
    /// (`SIGTERM`-first so `HeldJournal` releases modifiers); on unlock never lifts an explicit
    /// human emergency stop and never overwrites helper Input Monitoring with host-process TCC.
    pub async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        tracing::info!(
            target: "goat2_host::cua::engine",
            locked,
            reasons = ?reasons,
            "computer use session lock transition"
        );
        self.invalidate_readiness();
        if locked {
            self.hard_stop_epoch
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.session_locked
            .store(locked, std::sync::atomic::Ordering::SeqCst);
        if locked {
            self.self_ui_leases.revoke_all();
            self.abort_active_recordings("screen_locked").await;
            self.live_control_state.revoke_all();
            {
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                bridge.clear_active_for_suppression();
                hide_active_overlay_with_reason(&self.active_kill, "screen_locked");
            }
            if let Some(mut kill) = self
                .active_kill
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                kill.kill_now();
            }
            self.pause_all_cursors(CursorHideReason::Ended);
            self.activity_handle().clear_all();
            let mut inner = self.inner.lock().await;
            let released = inner.leases.release_all();
            inner.foreground_window_leases.clear();
            let now = now_ms();
            {
                let mut pause = self.pause();
                for thread in &released {
                    pause.owner_ended(thread.as_str(), now);
                }
            }
            inner.resume_cards.clear();
            let confirmed = Self::stop_driver_and_monitor(
                &self.active_kill,
                &self.capture_cancel_dirty,
                &self.unconfirmed_stop_fenced,
                self.stop_shutdown_timeout(),
                &mut inner,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(&mut inner);
            }
            self.activity_handle().clear_all();
        } else {
            if !self.uses_helper() {
                self.escape_tap_available.store(
                    Self::host_escape_tap_available(),
                    std::sync::atomic::Ordering::SeqCst,
                );
            }
            self.publish_activity();
        }
        self.live_frames_signal.bump();
    }

    pub(super) fn stop_handle(&self) -> EngineStopHandle {
        EngineStopHandle {
            desk: self.desk.clone(),
            inner: self.inner.clone(),
            ready: self.ready.clone(),
            pause: self.pause.clone(),
            in_flight_threads: self.in_flight_threads.clone(),
            pending_approval_count: self.pending_approval_count.clone(),
            embedded_callbacks: self.embedded_callbacks.clone(),
            active_kill: self.active_kill.clone(),
            capture_cancel_dirty: self.capture_cancel_dirty.clone(),
            unconfirmed_stop_fenced: self.unconfirmed_stop_fenced.clone(),
            control_observer: self.control_observer.clone(),
            cursor_phases: self.cursor_phases.clone(),
            active_cursor_targets: self.active_cursor_targets.clone(),
            overlay_bridge: self.overlay_bridge.clone(),
            activity: self.activity_handle(),
            live_frames_signal: self.live_frames_signal.clone(),
            live_control_state: self.live_control_state.clone(),
            self_ui_leases: self.self_ui_leases.clone(),
        }
    }

    /// Attaches both the host-owned agent cursor phase tracker and `CursorHub`'s native overlay
    /// sink so live `CursorPhaseEvent`s (including `overlay_only` toggles) drive the macOS
    /// helper's fd 3 overlay with canonical `AgentCursorOwner`, sequence, and nested `{fx, fy}` point.
    pub fn attach_cursor_hub(
        self: &Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: ScreenCursorPhases,
    ) {
        self.set_cursor_phases(phases);
        self.overlay_hub_wired
            .store(true, std::sync::atomic::Ordering::Release);
        let weak = Arc::downgrade(self);
        hub.set_native_overlay_sink(move |event| {
            if let Some(engine) = weak.upgrade() {
                engine.handle_cursor_phase_event(event);
            }
        });
    }

    /// Attaches the host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn set_cursor_phases(&self, phases: ScreenCursorPhases) {
        *self
            .cursor_phases
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(phases);
    }
}
