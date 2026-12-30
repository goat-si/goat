//! Control-lock leases, discrete actions, interactive 60Hz live touch, and HID release on
//! [`PhysicalIosService`].

use std::sync::atomic::Ordering;
use std::time::Instant;

use goat2_host_kit::locked::Locked as _;

use super::*;

pub(super) struct LiveTouchAuth<'a> {
    pub(super) source: InputSource,
    pub(super) owner: &'a str,
    pub(super) conn_id: u64,
    pub(super) start_agent_epoch: u64,
    pub(super) control_lease_id: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub(super) struct ActiveLiveTouch {
    pub(super) source: InputSource,
    pub(super) conn_id: u64,
    pub(super) owner: String,
    pub(super) control_epoch: u64,
    pub(super) orientation: Orientation,
}

impl PhysicalIosService {
    pub fn acquire_control_lock(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        self.acquire_control_lock_at(id, owner, ttl, Instant::now())
    }

    pub(crate) fn acquire_control_lock_with_agent_epoch(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
        agent_epoch: u64,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        let mut leases = self.leases.locked();
        self.ensure_agent_not_revoked(owner, agent_epoch)?;
        self.control_epochs.locked().entry(id.clone()).or_insert(0);
        leases.acquire_at(&id, owner, ttl, Instant::now())
    }

    pub fn acquire_control_lock_at(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
        now: Instant,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        let mut leases = self.leases.locked();
        self.control_epochs.locked().entry(id.clone()).or_insert(0);
        leases.acquire_at(&id, owner, ttl, now)
    }

    pub fn release_control_lock(
        &self,
        id: &str,
        owner: &str,
        lease: &str,
    ) -> Result<(), PhysicalIosError> {
        self.release_control_lock_at(id, owner, lease, Instant::now())
    }

    pub fn release_control_lock_at(
        &self,
        id: &str,
        owner: &str,
        lease: &str,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        let id = validate_udid(id)?;
        self.leases.locked().release_at(&id, owner, lease, now)
    }

    pub async fn execute_action(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at(id, owner, request, Instant::now())
            .await
    }

