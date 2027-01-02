//! Constructors, driver transport and startup limits, crash-loop and respawn caps, turn end, input timeouts.

use super::*;

/// The launch and the probe launch an engine resolved when it was made.
pub(super) type BootLaunch = (Option<DriverLaunch>, Option<DriverLaunch>);

impl CuaAppEngine {
    /// Resolve and reverify the helper on each use, preferring shared signed, then managed
    /// atomic install, then bundled.
    pub async fn for_host(data_dir: &std::path::Path, desk: Arc<dyn ApprovalDesk>) -> Self {
        let (launch, probe) = Self::resolve_boot_launch(data_dir).await;
        Self::new_with_data_dir(Some(data_dir.to_path_buf()), launch, probe, desk)
    }

    /// [CuaAppEngine::for_host] with background resolution and signature checks. Each call still
    /// resolves the driver and can fall back to the warmed cache.
    pub fn for_host_deferred(data_dir: &std::path::Path, desk: Arc<dyn ApprovalDesk>) -> Self {
        let boot = Arc::new(std::sync::OnceLock::new());
        let engine = Self::with_boot(Some(data_dir.to_path_buf()), boot.clone(), desk);
        let data_dir = data_dir.to_path_buf();
        tokio::spawn(async move {
            let _ = boot.set(Self::resolve_boot_launch(&data_dir).await);
        });
        engine
    }

