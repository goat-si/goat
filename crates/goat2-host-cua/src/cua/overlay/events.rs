use super::*;

impl NativeOverlayBridge {
    /// Translates one host `CursorPhaseEvent` into a native fd 3 command, if applicable to a
    /// bound desktop window. Browser tabs and stale owner updates return `None`.
    pub fn on_cursor_event(
        &mut self,
        event: &CursorPhaseEvent,
        config: &HostCursorConfig,
    ) -> Option<Value> {
        let target_id = &event.snapshot.identity.target_id;
        let key = (event.thread_id.clone(), target_id.clone());
        let binding = self.bindings.get(&key).cloned().or_else(|| {
            // Also allow hides for the currently active target even if it was just unbound.
            self.active
                .as_ref()
                .filter(|a| a.thread_id == event.thread_id && a.target_id == *target_id)
                .map(|a| a.binding.clone())
        })?;

        let identity = &event.snapshot.identity;
        let phase = &event.snapshot.phase;

        if !self.accepts_scoped(identity, phase, event.overlay_only) {
            return None;
        }

        if is_hidden_phase(phase) {
            if event.hide_reason == Some(CursorHideReason::Capture) {
                // Capture hides are temporary: keep `self.active` (including its last point) and
                // do not poison the owner's tombstone so `end_capture` restores cleanly. When
                // `begin_capture` is already active, the capture path has already enqueued its
                // acknowledged capture hide, so avoid sending a duplicate unacked frame.
                if self.capturing > 0 {
                    return None;
                }
                self.visible_on_helper = false;
                return Some(json!({"op": "hide", "reason": "capture"}));
            }
            let is_currently_shown = self.active.as_ref().is_none_or(|a| {
                a.thread_id == event.thread_id
                    && a.target_id == *target_id
                    && a.identity
                        .as_ref()
                        .is_none_or(|active_id| same_owner(active_id, identity))
            });
            self.record_scoped(identity, true);
            self.live_cursors
                .remove(&(event.thread_id.clone(), binding.window_id));
            if is_currently_shown {
                self.active = None;
                self.visible_on_helper = false;
                return Some(build_scoped_hide_command(
                    identity,
                    phase,
                    event.hide_reason,
                    event.overlay_only,
                ));
            }
            // Another concurrent live run owns the visible panel: record this owner's tombstone
            // without hiding the active run's overlay.
            return None;
        }

        // Preserve the last point of the same authority across positionless phases (v1 R12).
        let carried_point = event.snapshot.point.or_else(|| {
            self.active
                .as_ref()
                .filter(|prev| {
                    prev.identity
                        .as_ref()
                        .is_some_and(|prev_id| same_authority(prev_id, identity))
                })
                .and_then(|prev| prev.point)
        });

        let tool = match phase {
            AgentCursorPhase::Acting | AgentCursorPhase::Moving => {
                self.active_tools.get(&key).cloned()
            }
            _ => None,
        };

        // When another run toggles `screen.cursor.setEnabled(false|true)` (`overlay_only: true`),
        // update the currently visible owner's shared `overlay_enabled` flag without switching the
        // displayed window/owner away from the active run, so hiding/restoring targets the panel
        // actually on screen (v1 agentCursorReports.ts:174-175,209-214).
        let is_other_run_overlay_toggle = event.overlay_only
            && self.active.as_ref().is_some_and(|a| {
                a.identity
                    .as_ref()
                    .is_some_and(|active_id| !same_owner(active_id, identity))
            });
        self.record_scoped(identity, false);
        if !event.overlay_only {
            let observed_at_ms = super::super::live_frames::wall_ms();
            let snapshot = AgentCursorSnapshot {
                identity: identity.clone(),
                phase: phase.clone(),
                point: carried_point,
                label: event.snapshot.label.clone(),
                needs_you: event.snapshot.needs_you,
                action: event.snapshot.action.clone(),
                target_bounds: event.snapshot.target_bounds,
                swipe_trail: event.snapshot.swipe_trail,
            };
            let legacy_cursor = carried_point.map(|point| PreviewFrameCursor {
                window_id: binding.window_id,
                point,
                phase: match phase {
                    AgentCursorPhase::Resting => PreviewFrameCursorPhase::Resting,
                    _ => PreviewFrameCursorPhase::Acting,
                },
            });
            self.live_cursors.insert(
                (event.thread_id.clone(), binding.window_id),
                LiveFrameCursorCandidate {
                    window_id: Some(binding.window_id),
                    cursor_at_ms: Some(observed_at_ms),
                    legacy_cursor,
                    snapshot: Some(snapshot),
                },
            );
        }
        if is_other_run_overlay_toggle {
            if let Some(active) = self.active.as_mut() {
                active.overlay_enabled = event.overlay_enabled;
            }
        } else {
            self.active = Some(ActiveOverlay {
                thread_id: event.thread_id.clone(),
                run_id: Some(identity.run_id.as_str().to_owned()),
                target_id: target_id.clone(),
                binding,
                identity: Some(identity.clone()),
                phase: phase.clone(),
                point: carried_point,
                label: event.snapshot.label.clone(),
                needs_you: event.snapshot.needs_you == Some(true),
                overlay_enabled: event.overlay_enabled,
                tool,
            });
        }

        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }

