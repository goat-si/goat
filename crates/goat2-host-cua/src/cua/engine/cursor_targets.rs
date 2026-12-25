//! Overlay suppression and the agent cursor targets: bind, remember, hide and pause.

use super::*;

impl CuaAppEngine {
    pub(super) fn current_overlay_suppression(&self) -> Option<OverlaySuppression> {
        if self.is_emergency_stopped() {
            Some(OverlaySuppression::EmergencyStopped)
        } else if self.is_session_locked() {
            Some(OverlaySuppression::ScreenLocked)
        } else if self.pause().is_paused() {
            Some(OverlaySuppression::HumanInputPaused)
        } else if self.is_stop_fenced() {
            Some(OverlaySuppression::StopUnconfirmed)
        } else if self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
        {
            Some(OverlaySuppression::CaptureCancelled)
        } else if self.is_secure_input_active() {
            Some(OverlaySuppression::SecureInput)
        } else {
            None
        }
    }

    pub(super) fn send_active_overlay(&self, cmd: Value) {
        if let Some(kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            kill.send_overlay_command(cmd);
        }
    }

    pub(super) fn overlay_cursor_label(&self, thread: &ThreadId, app: &str) -> String {
        self.desk
            .thread_label(thread)
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| overlay_app_label(app))
    }

    pub(super) fn bind_overlay_target(
        &self,
        ctx: &AppCallCtx,
        window_id: u64,
        pid: u64,
        app: &str,
        bound: Option<&BoundWindow>,
    ) -> String {
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: self.overlay_cursor_label(&ctx.thread, app),
        };
        let canonical = Self::app_cursor_target(ctx, bound)
            .map(|t| t.id)
            .unwrap_or_else(|| format!("window:{window_id}"));
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.bind_target(ctx.thread.clone(), canonical.clone(), binding.clone());
        let win_key = format!("window:{window_id}");
        if win_key != canonical {
            bridge.bind_target(ctx.thread.clone(), win_key, binding.clone());
        }
        if let Some(b) = bound
            && !b.target_id.is_empty()
            && b.target_id != canonical
        {
            bridge.bind_target(ctx.thread.clone(), b.target_id.clone(), binding);
        }
        canonical
    }

    /// Translates a host `CursorPhaseEvent` into a native fd 3 helper overlay command when the
    /// target belongs to a bound desktop window. Holds `overlay_bridge` across live settings read
    /// and fd 3 enqueue so no concurrent settings disable or capture hide can race with it.
    pub fn handle_cursor_phase_event(&self, event: &CursorPhaseEvent) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let suppressed = self.current_overlay_suppression();
        if suppressed.is_some()
            && !matches!(
                event.snapshot.phase,
                AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
            )
        {
            return;
        }
        let cfg = self.cursor_config();
        if let Some(cmd) = bridge.on_cursor_event(event, &cfg) {
            self.send_active_overlay(cmd);
        }
    }

    /// Re-evaluates the active native fd 3 overlay after a host cursor setting or badge change.
    /// Holds `overlay_bridge` across live settings read and fd 3 enqueue so a redraw can never
    /// overtake a capture hide or use stale settings.
    pub(super) fn sync_overlay_settings(&self) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.current_overlay_suppression().is_some() {
            return;
        }
        let cfg = self.cursor_config();
        if let Some(cmd) = bridge.on_settings_changed(&cfg) {
            self.send_active_overlay(cmd);
        }
    }

    /// Clears any residual native helper overlay belonging to `run_id` when a run finishes
    /// (covering bind-only, launch-only, and post-screenshot targets without an active phase), and
    /// forgets the fingerprints of the screenshots it took.
    pub fn finish_cursor_run(&self, run_id: &str) {
        self.forget_run_screenshots(run_id);
        if self.foreground_mark.clear_run(run_id) {
            self.publish_activity();
        }
        self.unbind_run_overlay(run_id);
        self.note_run_ended(run_id);
    }

    pub(super) fn unbind_run_overlay(&self, run_id: &str) {
        let (cmd, forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cmd = bridge.unbind_run(run_id);
            let forgets = bridge.drain_pending_cursor_forgets();
            (cmd, forgets)
        };
        if let Some(cmd) = cmd {
            self.send_active_overlay(cmd);
        }
        self.spawn_daemon_cursor_forgets(forgets);
    }

    pub(super) fn cursor_phases(&self) -> Option<ScreenCursorPhases> {
        self.cursor_phases
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn app_cursor_target(
        ctx: &AppCallCtx,
        bound: Option<&BoundWindow>,
    ) -> Option<ScreenTargetRef> {
        let id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                bound
                    .filter(|b| !b.target_id.is_empty())
                    .map(|b| b.target_id.clone())
            })
            .or_else(|| ctx.binding.map(|b| format!("window:{}", b.window_id)))?;
        let environment_id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("environmentId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(ctx.thread.as_str())
            .to_owned();
        let generation = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("generation"))
            .and_then(Value::as_u64)
            .or_else(|| bound.map(|b| b.epoch))
            .unwrap_or(1)
            .max(1);
        Some(ScreenTargetRef {
            thread_id: ctx.thread.clone(),
            id,
            kind: ScreenTargetKind::App,
            environment_id,
            run_id: ctx.run_id.as_str().to_owned(),
            turn_id: ctx.turn_id.clone(),
            generation,
        })
    }

    pub(super) fn remember_cursor_target(&self, target: &ScreenTargetRef) {
        self.active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                (target.thread_id.clone(), target.id.clone()),
                target.clone(),
            );
    }

    pub(super) fn hide_cursor_target(&self, target: &ScreenTargetRef, reason: CursorHideReason) {
        self.active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(target.thread_id.clone(), target.id.clone()));
        if let Some(phases) = self.cursor_phases() {
            phases.ended(target, reason);
        }
    }

    pub(super) fn hide_cursor_target_by_key(
        &self,
        key: &(ThreadId, String),
        reason: CursorHideReason,
    ) {
        let target = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if let (Some(target), Some(phases)) = (target, self.cursor_phases()) {
            phases.ended(&target, reason);
        }
    }

    pub(super) fn pause_cursor_target_by_key(
        &self,
        key: &(ThreadId, String),
        reason: CursorHideReason,
    ) {
        let target = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if let (Some(target), Some(phases)) = (target, self.cursor_phases()) {
            phases.paused(&target, reason);
        }
    }

    pub(super) fn hide_thread_cursors(&self, thread: &ThreadId, reason: CursorHideReason) {
        let targets = self.take_thread_cursor_targets(thread);
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.ended(target, reason);
            }
        }
    }

    pub(super) fn pause_thread_cursors(&self, thread: &ThreadId, reason: CursorHideReason) {
        let targets = self.take_thread_cursor_targets(thread);
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.paused(target, reason);
            }
        }
    }

    pub(super) fn take_thread_cursor_targets(&self, thread: &ThreadId) -> Vec<ScreenTargetRef> {
        let mut active = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let keys: Vec<_> = active
            .keys()
            .filter(|(t, _)| t == thread)
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| active.remove(&key))
            .collect()
    }

    pub(super) fn hide_all_cursors(&self, reason: CursorHideReason) {
        let targets: Vec<ScreenTargetRef> = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, target)| target)
            .collect();
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.ended(target, reason);
            }
        }
    }

    pub(super) fn pause_all_cursors(&self, reason: CursorHideReason) {
        pause_all_cursors_with(&self.cursor_phases, &self.active_cursor_targets, reason);
    }

    pub(super) fn emit_cua_pointer(
        &self,
        ctx: &AppCallCtx,
        tool: &str,
        forwarded: &Map<String, Value>,
        window_point: Option<(f64, f64)>,
        bound: Option<&BoundWindow>,
    ) {
        let Some(phases) = self.cursor_phases() else {
            return;
        };
        let Some(target) = Self::app_cursor_target(ctx, bound) else {
            return;
        };
        let last_point = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_point_for(&ctx.thread, &target.id);
        for (point, acting) in cua_action_points(tool, forwarded, window_point, bound, last_point) {
            phases.pointed(&target, point, acting);
        }
    }

    /// Attaches a live observer invoked whenever emergency-stop state changes.
    pub fn set_control_state_observer(&self, observer: ControlStateObserver) {
        *self
            .control_observer
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    /// Current host-wide computer-use emergency stop control state.
    pub fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        match self.emergency_stop_state() {
            Some(stopped) => goat2_contracts::ComputerUseControlState {
                emergency_stopped: true,
                reason: Some(stopped.reason),
                stopped_at: Some(stopped.stopped_at.max(0) as u64),
            },
            None => goat2_contracts::ComputerUseControlState::default(),
        }
    }
}