    async fn resolve_boot_launch(data_dir: &std::path::Path) -> BootLaunch {
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, _) =
            DriverLaunch::resolve_for_host(data_dir, data_dir.join("cua"), busy).await;
        let probe = launch.as_ref().map(|l| DriverLaunch {
            executable: l.executable.clone(),
            state_dir: data_dir.join(crate::cua::status::PROBE_DIR),
            helper: l.helper.clone(),
        });
        (launch, probe)
    }

    pub fn new(
        launch: Option<DriverLaunch>,
        probe: Option<DriverLaunch>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        Self::new_with_data_dir(None, launch, probe, desk)
    }

    pub(super) fn new_with_data_dir(
        data_dir: Option<std::path::PathBuf>,
        launch: Option<DriverLaunch>,
        probe: Option<DriverLaunch>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        Self::with_boot(data_dir, Arc::new((launch, probe).into()), desk)
    }

    fn with_boot(
        data_dir: Option<std::path::PathBuf>,
        boot: Arc<std::sync::OnceLock<BootLaunch>>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        let (launch, probe) = boot.get().cloned().unwrap_or_default();
        // On macOS the helper owns Input Monitoring. Assume no grant until its probe confirms
        // it.
        let uses_helper = data_dir.is_some()
            || launch.as_ref().is_some_and(|l| l.helper.is_some())
            || probe.as_ref().is_some_and(|l| l.helper.is_some());
        let initial_escape_tap = if uses_helper {
            false
        } else {
            Self::host_escape_tap_available()
        };
        // Assume helper mode for dynamic macOS launches until readiness or startup resolves the
        // driver. Only a live channel can confirm the tap.
        let helper_escape_tap = super::callbacks::HelperEscapeTap::new(
            launch.as_ref().is_some_and(|l| l.helper.is_some())
                || probe.as_ref().is_some_and(|l| l.helper.is_some())
                || (data_dir.is_some() && cfg!(target_os = "macos")),
        );
        let live_frames_signal = crate::cua::live_frames::LiveStateSignal::new();
        let live_control_state =
            crate::cua::live_control::DesktopLiveControlState::new(live_frames_signal.clone());
        desk.set_live_frames_signal(live_frames_signal.clone());
        let foreground_mark = foreground_mark::ForegroundSlot::default();
        let inner = Arc::new(tokio::sync::Mutex::new(Inner {
            driver: None,
            secret_fill_host_key: None,
            generation: 0,
            admitted: BTreeSet::new(),
            cursor_synced: None,
            pending_approvals: HashSet::new(),
            unconfirmed_stop_fence: false,
            timeout_suspect: false,
            consecutive_desktop_busy: 0,
            session_recycle_pending: false,
            answered_calls_in_generation: 0,
            zero_rt_consecutive_crashes: 0,
            crash_loop_cooldown_until: None,
            respawn_timestamps: VecDeque::new(),
            reconfigure_restart_pending: false,
            last_ended_turn_rank: HashMap::new(),
            unconfirmed_stops: Vec::new(),
            approvals: AppApprovals::default(),
            leases: AppLeases::default(),
            monitor: None,
            resume_cards: Vec::new(),
            bindings: HashMap::new(),
            implicit_window_bindings: HashSet::new(),
            bound: HashMap::new(),
            window_privacy: Arc::default(),
            foreground_ended: HashSet::new(),
            raised_unattended: HashSet::new(),
            foreground_window_leases: HashSet::new(),
            foreign: Default::default(),
            foreground_mark: foreground_mark.clone(),
            quiet_raise: false,
            last_input: HashMap::new(),
            batch_step: None,
            last_driver_resolve_ms: None,
            stale_targets: HashMap::new(),
            cell_trackers: HashMap::new(),
            bound_windows_cache: HashMap::new(),
            last_apps_list: None,
            clipboard_intent: None,
            clipboard_copy_before: None,
            observations: HashMap::new(),
            epoch: 0,
            snapshot_deltas: crate::cua::desktop::snapshot_delta::SnapshotDeltaStore::default(),
            secure_fields: SecureFields::default(),
            ephemeral_frames:
                crate::cua::desktop::ephemeral_screenshot::EphemeralScreenshotStore::default(),
            active_recordings: crate::cua::native_recording::ActiveNativeRecordingTracker::default(
            ),
            silent_freeze: Default::default(),
            shot_sweep: false,
        }));
        let ready = Arc::new(std::sync::Mutex::new(None));
        let ready_invalidation = Arc::new(std::sync::Mutex::new(ReadinessInvalidation::default()));
        let active_kill = Arc::new(std::sync::Mutex::new(None));
        let capture_cancel_dirty = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let control_observer = Arc::new(std::sync::RwLock::new(None));
        let pause: Arc<std::sync::Mutex<ScreenPause>> = Arc::default();
        let window_yield = Arc::new(super::window_yield::WindowYield::default());
        let active_until: Arc<std::sync::atomic::AtomicI64> = Arc::default();
        let in_flight_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let in_flight_threads = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let pending_approval_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let embedded_callbacks = Arc::new(std::sync::Mutex::new(None));
        let session_locked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let escape_tap_available = Arc::new(std::sync::atomic::AtomicBool::new(initial_escape_tap));
        let unconfirmed_stop_fenced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let settings = Arc::new(std::sync::RwLock::new(None));
        let enabled_default = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let cursor_phases = Arc::new(std::sync::RwLock::new(None));
        let active_cursor_targets = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let overlay_bridge = Arc::new(std::sync::Mutex::new(NativeOverlayBridge::new()));
        let self_ui_leases: Arc<crate::cua::self_ui_lease::SelfUiLeaseBoundary> = Arc::default();
        let activity = ActivityHandle::new(ActivityState {
            in_flight_calls: Arc::clone(&in_flight_calls),
            in_flight_threads: Arc::clone(&in_flight_threads),
            session_expiries: std::sync::Mutex::new(HashMap::new()),
            lease_expiries: std::sync::Mutex::new(HashMap::new()),
            active_until: Arc::clone(&active_until),
            pause: Arc::clone(&pause),
            session_locked: Arc::clone(&session_locked),
            settings: Arc::clone(&settings),
            enabled_default: Arc::clone(&enabled_default),
            escape_tap_available: Arc::clone(&escape_tap_available),
            desk: Arc::clone(&desk),
            activity_tx: tokio::sync::watch::channel(CuaActivityState {
                active: false,
                emergency_stopped: false,
                session_locked: false,
                escape_tap_available: initial_escape_tap,
                audit_error: None,
            })
            .0,
            expiry_task: std::sync::Mutex::new(None),
            live_frames_signal: Arc::clone(&live_frames_signal),
            foreground: foreground_mark.clone(),
        });
        let stop = EngineStopHandle::new(EngineStopState {
            inner: Arc::clone(&inner),
            ready: Arc::clone(&ready),
            ready_invalidation: Arc::clone(&ready_invalidation),
            pending_approval_count: Arc::clone(&pending_approval_count),
            embedded_callbacks: Arc::clone(&embedded_callbacks),
            active_kill: Arc::clone(&active_kill),
            capture_cancel_dirty: Arc::clone(&capture_cancel_dirty),
            unconfirmed_stop_fenced: Arc::clone(&unconfirmed_stop_fenced),
            control_observer: Arc::clone(&control_observer),
            cursor_phases: Arc::clone(&cursor_phases),
            active_cursor_targets: Arc::clone(&active_cursor_targets),
            overlay_bridge: Arc::clone(&overlay_bridge),
            activity: activity.clone(),
            live_control_state: Arc::clone(&live_control_state),
            self_ui_leases: std::sync::RwLock::new(Arc::clone(&self_ui_leases)),
            window_yield: Arc::clone(&window_yield),
        });
        let engine = Self {
            data_dir,
            boot,
            desk,
            inner,
            ready,
            ready_invalidation,
            #[cfg(target_os = "linux")]
            linux_session: Default::default(),
            active_kill,
            capture_cancel_dirty,
            driver_secure_input_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            secure_input_rises: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            #[cfg(test)]
            secure_input_override: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            window_text_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            secure_input_pid_override: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            #[cfg(test)]
            shutdown_timeout_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            crash_loop_cooldown_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            respawn_cap_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            turn_ended_timeout_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            startup_deadline_trigger: std::sync::RwLock::new(None),
            transport_override: std::sync::RwLock::new(None),
            startup_phase: Arc::new(StartupPhaseTracker::new(DriverStartupPhase::Resolve)),
            cursor_emitter: Arc::new(tokio::sync::Mutex::new(HostCursorEmitter::new())),
            control_observer,
            pause,
            window_yield,
            active_until,
            activity,
            stop,
            foreground_mark,
            in_flight_calls,
            in_flight_threads,
            pending_approval_count,
            embedded_callbacks,
            strict_input_guards_default: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            session_locked,
            escape_tap_available,
            helper_escape_tap: Arc::new(helper_escape_tap),
            pasteboard: Arc::new(crate::cua::desktop::clipboard_owner::SystemPasteboard),
            person_idle: crate::cua::human_input::seconds_since_a_press,
            closed_menu: Arc::new(super::closed_menu::HelperClosedMenu),
            stage_rpc: Arc::new(stage_placement::HelperStage),
            stage: stage_placement::StageState::default(),
            ended_runs: std::sync::OnceLock::new(),
            overlay_hide_ack_timeout: std::sync::RwLock::new(Duration::from_millis(250)),
            input_rpc_timeout: std::sync::RwLock::new(DEFAULT_PER_INPUT_RPC_TIMEOUT),
            grants_missing: Default::default(),
            restart_driver: Default::default(),
            unconfirmed_stop_fenced,
            prompted: Default::default(),
            declined: Default::default(),
            guide: std::sync::OnceLock::new(),
            screen_recording_guide_gate: crate::cua::permissions::ScreenRecordingGuideGate::new(),
            settings,
            enabled_default,
            remote_proxy_guard: Arc::new(remote_proxy_guard::RemoteApprovalGate::new()),
            hard_stop_epoch: std::sync::atomic::AtomicU64::new(0),
            cursor_config: std::sync::RwLock::new(HostCursorConfig::default()),
            cursor_phases,
            active_cursor_targets,
            overlay_bridge,
            overlay_hub_wired: std::sync::atomic::AtomicBool::new(false),
            live_targets: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_frames_hub: Arc::new(std::sync::Mutex::new(std::sync::Weak::new())),
            idle_reclaim: Arc::new(idle_reclaim::ReclaimActivity::new(
                live_frames_signal.clone(),
            )),
            idle_reclaim_task: std::sync::Mutex::new(None),
            live_target_bounds: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_approved: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_denied: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_full_access_runs: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_frames_signal,
            live_control_state,
            self_ui_leases,
            mcp_flags: std::sync::atomic::AtomicU8::new(0),
            display_probe: std::sync::RwLock::new(if uses_helper {
                Arc::new(crate::cua::desktop::display_guard::SystemDisplayLayoutProbe)
            } else {
                Arc::new(crate::cua::desktop::display_guard::DefaultOkDisplayProbe)
            }),
            window_stack_probe: std::sync::RwLock::new({
                #[cfg(test)]
                {
                    Arc::new(crate::cua::desktop::window_stack::TestPassthroughWindowStackProbe)
                        as Arc<dyn crate::cua::desktop::window_stack::LiveWindowStackProbe>
                }
                #[cfg(not(test))]
                {
                    Arc::new(crate::cua::desktop::window_stack::SystemLiveWindowStackProbe)
                        as Arc<dyn crate::cua::desktop::window_stack::LiveWindowStackProbe>
                }
            }),
        };
        engine.ensure_idle_reclaim_task();
        engine
    }

    /// Overrides the driver wire transport (primarily for stdio-specific tests or opt-out).
    pub fn with_transport_override(self, transport: DriverTransport) -> Self {
        *self
            .transport_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(transport);
        self
    }

    /// Updates or clears the runtime driver transport override.
    pub fn set_transport_override(&self, transport: Option<DriverTransport>) {
        *self
            .transport_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = transport;
    }

    /// Returns the most recent driver startup phase reached (for timeout diagnostics).
    pub fn last_startup_phase(&self) -> DriverStartupPhase {
        self.startup_phase.get()
    }

    pub(super) fn effective_transport(&self, launch: &DriverLaunch) -> DriverTransport {
        let explicit = *self
            .transport_override
            .read()
            .unwrap_or_else(|e| e.into_inner());
        match explicit {
            Some(explicit) if launch.helper.is_none() => explicit,
            _ => launch.default_transport(),
        }
    }

    pub(super) fn crash_loop_cooldown(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .crash_loop_cooldown_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        CRASH_LOOP_COOLDOWN
    }

    pub(super) fn respawn_cap(&self) -> (usize, Duration) {
        #[cfg(test)]
        if let Some(cap) = *self
            .respawn_cap_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return cap;
        }
        (RESPAWN_CAP_MAX, RESPAWN_CAP_WINDOW)
    }

    pub(super) fn turn_ended_timeout(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .turn_ended_timeout_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        TURN_ENDED_TIMEOUT
    }

    /// Bounds driver startup by the call deadline. Tests may install a trigger instead
    /// (`startup_deadline_trigger`) so they fire the deadline only after the fake driver proved
    /// the phase it reached; outside tests this is exactly `timeout_at(deadline, start)`.
    pub(super) async fn start_within_deadline<F: std::future::Future>(
        &self,
        deadline: tokio::time::Instant,
        start: F,
    ) -> Result<F::Output, tokio::time::error::Elapsed> {
        #[cfg(test)]
        {
            let trigger = self
                .startup_deadline_trigger
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(trigger) = trigger {
                return tokio::select! {
                    biased;
                    out = start => Ok(out),
                    () = trigger.notified() => {
                        // The same error type the timer gives, so the caller takes its deadline path.
                        Err(tokio::time::timeout(Duration::ZERO, std::future::pending::<()>())
                            .await
                            .expect_err("a zero timeout on a pending future elapses"))
                    }
                };
            }
        }
        tokio::time::timeout_at(deadline, start).await
    }

    pub(super) fn startup_timeout_error(phase: DriverStartupPhase) -> AppError {
        let message = match phase {
            DriverStartupPhase::Resolve => {
                "The computer use driver timed out during startup phase: resolve."
            }
            DriverStartupPhase::Spawn => {
                "The computer use driver timed out during startup phase: spawn."
            }
            DriverStartupPhase::EndpointReady => {
                "The computer use driver timed out during startup phase: endpoint_ready."
            }
            DriverStartupPhase::Metadata => {
                "The computer use driver timed out during startup phase: metadata."
            }
            DriverStartupPhase::SessionInit => {
                "The computer use driver timed out during startup phase: session_init."
            }
        };
        not_sent(
            "computer_use_unavailable",
            message,
            "Quit and reopen GOAT 2, then make a new request.",
        )
    }

    pub(super) fn crash_loop_error() -> AppError {
        not_sent(
            "computer_use_crash_loop",
            "The computer use driver exited repeatedly without answering; recovery is cooling down.",
            "Wait briefly and observe the desktop again.",
        )
    }

    /// Records whether a driver call timed out / wedged (`timeout_suspect`) or answered cleanly.
    /// Read-only calls pass `tool = None` so they never clear `consecutive_desktop_busy`.
    pub(super) fn record_driver_call_outcome(inner: &mut Inner, envelope: &Value) {
        Self::record_driver_call_outcome_for_tool(inner, None, envelope);
    }

    /// Records whether a driver call for `tool` timed out, hit a wedged-driver refusal, or
    /// answered cleanly.
    ///
    /// Safety invariants:
    /// - Immediate wedge signals (`timedOut`, `ax_perform_timeout`, `ax_timeout`, `step_timeout`,
    ///   `time_budget`, `step_join_failed`, `tool_call_timeout`, `lock_timeout`,
    ///   `capture_backend_stalled`) arm `inner.timeout_suspect = true` immediately and NEVER count
    ///   as healthy settled calls (`answered_calls_in_generation` / `zero_rt_consecutive_crashes`).
    /// - `desktop_busy` and `input_busy` increment `inner.consecutive_desktop_busy` (never reset by
    ///   read-only calls, which bypass `desktop-input.lock`) and arm `timeout_suspect` at 2
    ///   consecutive refusals so a wedged lock self-recovers without thrashing on a single
    ///   transient clash.
    pub(super) fn record_driver_call_outcome_for_tool(
        inner: &mut Inner,
        tool: Option<&str>,
        envelope: &Value,
    ) {
        const DESKTOP_BUSY_RECYCLE_THRESHOLD: u32 = 2;
        match driver_envelope_wedge_kind(envelope) {
            DriverWedgeKind::Immediate => {
                inner.timeout_suspect = true;
                inner.consecutive_desktop_busy = 0;
                return;
            }
            DriverWedgeKind::LockContended => {
                inner.consecutive_desktop_busy = inner.consecutive_desktop_busy.saturating_add(1);
                if inner.consecutive_desktop_busy >= DESKTOP_BUSY_RECYCLE_THRESHOLD {
                    inner.timeout_suspect = true;
                }
                return;
            }
            DriverWedgeKind::None => {}
        }
        if envelope.get("status").and_then(Value::as_str) == Some("settled") {
            inner.answered_calls_in_generation =
                inner.answered_calls_in_generation.saturating_add(1);
            inner.zero_rt_consecutive_crashes = 0;
            let is_error = envelope.get("error").is_some()
                || envelope.pointer("/result/isError") == Some(&Value::Bool(true));
            let is_mutating =
                tool.is_some_and(|t| !crate::cua::lease_messages::is_read_only_call(Some(t), None));
            if is_mutating && !is_error {
                inner.consecutive_desktop_busy = 0;
            }
        }
    }

    pub(super) fn record_zero_rt_crash(&self, inner: &mut Inner) {
        if inner.answered_calls_in_generation == 0 {
            inner.zero_rt_consecutive_crashes = inner.zero_rt_consecutive_crashes.saturating_add(1);
            if inner.zero_rt_consecutive_crashes >= CRASH_LOOP_THRESHOLD {
                inner.crash_loop_cooldown_until =
                    Some(tokio::time::Instant::now() + self.crash_loop_cooldown());
            }
        }
        inner.answered_calls_in_generation = 0;
    }

    pub(super) async fn flush_daemon_cursor_forgets(&self, driver: &CuaDriver) {
        let keys = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_pending_cursor_forgets();
        if keys.is_empty() || driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }
        let mut emitter = self.cursor_emitter.lock().await;
        for key in keys {
            let _ = forget_host_cursor(driver, &mut emitter, &key).await;
        }
    }

    pub(super) fn spawn_daemon_cursor_forgets(&self, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let inner = self.inner.clone();
        let emitter = self.cursor_emitter.clone();
        rt.spawn(async move {
            let guard = inner.lock().await;
            let Some(driver) = guard.driver.as_ref() else {
                return;
            };
            if driver.transport() != DriverTransport::EmbeddedDaemon {
                return;
            }
            let mut emitter = emitter.lock().await;
            for key in keys {
                let _ = forget_host_cursor(driver, &mut emitter, &key).await;
            }
        });
    }

    // discipline-allow: suppression-reason moved unchanged from cua/engine.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn emit_daemon_pointer_cursor(
        &self,
        driver: &CuaDriver,
        ctx: &AppCallCtx,
        tool: &str,
        forwarded: &Map<String, Value>,
        window_point: Option<(f64, f64)>,
        bound: Option<&BoundWindow>,
        pressed_override: Option<bool>,
    ) {
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }
        let config = self.cursor_config();
        let visible = self.current_overlay_suppression().is_none()
            && config.show_agent_cursor
            && config.agent_cursor_enabled;
        let basis = bound.and_then(|b| {
            b.window_bounds
                .or(b.frames_basis)
                .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
        });
        let global_coords = |pt: AgentCursorPoint| -> (f64, f64) {
            if let Some(rect) =
                basis.filter(|r| r.x.is_finite() && r.y.is_finite() && r.w > 0.0 && r.h > 0.0)
            {
                (rect.x + pt.fx * rect.w, rect.y + pt.fy * rect.h)
            } else if let Some((wx, wy)) = window_point {
                (wx, wy)
            } else {
                (pt.fx * 1280.0, pt.fy * 800.0)
            }
        };
        let points = cua_action_points(tool, forwarded, window_point, bound, None);
        let Some((pt, default_acting)) = points.last().copied() else {
            return;
        };
        let (gx, gy) = if let (Some((wx, wy)), Some(rect)) = (
            window_point,
            basis.filter(|r| r.x.is_finite() && r.y.is_finite()),
        ) {
            (rect.x + wx, rect.y + wy)
        } else {
            global_coords(pt)
        };
        let pressed = visible && pressed_override.unwrap_or(default_acting);
        let fallback_target = Self::app_cursor_target(ctx, bound)
            .map(|t| host_cursor_key(&ctx.thread, &t.id))
            .unwrap_or_else(|| {
                let win_id = bound
                    .map(|b| b.window_id)
                    .or_else(|| ctx.binding.map(|b| b.window_id))
                    .unwrap_or(0);
                host_cursor_key(&ctx.thread, &format!("window:{win_id}"))
            });
        let mut emitter = self.cursor_emitter.lock().await;
        let maybe_frame = {
            let bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            bridge.build_active_host_cursor_frame(&mut emitter, &config, gx, gy)
        };
        if let Some(mut frame) = maybe_frame {
            if let Some(explicit_pressed) = pressed_override {
                frame.pressed = frame.visible && explicit_pressed;
            }
            if frame.target_bounds.is_none()
                && let Some(rect) = basis
            {
                let bounds = crate::cua::cursor_sync::HostCursorTargetBounds {
                    x: rect.x,
                    y: rect.y,
                    width: rect.w,
                    height: rect.h,
                };
                if bounds.is_valid() {
                    frame.target_bounds = Some(bounds);
                }
            }
            let outcome = driver.send_host_cursor_frame(&frame).await;
            emitter.record_outcome(&frame, outcome);
        } else {
            let _ = emit_host_cursor_frame(
                driver,
                &mut emitter,
                &fallback_target,
                gx,
                gy,
                visible,
                pressed,
            )
            .await;
        }
    }

    /// Release held inputs, leases and cursors once per increasing session turn rank. Kill the
    /// process group or Job Object if the daemon fails to acknowledge within 1500 ms.
    pub async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        let session_key = session_key.trim();
        if session_key.is_empty() || turn_rank == 0 {
            return;
        }
        let is_subagent = matches!(reason, TurnEndReason::SubagentStop);
        // Before the lock, which a running call can hold. A late notice about an older turn ends the
        // lease as well, which only refuses more.
        if !is_subagent {
            self.self_ui_leases
                .revoke_thread(&ThreadId(session_key.to_owned()));
        }
        let mut inner = self.inner.lock().await;
        if inner
            .last_ended_turn_rank
            .get(session_key)
            .is_some_and(|prev| turn_rank <= *prev)
        {
            return;
        }
        if inner.last_ended_turn_rank.len() >= 4096 {
            inner.last_ended_turn_rank.clear();
        }
        inner
            .last_ended_turn_rank
            .insert(session_key.to_owned(), turn_rank);
        let thread = ThreadId(session_key.to_owned());
        if goat2_contracts::is_remote_app_thread(&thread) {
            drop(inner);
            self.stop_remote_thread(session_key).await;
            return;
        }
        inner.ephemeral_frames.purge_thread(&thread);
        inner.forget_thread_screenshots(&thread);
        inner.silent_freeze.forget_thread(&thread);
        inner.leases.release_thread(&thread);
        inner
            .foreground_window_leases
            .retain(|(t, _, _)| t != &thread);
        self.hide_thread_cursors(&thread, CursorHideReason::Ended);
        let (overlay_hide, mut pending_forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let hide = bridge.unbind_thread(&thread);
            let forgets = bridge.drain_pending_cursor_forgets();
            (hide, forgets)
        };
        if let Some(cmd) = overlay_hide {
            self.send_active_overlay(cmd);
        }
        if !is_subagent {
            inner.drop_thread_targets(&thread, "turn_ended");
            inner.foreground_ended.retain(|(t, _)| t != &thread);
            self.activity_handle().clear_thread(&thread);
            self.live_control_state.revoke_thread(&thread);
        }

        let Some(driver) = inner.driver.as_ref() else {
            return;
        };
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }

        let turn_id = format!("turn-{turn_rank}");
        let timeout = self.turn_ended_timeout();
        let outcome = driver
            .send_turn_ended(session_key, &turn_id, reason.into(), timeout)
            .await;
        let drained_cleanly = matches!(
            &outcome,
            Ok(Some(summary))
                if summary.idempotent_replay
                    || (summary.handles_closed && summary.cursor_parked)
        );
        if !drained_cleanly {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                session_key,
                turn_rank,
                reason = ?reason,
                outcome = ?outcome,
                "embedded daemon turn_ended was unacked or timed out; escalating to forced process kill"
            );
            if let Some(mut kill) = self
                .active_kill
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                kill.kill_now();
            }
            self.handle_driver_drop_locked(&mut inner).await;
            return;
        }

        let prefix = format!("{session_key}:");
        let mut emitter = self.cursor_emitter.lock().await;
        for tracked in emitter.tracked_keys() {
            if tracked.starts_with(&prefix) && !pending_forgets.contains(&tracked) {
                pending_forgets.push(tracked);
            }
        }
        for key in pending_forgets {
            let _ = forget_host_cursor(driver, &mut emitter, &key).await;
        }
    }

    pub(super) fn uses_helper(&self) -> bool {
        self.data_dir.is_some()
            || self.boot_launch().is_some_and(|l| l.helper.is_some())
            || self.boot_probe().is_some_and(|l| l.helper.is_some())
    }

    /// The host has no global hook. Only a macOS helper reporting both `escapeTap` and
    /// `panicChord` owns the chord. Otherwise the desktop shell handles it. Bare Esc is never
    /// global.
    pub fn host_escape_tap_available() -> bool {
        false
    }

    /// The launch resolved when the engine was made (none yet while a deferred warm-up runs).
    pub(super) fn boot_launch(&self) -> Option<DriverLaunch> {
        self.boot.get().and_then(|(launch, _)| launch.clone())
    }

    /// The probe launch resolved when the engine was made.
    pub(super) fn boot_probe(&self) -> Option<DriverLaunch> {
        self.boot.get().and_then(|(_, probe)| probe.clone())
    }

    pub(super) fn has_configured_driver(&self) -> bool {
        self.data_dir.is_some() || self.boot_launch().is_some() || self.boot_probe().is_some()
    }

    /// Configures strict input guards (paste block, chat send guard, table-cell edit guard); opt-in.
    pub fn set_strict_input_guards(&self, strict: bool) {
        self.strict_input_guards_default
            .store(strict, std::sync::atomic::Ordering::SeqCst);
    }

    /// Policy applied to bound windows before each input.
    pub fn strict_input_guards(&self) -> bool {
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return rx.borrow().cua_strict_input_guards;
        }
        self.strict_input_guards_default
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Per-input driver RPC deadline cap (default 12s, C1).
    pub fn input_rpc_timeout(&self) -> Duration {
        *self
            .input_rpc_timeout
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Computes the per-input driver RPC deadline, capping `ctx_deadline` at
    /// `now + input_rpc_timeout` (plus any explicit `duration_ms` key-hold time) (C1).
    pub(crate) fn capped_input_rpc_deadline(
        &self,
        now: tokio::time::Instant,
        ctx_deadline: tokio::time::Instant,
        forwarded: &Value,
    ) -> tokio::time::Instant {
        let mut cap = self.input_rpc_timeout();
        if let Some(hold_ms) = forwarded
            .get("duration_ms")
            .and_then(Value::as_u64)
            .filter(|ms| *ms > 0)
        {
            cap = cap.saturating_add(Duration::from_millis(hold_ms));
        }
        if let Some(steps) = forwarded.get("steps").and_then(Value::as_array) {
            let total_hold_ms: u64 = steps
                .iter()
                .filter_map(|step| {
                    step.get("args")
                        .and_then(|a| a.get("duration_ms"))
                        .and_then(Value::as_u64)
                })
                .fold(0u64, u64::saturating_add);
            if total_hold_ms > 0 {
                cap = cap.saturating_add(Duration::from_millis(total_hold_ms));
            }
        }
        now.checked_add(cap)
            .map_or(ctx_deadline, |d| ctx_deadline.min(d))
    }

    /// A new grant arms a restart. Route probes to [Self::note_helper_input_monitoring]. Only
    /// [Self::helper_escape_tap_reporter] confirms a live tap.
    pub fn update_escape_tap_available(&self, available: bool) {
        if self.helper_escape_tap.helper_mode() {
            self.note_helper_input_monitoring(available);
            return;
        }
        let prev = self
            .escape_tap_available
            .swap(available, std::sync::atomic::Ordering::SeqCst);
        if !prev && available {
            self.restart_driver
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.invalidate_readiness();
        }
        self.publish_activity();
    }
}