        self.render_active(config, event.overlay_only)
    }

    /// The window placed beside GOAT, or none any more. [Self::on_settings_changed] redraws it.
    pub fn set_staged(&mut self, window_id: Option<u64>) {
        self.staged_window = window_id;
    }

    /// `config` with the border on when `window_id` is the staged window.
    fn staged_config(&self, window_id: u64, config: &HostCursorConfig) -> HostCursorConfig {
        let mut config = config.clone();
        config.cursor_window_border |= self.staged_window == Some(window_id);
        config
    }

    /// Tells the helper to keep the staged window's border while the agent thinks.
    fn hold_if_staged(&self, window_id: u64, mut show: Value) -> Value {
        if self.staged_window == Some(window_id)
            && let Some(show) = show.as_object_mut()
        {
            show.insert("hold".into(), Value::Bool(true));
        }
        show
    }

    /// Re-evaluates the currently active overlay after a live change to `showAgentCursor`,
    /// `cursorNameLabel`, `cursorWindowBorder`, `agent_cursor_enabled`, `active_bots`, or
    /// `waiting_for_user`.
    pub fn on_settings_changed(&mut self, config: &HostCursorConfig) -> Option<Value> {
        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }
        if let Some(active) = self.active.as_mut() {
            // Live settings updates sync the effective agent-cursor toggle too.
            active.overlay_enabled = config.agent_cursor_enabled;
        }
        self.render_active(config, true)
    }

    /// Enters a screenshot capture window: returns `(hide_cmd, was_visible)` where `hide_cmd` is
    /// `{"op": "hide", "reason": "capture"}` to enqueue and await on fd 3, and `was_visible`
    /// records whether the helper panel may have been on screen before the hide. Suppresses any
    /// concurrent `show` until `end_capture`.
    pub fn begin_capture(&mut self) -> (Value, bool) {
        let was_visible = self.visible_on_helper;
        self.capturing += 1;
        self.visible_on_helper = false;
        (json!({"op": "hide", "reason": "capture"}), was_visible)
    }

    /// Returns whether a screenshot capture hide window is currently active.
    pub fn is_capturing(&self) -> bool {
        self.capturing > 0
    }

    /// Returns the last known cursor point for `(thread_id, target_id)` if currently active.
    pub fn active_point_for(
        &self,
        thread_id: &ThreadId,
        target_id: &str,
    ) -> Option<AgentCursorPoint> {
        self.active
            .as_ref()
            .filter(|a| &a.thread_id == thread_id && a.target_id == target_id)
            .and_then(|a| a.point)
    }

    /// Leaves a screenshot capture window without redrawing (used when a capture hide failed
    /// confirmation, the driver dropped, the target was evicted, or the capture future was
    /// cancelled). When `hide_unconfirmed` is true, marks `visible_on_helper = true` so subsequent
    /// captures still know the panel may be visible on screen.
    pub fn cancel_capture(&mut self, hide_unconfirmed: bool) {
        self.capturing = self.capturing.saturating_sub(1);
        if hide_unconfirmed {
            self.visible_on_helper = true;
        }
    }

    /// Exits a screenshot capture window. When no capture remains in flight and the overlay is not
    /// suppressed, returns the restored `show` command (with `overlayOnly: true`) if visible.
    pub fn end_capture(&mut self, config: &HostCursorConfig) -> Option<Value> {
        self.capturing = self.capturing.saturating_sub(1);
        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }
        self.render_active(config, true)
    }

    /// Clears active visual state when the engine enters a host-level suppression (emergency
    /// stop, screen lock, human-input pause) without leaving a sticky suppression flag inside
    /// the bridge (the engine gates `show` dynamically against its live atomic/pause flags).
    pub fn clear_active_for_suppression(&mut self) {
        self.queue_all_active_forgets();
        self.active = None;
        self.turn_active.clear();
        self.turn_order.clear();
        self.visible_on_helper = false;
    }

    /// Updates host-level suppression (emergency stop, screen lock, human input pause).
    /// Entering suppression clears active visibility, queues `host_cursor_forget` for tracked
    /// targets, and emits a safety `hide`.
    pub fn set_suppressed(&mut self, suppression: Option<OverlaySuppression>) -> Option<Value> {
        self.suppressed = suppression;
        if let Some(sup) = suppression {
            self.queue_all_active_forgets();
            self.active = None;
            self.turn_active.clear();
            self.turn_order.clear();
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": sup.hide_reason()}));
        }
        None
    }

    /// Builds a direct (unscoped) `show` command for fallback paths where `ScreenCursorPhases` is
    /// not attached (e.g. standalone unit tests or initial `bind_app` border before the first
    /// tracked call), while still honoring `showAgentCursor`, `cursorNameLabel`, and
    /// `cursorWindowBorder`.
    ///
    /// Never overwrites or emits an unscoped `show` while a scoped owner is live, keeping Rust and
    /// Swift `OverlayOrder` ownership invariants identical (v1 `CursorStateOrdering.ts:60-70`).
    // discipline-allow: suppression-reason moved unchanged from overlay.rs
    #[allow(clippy::too_many_arguments)]
    pub fn show_direct(
        &mut self,
        thread_id: Option<&ThreadId>,
        run_id: Option<&str>,
        binding: OverlayTargetBinding,
        phase: AgentCursorPhase,
        point: Option<AgentCursorPoint>,
        tool: Option<&str>,
        config: &HostCursorConfig,
    ) -> Option<Value> {
        if self.capturing > 0 || self.suppressed.is_some() || self.has_scoped_active() {
            return None;
        }
        // Record direct target state BEFORE checking whether visuals are currently enabled so
        // toggling `showAgentCursor` or `cursorWindowBorder` ON later redraws immediately without
        // waiting for another app call (v1 agentCursorReports.ts:172-180,209-215).
        self.active = Some(ActiveOverlay {
            thread_id: thread_id.cloned().unwrap_or_else(|| ThreadId::new("")),
            run_id: run_id.map(str::to_owned),
            target_id: format!("window:{}", binding.window_id),
            binding: binding.clone(),
            identity: None,
            phase: phase.clone(),
            point,
            label: None,
            needs_you: false,
            overlay_enabled: config.agent_cursor_enabled,
            tool: tool.map(str::to_owned),
        });
        let config = &self.staged_config(binding.window_id, config);
        let show_cursor = config.effective_enabled();
        let show_border = config.cursor_window_border;
        if !show_cursor && !show_border {
            self.visible_on_helper = false;
            return None;
        }
        let cmd = build_show_command(
            &binding,
            None,
            &phase,
            point,
            None,
            tool,
            config,
            config.agent_cursor_enabled,
            false,
            false,
        )?;
        self.visible_on_helper = true;
        Some(self.hold_if_staged(binding.window_id, cmd))
    }

    /// Returns whether the bridge currently tracks an active scoped owner.
    pub fn has_scoped_active(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.identity.is_some())
    }

    pub(super) fn render_active(
        &mut self,
        config: &HostCursorConfig,
        overlay_only: bool,
    ) -> Option<Value> {
        let active = self.active.as_ref()?;
        let window_id = active.binding.window_id;
        let config = &self.staged_config(window_id, config);
        let cmd = build_show_command(
            &active.binding,
            active.identity.as_ref(),
            &active.phase,
            active.point,
            active.label.as_deref(),
            active.tool.as_deref(),
            config,
            active.overlay_enabled,
            active.needs_you,
            overlay_only,
        );
        match cmd {
            Some(show) => {
                self.visible_on_helper = true;
                Some(self.hold_if_staged(window_id, show))
            }
            None => {
                let was_visible = self.visible_on_helper;
                self.visible_on_helper = false;
                if was_visible || overlay_only {
                    // Emit an unscoped `overlayOnly` idle hide (v1 agentCursorReports.ts:174-175,
                    // 209-214) so disabling the shared overlay always hides whichever run's panel
                    // is currently visible on the helper without poisoning any owner tombstone.
                    Some(json!({
                        "op": "hide",
                        "reason": "idle",
                        "overlayOnly": true,
                    }))
                } else {
                    None
                }
            }
        }
    }
}