    /// A lock-only refusal supplies no foreground hints. Operators may still try HID.
    /// All other failures and all agent refusals propagate.
    async fn input_foreground(
        &self,
        id: &str,
        source: InputSource,
    ) -> Result<Option<ForegroundState>, PhysicalIosError> {
        match self.backend.input_foreground(id, source).await {
            Err(PhysicalIosError::DeviceLocked | PhysicalIosError::LockStateUnknown)
                if source == InputSource::Operator =>
            {
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    pub(crate) async fn operator_action(
        &self,
        id: &str,
        request: PhysicalActionRequest,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at_epoch(
            id,
            "operator",
            request,
            Instant::now(),
            self.agent_revocation_epoch(),
            InputSource::Operator,
        )
        .await
    }

    pub(crate) async fn execute_action_with_agent_epoch(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        agent_epoch: u64,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at_epoch(
            id,
            owner,
            request,
            Instant::now(),
            agent_epoch,
            InputSource::Agent,
        )
        .await
    }

    /// The device can change foreground after the check and before the HID event; the device-side race cannot be eliminated here.
    pub async fn execute_action_at(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        now: Instant,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        let start_agent_epoch = self.agent_revocation_epoch.load(Ordering::Acquire);
        self.execute_action_at_epoch(
            id,
            owner,
            request,
            now,
            start_agent_epoch,
            InputSource::Agent,
        )
        .await
    }

    async fn execute_action_at_epoch(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        now: Instant,
        start_agent_epoch: u64,
        source: InputSource,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        let start_epoch = self.control_epoch(&id);
        self.ensure_for(&id, true, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, now);
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        // Started in the background: an action never waits on the power-assertion call.
        self.idle.kick_keep_awake(&id, self.backend.clone());
        let control_guard = ControlGuard {
            owner,
            start_agent_epoch,
            start_epoch,
            source,
            control_lease_id: request.control_lease_id.as_deref(),
            now,
        };
        self.verify_control_guard(&id, control_guard)?;
        // Sensitive-app blocking guards agents. The person may open and use any app, banking and
        // authenticator apps included (owner mandate 2026-12-16).
        let blocked = |bundle: &str| source == InputSource::Agent && self.blocks_for_agents(bundle);
        let requested_orientation = request.orientation;
        let (mut command, orientation) = {
            let observations = self.observations.locked();
            let obs = observations.get(&id);
            if let Some(expected) = request.expected_observation_id.as_ref()
                && obs.is_none_or(|o| &o.observation_id != expected)
            {
                return Err(PhysicalIosError::StaleScreen);
            }
            // Normalized coordinates are relative to the screen as last observed, so the HID
            // rotation follows the caller's explicit orientation, else the last observation.
            let orientation = requested_orientation
                .or_else(|| obs.map(|o| o.geometry.orientation))
                .unwrap_or(Orientation::Portrait);
            (
                resolve_action_command(request.command, obs, false, &[])?,
                orientation,
            )
        };
        if let PhysicalInputCommand::LaunchApp { bundle_id } = &command
            && blocked(bundle_id)
        {
            return Err(PhysicalIosError::BlockedBundle);
        }
        let fg = self.input_foreground(&id, source).await?;
        // Re-check revocation & control epoch AFTER awaiting foreground_state so a concurrent
        // pause() or set_control_mode(false) aborts before any HID event can be injected.
        self.verify_control_guard(&id, control_guard)?;
        if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.locked) {
            return Err(PhysicalIosError::DeviceLocked);
        }
        // Agents always fail closed on incoming calls; the person may answer or decline them.
        if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.incoming_call_detected) {
            return Err(PhysicalIosError::IncomingCallActive);
        }
        // Sensitive-app blocking is opt-in (default false for hands-free execution); when enabled,
        // enforce blocked-bundle refusal on reported foreground bundles and app launches by agents.
        if source == InputSource::Agent
            && let Some(fg) = fg.as_ref()
        {
            self.agent_may_meet(fg)?;
        }
        let mut banner_dismissed = false;
        if request.banner_guard
            && fg.as_ref().is_some_and(|f| f.top_banner_detected)
            && matches!(&command, PhysicalInputCommand::Tap { y, .. } if is_top_banner_tap(*y))
        {
            self.backend
                .send_input_for(
                    &id,
                    PhysicalInputCommand::Swipe {
                        x1: 0.5,
                        y1: 0.1,
                        x2: 0.5,
                        y2: 0.0,
                        duration_ms: 250,
                    },
                    start_epoch,
                    Orientation::Portrait,
                    source,
                )
                .await?;
            banner_dismissed = true;
            // Re-check revocation right before the final HID tap after banner dismissal.
            self.ensure_control_epoch(&id, start_epoch)?;
            self.ensure_for(&id, true, source)?;
        }
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        let text_strategy = if let PhysicalInputCommand::TypeText { text, strategy } = &mut command
        {
            let s = match *strategy {
                Some(TextInputStrategy::AsciiHid) if text.is_ascii() => TextInputStrategy::AsciiHid,
                Some(TextInputStrategy::PasteboardCmdV) => TextInputStrategy::PasteboardCmdV,
                _ => select_text_input_strategy(text),
            };
            *strategy = Some(s);
            Some(s)
        } else {
            None
        };
        match command {
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                let canonical = validate_bundle_id(&bundle_id)?;
                if blocked(&canonical) {
                    return Err(PhysicalIosError::BlockedBundle);
                }
                self.backend
                    .launch_app_for(&id, &canonical, start_epoch, source)
                    .await?
            }
            other => {
                self.backend
                    .send_input_for(&id, other, start_epoch, orientation, source)
                    .await?
            }
        };
        self.idle.record_activity_at(&id, now);
        let observation = if request.observe_after {
            if request.settle_before_observe {
                self.backend
                    .wait_stable(
                        &id,
                        WaitStableOptions {
                            stable_ms: 500,
                            timeout_ms: 5000,
                            diff_threshold: 0.01,
                        },
                    )
                    .await?;
            }
            let options = request.observe_options.unwrap_or_default();
            match source {
                // The action was sent, whatever the screen after it says. Only the screen is missing.
                InputSource::Agent => self.observe_for_agent_inner(&id, options).await.ok(),
                InputSource::Operator => Some(self.observe_inner(&id, options).await?),
            }
        } else {
            None
        };
        Ok(PhysicalActionResult {
            action_applied: true,
            banner_dismissed,
            text_strategy,
            observation,
        })
    }

