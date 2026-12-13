use super::*;

impl NativeOverlayBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or refreshes the bound macOS window metadata for a desktop target.
    pub fn bind_target(
        &mut self,
        thread_id: ThreadId,
        target_id: impl Into<String>,
        binding: OverlayTargetBinding,
    ) {
        let target_id = target_id.into();
        let key = (thread_id.clone(), target_id.clone());
        self.bindings.insert(key.clone(), binding.clone());
        self.touch_target(key);
        if let Some(active) = self.active.as_mut()
            && active.thread_id == thread_id
            && active.target_id == target_id
        {
            active.binding = binding;
        }
    }

    /// Removes a desktop target binding. If that target is currently shown, returns a non-fatal
    /// `hide` (`reason: "idle"`, per v1 `ComputerUseOverlay.ts:184-186` so the shared macOS helper
    /// never interrupts its `McpNativeSession`). Also queues `host_cursor_forget` for this target.
    pub fn unbind_target(&mut self, thread_id: &ThreadId, target_id: &str) -> Option<Value> {
        let key = (thread_id.clone(), target_id.to_owned());
        let removed_window = self.bindings.remove(&key).map(|b| b.window_id);
        let had_binding = removed_window.is_some();
        self.active_tools.remove(&key);
        self.target_order.retain(|entry| entry != &key);
        if let Some(win_id) = removed_window {
            let still_bound = self
                .bindings
                .iter()
                .any(|((t, _), b)| t == thread_id && b.window_id == win_id);
            if !still_bound {
                self.live_cursors.remove(&(thread_id.clone(), win_id));
            }
        }
        let was_active = self
            .active
            .as_ref()
            .is_some_and(|a| &a.thread_id == thread_id && a.target_id == target_id);
        if had_binding || was_active {
            self.push_cursor_forget(host_cursor_key(thread_id, target_id));
        }
        if was_active {
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Clears all desktop bindings for a thread (e.g., thread/foreground end). Uses `reason:
    /// "idle"` so the shared macOS helper does not terminate its `McpNativeSession` for other
    /// active threads (v1 `ComputerUseOverlay.ts:184-186`). Also queues `host_cursor_forget` for
    /// every unbound target in the thread.
    pub fn unbind_thread(&mut self, thread_id: &ThreadId) -> Option<Value> {
        let unbound_keys: Vec<String> = self
            .bindings
            .keys()
            .filter(|(t, _)| t == thread_id)
            .map(|(t, target)| host_cursor_key(t, target))
            .collect();
        self.bindings.retain(|(t, _), _| t != thread_id);
        self.active_tools.retain(|(t, _), _| t != thread_id);
        self.target_order.retain(|(t, _)| t != thread_id);
        self.live_cursors.retain(|(t, _), _| t != thread_id);
        for k in unbound_keys {
            self.push_cursor_forget(k);
        }
        if let Some(active) = self.active.as_ref().filter(|a| &a.thread_id == thread_id) {
            let active_key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(active_key);
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Records or clears the active input tool verb (e.g. `"click"`, `"type_text"`) for status copy.
    pub fn set_target_tool(&mut self, thread_id: &ThreadId, target_id: &str, tool: Option<&str>) {
        let key = (thread_id.clone(), target_id.to_owned());
        match tool {
            Some(name) => {
                self.active_tools.insert(key.clone(), name.to_owned());
                self.touch_target(key);
                if let Some(active) = self.active.as_mut()
                    && &active.thread_id == thread_id
                    && active.target_id == target_id
                {
                    active.tool = Some(name.to_owned());
                }
            }
            None => {
                self.active_tools.remove(&key);
                if let Some(active) = self.active.as_mut()
                    && &active.thread_id == thread_id
                    && active.target_id == target_id
                {
                    active.tool = None;
                }
            }
        }
    }

    pub(super) fn touch_target(&mut self, key: (ThreadId, String)) {
        self.target_order.retain(|entry| entry != &key);
        self.target_order.push_back(key);
        while self.target_order.len() > MAX_TRACKED_OWNERS {
            // At most one target is active, so an inactive one exists while over the cap.
            let Some(evicted) = self
                .target_order
                .iter()
                .position(|(thread, target)| {
                    !self.active.as_ref().is_some_and(|active| {
                        &active.thread_id == thread && &active.target_id == target
                    })
                })
                .and_then(|pos| self.target_order.remove(pos))
            else {
                break;
            };
            self.bindings.remove(&evicted);
            self.active_tools.remove(&evicted);
        }
    }

    /// Clears any residual active overlay belonging to a finished `run_id` (including bind-only,
    /// launch-only, or post-screenshot overlays with no active phase entry). Uses `reason: "idle"`
    /// so the shared macOS helper does not terminate its `McpNativeSession`.
    pub fn unbind_run(&mut self, run_id: &str) -> Option<Value> {
        self.live_cursors.retain(|_, candidate| {
            candidate
                .snapshot
                .as_ref()
                .is_none_or(|snap| snap.identity.run_id.as_str() != run_id)
        });
        if let Some(active) = self
            .active
            .as_ref()
            .filter(|a| a.run_id.as_deref() == Some(run_id))
        {
            let key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(key);
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Ends a turn for `thread_id` / `turn_id`: hides any active overlay for that turn on the
    /// macOS fd-3 helper and queues `host_cursor_forget` keys for daemon-backed transports.
    pub fn end_turn(&mut self, thread_id: &ThreadId, turn_id: &str) -> Option<Value> {
        let mut turn_keys: Vec<String> = self
            .owners
            .keys()
            .filter(|k| k.turn_id == turn_id)
            .map(|k| host_cursor_key(thread_id, &k.target_id))
            .collect();
        self.owners.retain(|k, _| k.turn_id != turn_id);
        self.owner_order.retain(|k| k.turn_id != turn_id);
        self.turn_active.retain(|k, _| k.turn_id != turn_id);
        self.turn_order.retain(|k| k.turn_id != turn_id);
        self.live_cursors.retain(|(t, _), candidate| {
            t != thread_id
                || candidate
                    .snapshot
                    .as_ref()
                    .is_none_or(|snap| snap.identity.turn_id != turn_id)
        });
        let matches_active = self.active.as_ref().is_some_and(|a| {
            &a.thread_id == thread_id && a.identity.as_ref().is_none_or(|id| id.turn_id == turn_id)
        });
        if matches_active && let Some(active) = self.active.take() {
            turn_keys.push(host_cursor_key(&active.thread_id, &active.target_id));
            self.visible_on_helper = false;
            for key in turn_keys {
                self.push_cursor_forget(key);
            }
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        for key in turn_keys {
            self.push_cursor_forget(key);
        }
        None
    }

    /// Resets transient helper state after a driver restart (a fresh helper draws nothing yet).
    pub fn reset_for_new_driver(&mut self) {
        self.owners.clear();
        self.owner_order.clear();
        self.turn_active.clear();
        self.turn_order.clear();
        self.active = None;
        self.capturing = 0;
        self.visible_on_helper = false;
        self.pending_cursor_forgets.clear();
        self.live_cursors.clear();
    }

    /// Returns the latest active host-clock-stamped cursor candidate for `(thread_id, window_id)`
    /// unless a safety suppression is holding the overlay hidden.
    pub fn live_cursor_for(
        &self,
        thread_id: &ThreadId,
        window_id: u64,
    ) -> Option<LiveFrameCursorCandidate> {
        if self.suppressed.is_some() {
            return None;
        }
        self.live_cursors
            .get(&(thread_id.clone(), window_id))
            .cloned()
    }

    /// Drains cursor keys queued for `host_cursor_forget` on daemon-backed transports (Windows,
    /// Linux, and daemon-backed macOS) after unbind, turn-end, or safety suppression transitions.
    pub fn drain_pending_cursor_forgets(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_cursor_forgets)
    }

    /// Projects the currently active desktop overlay state into a monotonic cross-OS
    /// [HostCursorFrame] at global screen coordinates `(x, y)` for daemon-backed transports.
    ///
    /// Returns `None` if no target is active, if `(x, y)` is non-finite, or if capture/suppression
    /// is holding the cursor hidden (in which case a `visible: false` frame is emitted only when
    /// explicitly requested via [Self::build_hidden_host_cursor_frame]).
    pub fn build_active_host_cursor_frame(
        &self,
        emitter: &mut HostCursorEmitter,
        config: &HostCursorConfig,
        x: f64,
        y: f64,
    ) -> Option<HostCursorFrame> {
        let active = self.active.as_ref()?;
        let key = host_cursor_key(&active.thread_id, &active.target_id);
        let visible = self.capturing == 0
            && self.suppressed.is_none()
            && !is_hidden_phase(&active.phase)
            && config.show_agent_cursor
            && config.agent_cursor_enabled
            && active.overlay_enabled;
        let pressed = visible && matches!(active.phase, AgentCursorPhase::Acting);
        let label = if config.show_session_label() {
            active
                .label
                .as_deref()
                .or(Some(active.binding.cursor_label.as_str()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        let cue = match active.tool.as_deref() {
            Some("click" | "right_click" | "double_click") => {
                Some(crate::cua::cursor_sync::HostCursorCue::Click)
            }
            Some("type_text" | "press_key" | "hotkey" | "set_value") => {
                Some(crate::cua::cursor_sync::HostCursorCue::Type)
            }
            Some("scroll") => Some(crate::cua::cursor_sync::HostCursorCue::Scroll),
            Some("drag") => Some(crate::cua::cursor_sync::HostCursorCue::Drag),
            Some("wait" | "wait_for_window_settle") => {
                Some(crate::cua::cursor_sync::HostCursorCue::Wait)
            }
            _ => match active.phase {
                AgentCursorPhase::Moving => Some(crate::cua::cursor_sync::HostCursorCue::Look),
                AgentCursorPhase::Acting => Some(crate::cua::cursor_sync::HostCursorCue::Click),
                AgentCursorPhase::Thinking | AgentCursorPhase::Yielded => {
                    Some(crate::cua::cursor_sync::HostCursorCue::Wait)
                }
                AgentCursorPhase::Resting => Some(crate::cua::cursor_sync::HostCursorCue::Idle),
                _ => None,
            },
        };
        let tone = if active.needs_you || matches!(active.phase, AgentCursorPhase::Yielded) {
            Some(crate::cua::cursor_sync::HostCursorTone::NeedsYou)
        } else if visible {
            Some(crate::cua::cursor_sync::HostCursorTone::Accent)
        } else {
            Some(crate::cua::cursor_sync::HostCursorTone::Muted)
        };
        emitter
            .next_frame(&key, x, y, visible, pressed)
            .map(|frame| frame.with_metadata(label, cue, None, tone))
    }

    pub(super) fn push_cursor_forget(&mut self, key: String) {
        if !key.trim().is_empty() && !self.pending_cursor_forgets.contains(&key) {
            self.pending_cursor_forgets.push(key);
        }
    }

    pub(super) fn queue_all_active_forgets(&mut self) {
        let keys: Vec<String> = self
            .bindings
            .keys()
            .map(|(t, target)| host_cursor_key(t, target))
            .collect();
        for key in keys {
            self.push_cursor_forget(key);
        }
        if let Some(active) = self.active.as_ref() {
            let active_key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(active_key);
        }
    }

    pub(super) fn accepts_scoped(
        &self,
        identity: &AgentCursorOwner,
        phase: &AgentCursorPhase,
        allow_same_sequence: bool,
    ) -> bool {
        let owner_key = OwnerKey::from_owner(identity);
        if let Some(prev) = self.owners.get(&owner_key)
            && !accepts_same_owner(prev, identity, phase, allow_same_sequence)
        {
            return false;
        }
        let turn_key = TurnKey::from_owner(identity);
        if let Some(turn) = self.turn_active.get(&turn_key)
            && turn.target_id != identity.target_id
        {
            // Different target within the SAME turn (A -> B -> A): any strictly older generation
            // (< turn.generation) is always stale even after the newer target ends (e.g. a
            // replayed same-sequence overlayOnly event for A after B is evicted). Equal generation
            // cannot overtake a live target.
            let allowed = identity.generation > turn.generation
                || (identity.generation == turn.generation && turn.hidden);
            if !allowed {
                return false;
            }
        }
        true
    }

    pub(super) fn record_scoped(&mut self, identity: &AgentCursorOwner, hidden: bool) {
        let owner_key = OwnerKey::from_owner(identity);
        self.owners.insert(
            owner_key.clone(),
            AcceptedOwner {
                identity: identity.clone(),
                hidden,
            },
        );
        if let Some(pos) = self.owner_order.iter().position(|k| k == &owner_key) {
            self.owner_order.remove(pos);
        }
        self.owner_order.push_back(owner_key);
        let active_key = self
            .active
            .as_ref()
            .and_then(|a| a.identity.as_ref())
            .map(OwnerKey::from_owner);
        while self.owner_order.len() > MAX_TRACKED_OWNERS {
            if let Some(pos) = self
                .owner_order
                .iter()
                .position(|k| active_key.as_ref() != Some(k))
            {
                if let Some(evicted) = self.owner_order.remove(pos) {
                    self.owners.remove(&evicted);
                }
            } else {
                break;
            }
        }
        let turn_key = TurnKey::from_owner(identity);
        let update_turn = self.turn_active.get(&turn_key).is_none_or(|prev| {
            prev.target_id == identity.target_id
                || identity.generation > prev.generation
                || (identity.generation == prev.generation && prev.hidden)
        });
        if update_turn {
            self.turn_active.insert(
                turn_key.clone(),
                TurnRecord {
                    target_id: identity.target_id.clone(),
                    generation: identity.generation,
                    hidden,
                },
            );
            if let Some(pos) = self.turn_order.iter().position(|k| k == &turn_key) {
                self.turn_order.remove(pos);
            }
            self.turn_order.push_back(turn_key);
            let active_turn_key = self
                .active
                .as_ref()
                .and_then(|a| a.identity.as_ref())
                .map(TurnKey::from_owner);
            while self.turn_order.len() > MAX_TRACKED_OWNERS {
                if let Some(pos) = self
                    .turn_order
                    .iter()
                    .position(|k| active_turn_key.as_ref() != Some(k))
                {
                    if let Some(evicted) = self.turn_order.remove(pos) {
                        self.turn_active.remove(&evicted);
                    }
                } else {
                    break;
                }
            }
        }
    }
}