    pub async fn send_live_touch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
    ) -> Result<(), PhysicalIosError> {
        let start_agent_epoch = self.agent_revocation_epoch.load(Ordering::Acquire);
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                source: InputSource::Agent,
                owner,
                conn_id: 0,
                start_agent_epoch,
                control_lease_id: None,
            },
            event,
            Instant::now(),
        )
        .await
    }

    pub(crate) async fn send_socket_touch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
        agent_epoch: u64,
        source: InputSource,
        conn_id: u64,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                owner,
                conn_id,
                start_agent_epoch: agent_epoch,
                control_lease_id: None,
                source,
            },
            event,
            Instant::now(),
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn send_live_touch_at_epoch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
        now: Instant,
        start_agent_epoch: u64,
        control_lease_id: Option<&str>,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                source: InputSource::Agent,
                owner,
                conn_id: 0,
                start_agent_epoch,
                control_lease_id,
            },
            event,
            now,
        )
        .await
    }

    /// O(1) lookup + epoch/owner/connection check for in-flight live touch updates (TouchMove,
    /// TouchEnd, TouchCancel): zero foreground_state() or AX calls.
    fn lookup_active_live_touch(
        &self,
        id: &str,
        contact_id: u8,
        start_epoch: u64,
        owner: &str,
        conn_id: u64,
    ) -> Result<ActiveLiveTouch, PhysicalIosError> {
        let active = self
            .active_live_touches
            .locked()
            .get(&(id.to_owned(), contact_id))
            .cloned();
        let Some(active) = active else {
            return Err(PhysicalIosError::InvalidInput(
                "no active touch for contact".into(),
            ));
        };
        if active.control_epoch != start_epoch {
            self.active_live_touches
                .locked()
                .remove(&(id.to_owned(), contact_id));
            return Err(self.paused_or_control_disabled(id));
        }
        if active.owner != owner || active.conn_id != conn_id {
            return Err(PhysicalIosError::ControlLockHeld);
        }
        Ok(active)
    }

    fn remove_matching_live_touch(&self, id: &str, contact_id: u8, conn_id: u64, start_epoch: u64) {
        let mut touches = self.active_live_touches.locked();
        let key = (id.to_owned(), contact_id);
        if touches
            .get(&key)
            .is_some_and(|e| e.conn_id == conn_id && e.control_epoch == start_epoch)
        {
            touches.remove(&key);
        }
    }

    async fn send_live_touch_for_connection_at_epoch(
        &self,
        id: &str,
        auth: LiveTouchAuth<'_>,
        event: PhysicalLiveTouchEvent,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        let LiveTouchAuth {
            source,
            owner,
            conn_id,
            start_agent_epoch,
            control_lease_id,
        } = auth;
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        event.validate()?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        let start_epoch = self.control_epoch(&id);
        self.ensure_for(&id, true, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, now);
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        let control_guard = ControlGuard {
            owner,
            start_agent_epoch,
            start_epoch,
            source,
            control_lease_id,
            now,
        };
        self.verify_control_guard(&id, control_guard)?;

        let contact_id = event.contact_id();
        match &event {
            PhysicalLiveTouchEvent::TouchBegin { orientation, .. } => {
                if let Some(existing) = self
                    .active_live_touches
                    .locked()
                    .get(&(id.clone(), contact_id))
                    && (existing.conn_id != conn_id || existing.owner != owner)
                {
                    return Err(PhysicalIosError::ControlLockHeld);
                }
                let effective_orientation = orientation
                    .or_else(|| {
                        self.observations
                            .locked()
                            .get(&id)
                            .map(|o| o.geometry.orientation)
                    })
                    .unwrap_or(Orientation::Portrait);
                // Always perform a fresh foreground check at TouchBegin (zero stale bypass window),
                // while TouchMove/TouchEnd/TouchCancel remain strictly O(1) with zero AX/foreground calls.
                let fg = match self.input_foreground(&id, source).await {
                    Ok(fg) => fg,
                    Err(err) => {
                        if err == PhysicalIosError::LockStateUnknown {
                            self.clear_active_live_touches_for_device(&id);
                        }
                        return Err(err);
                    }
                };
                self.verify_control_guard(&id, control_guard)?;
                if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.locked) {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(PhysicalIosError::DeviceLocked);
                }
                if fg.as_ref().is_some_and(|f| f.incoming_call_detected) {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(PhysicalIosError::IncomingCallActive);
                }
                if source == InputSource::Agent
                    && let Some(fg) = fg.as_ref()
                    && let Err(refused) = self.agent_may_meet(fg)
                {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(refused);
                }
                // Cancel-safe: record the active contact BEFORE awaiting send_live_touch so a
                // mid-await cancellation on revocation/disconnect still sees and cancels it.
                self.active_live_touches.locked().insert(
                    (id.clone(), contact_id),
                    ActiveLiveTouch {
                        source,
                        conn_id,
                        owner: owner.to_owned(),
                        control_epoch: start_epoch,
                        orientation: effective_orientation,
                    },
                );
                if let Err(err) = self
                    .backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await
                {
                    self.remove_matching_live_touch(&id, contact_id, conn_id, start_epoch);
                    return Err(err);
                }
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchMove { orientation, .. } => {
                let active =
                    self.lookup_active_live_touch(&id, contact_id, start_epoch, owner, conn_id)?;
                let effective_orientation = orientation.unwrap_or(active.orientation);
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await?;
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchEnd { orientation, .. } => {
                // Cancel-safe: look up WITHOUT removing before awaiting send_live_touch so a mid-await
                // cancellation still leaves the contact tracked for WS-exit TouchCancel + release_hid.
                let active =
                    self.lookup_active_live_touch(&id, contact_id, start_epoch, owner, conn_id)?;
                let effective_orientation = orientation.unwrap_or(active.orientation);
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await?;
                self.remove_matching_live_touch(&id, contact_id, conn_id, start_epoch);
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchCancel { .. } => {
                // Cancel-safe: remove ONLY AFTER send_live_touch completes.
                let active =
                    self.lookup_active_live_touch(&id, contact_id, start_epoch, owner, conn_id)?;
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, active.orientation, source)
                    .await?;
                self.remove_matching_live_touch(&id, contact_id, conn_id, start_epoch);
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
        }
    }

    pub(crate) async fn cancel_active_live_touches_for_connection(
        &self,
        id: &str,
        conn_id: u64,
        abnormal_exit: bool,
    ) {
        let Ok(id) = validate_udid(id) else {
            return;
        };
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        let to_cancel: Vec<_> = {
            let mut active = self.active_live_touches.locked();
            let keys: Vec<(String, u8)> = active
                .iter()
                .filter(|((udid, _), entry)| udid == &id && entry.conn_id == conn_id)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| active.remove(&k).map(|entry| (k.1, entry)))
                .collect()
        };
        if to_cancel.is_empty() || self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let mut any_cancel_failed = false;
        for (contact_id, entry) in to_cancel {
            if self
                .backend
                .send_live_touch_for(
                    &id,
                    PhysicalLiveTouchEvent::TouchCancel { contact_id },
                    entry.control_epoch,
                    entry.orientation,
                    entry.source,
                )
                .await
                .is_err()
            {
                any_cancel_failed = true;
            }
        }
        if abnormal_exit || any_cancel_failed {
            let _ = self.backend.release_hid(&id).await;
        }
    }

    pub async fn send_input(
        &self,
        id: &str,
        owner: &str,
        command: PhysicalInputCommand,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action(id, owner, Self::input_request(command))
            .await
    }

    pub(crate) async fn send_operator_input(
        &self,
        id: &str,
        command: PhysicalInputCommand,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.operator_action(id, Self::input_request(command)).await
    }

    fn input_request(command: PhysicalInputCommand) -> PhysicalActionRequest {
        PhysicalActionRequest {
            command,
            expected_observation_id: None,
            control_lease_id: None,
            call_guard: true,
            banner_guard: true,
            observe_after: false,
            settle_before_observe: false,
            observe_options: None,
            orientation: None,
        }
    }

    pub async fn launch_app(
        &self,
        id: &str,
        owner: &str,
        bundle_id: &str,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.send_input(
            id,
            owner,
            PhysicalInputCommand::LaunchApp {
                bundle_id: bundle_id.into(),
            },
        )
        .await
    }

    /// Let go of whatever the device's HID session may still hold (a person's relayed
    /// `releaseHid`). Allowed while paused or locked, like an emergency stop: it only releases.
    pub async fn release_hid(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        self.clear_active_live_touches_for_device(&id);
        self.backend.release_hid(&id).await
    }
}
