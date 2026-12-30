//! Pause/resume, control mode toggles, stream/input channel opening, idle reclaim, and
//! shutdown lifecycle on [`PhysicalIosService`].

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use goat2_host_kit::locked::Locked as _;

use super::*;

/// Longest an idle reclaim pass waits for in-flight requests before deferring to the next sweep.
const RECLAIM_GATE_WAIT: Duration = Duration::from_secs(2);

impl PhysicalIosService {
    pub async fn pause(&self, id: &str) -> Result<StopMediaOutcome, PhysicalIosError> {
        let id = validate_udid(id)?;
        // Flip policy and revoke open sessions immediately before awaiting the per-device lock.
        {
            let mut policies = self.policies.locked();
            let policy = policies.entry(id.clone()).or_default();
            policy.paused = true;
            policy.pauses += 1;
        }
        let epoch = self.bump_control_epoch(&id);
        self.clear_active_live_touches_for_device(&id);
        self.leases.locked().revoke_udid(&id);
        self.revoke_device(&id);
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        self.idle.set_paused(&id, true);
        // Synchronize revocation with sidecar immediately WITHOUT waiting on the per-UDID lock,
        // so any already-accepted in-flight sidecar request aborts before final HID injection.
        // If sidecar fails to acknowledge, SidecarBackend fences/terminates the sidecar fail-closed.
        let revoke_res = self.backend.revoke_control(&id, epoch).await;
        let pause_res = self.backend.pause_device(&id).await;
        self.ensure_running()?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.ensure_running()?;
        let outcome = self
            .idle
            .sleep_device_now(&id, self.backend.as_ref(), Instant::now())
            .await;
        if let Err(err) = revoke_res.and(pause_res) {
            return Ok(StopMediaOutcome::Failed(err.code().into()));
        }
        Ok(outcome)
    }

    pub async fn resume(&self, id: &str) -> Result<(), PhysicalIosError> {
        self.resume_unless_paused_since(id, self.pause_count(id))
            .await
    }

    /// How often the device was paused so far.
    pub fn pause_count(&self, id: &str) -> u64 {
        let Ok(id) = validate_udid(id) else {
            return 0;
        };
        let policies = self.policies.locked();
        policies.get(&id).map_or(0, |policy| policy.pauses)
    }

    /// Resumes the device unless it was paused again after `pauses` was read. That pause stays.
    pub async fn resume_unless_paused_since(
        &self,
        id: &str,
        pauses: u64,
    ) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        if self.pause_count(&id) != pauses {
            return Err(PhysicalIosError::DevicePaused);
        }
        self.backend.resume_device(&id).await?;
        let paused_again = {
            let mut policies = self.policies.locked();
            let policy = policies.entry(id.clone()).or_default();
            policy.paused = policy.pauses != pauses;
            policy.paused
        };
        if paused_again {
            self.backend.pause_device(&id).await?;
            return Err(PhysicalIosError::DevicePaused);
        }
        self.clear_active_live_touches_for_device(&id);
        self.idle.set_paused(&id, false);
        Ok(())
    }

    pub async fn set_control_mode(&self, id: &str, enabled: bool) -> Result<(), PhysicalIosError> {
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let epoch = if !enabled {
            // A person's choice: the USB default never changes it again (auto_usb off).
            let mut policies = self.policies.locked();
            let policy = policies.entry(id.clone()).or_default();
            policy.allow_control = false;
            policy.auto_usb = false;
            drop(policies);
            let epoch = self.bump_control_epoch(&id);
            self.clear_active_live_touches_for_device(&id);
            self.leases.locked().revoke_udid(&id);
            self.revoke_device(&id);
            Some(epoch)
        } else {
            self.clear_active_live_touches_for_device(&id);
            None
        };
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        if let Some(epoch) = epoch {
            self.backend.revoke_control(&id, epoch).await?;
        }
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        {
            let mut policies = self.policies.locked();
            let policy = policies.entry(id.clone()).or_default();
            policy.allow_control = enabled;
            policy.auto_usb = false;
        }
        if !enabled {
            self.ensure_running()?;
            let _ = self.backend.release_hid(&id).await;
        }
        Ok(())
    }

    pub async fn stop_all_streams(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        tokio::time::timeout(
            self.idle.stop_media_timeout(),
            self.backend.stop_media_stream(&id, true),
        )
        .await
        .map_err(|_| PhysicalIosError::Timeout)?
    }

    pub async fn open_stream_viewer(
        &self,
        id: &str,
        format: Option<&str>,
    ) -> Result<(SidecarWsEndpoint, ViewerGuard), PhysicalIosError> {
        self.open_stream_for(id, format, InputSource::Agent).await
    }

    /// Only the authenticated operator and media ticket route can open an uncurtained viewer.
    pub(super) async fn open_stream_for(
        &self,
        id: &str,
        format: Option<&str>,
        source: InputSource,
    ) -> Result<(SidecarWsEndpoint, ViewerGuard), PhysicalIosError> {
        let format = normalize_stream_format(format)?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_for(&id, false, source)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.ensure_for(&id, false, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        // Whether this device has live video is the backend's capability answer, not its iOS version.
        let devices = self.list_devices_inner(Some(&id)).await?;
        if !devices.iter().any(|d| d.udid.eq_ignore_ascii_case(&id)) {
            return Err(PhysicalIosError::NotFound);
        }
        let endpoint = match source {
            InputSource::Agent => {
                self.backend
                    .stream_ws_endpoint_for_format(&id, format)
                    .await?
            }
            InputSource::Operator => self.backend.operator_stream_endpoint(&id, format).await?,
        };
        self.ensure_for(&id, false, source)?;
        let viewer = self.idle.acquire_viewer_at(&id, Instant::now());
        // The control lock is not needed for keep-awake, and holding it across that device call
        // would stall input and pause for its duration.
        drop(_guard);
        // A viewed phone stays awake even in read-only mode; released on pause, idle or close.
        self.idle.engage_keep_awake(&id, self.backend.clone()).await;
        Ok((endpoint, viewer))
    }

    pub async fn open_input_channel(
        &self,
        id: &str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        let endpoint = self.backend.input_ws_endpoint(&id).await?;
        self.ensure(&id, true)?;
        self.idle.engage_keep_awake(&id, self.backend.clone()).await;
        Ok(endpoint)
    }

    /// Whether the two-part keep-awake is currently holding for `id` (last sidecar answer).
    pub fn keep_awake_active(&self, id: &str) -> bool {
        validate_udid(id).is_ok_and(|id| self.idle.keep_awake_active(&id))
    }

    pub async fn reclaim_idle_at(&self, now: Instant) -> IdleStepReport {
        self.reclaim_idle_at_protecting(now, &std::collections::HashSet::new())
            .await
    }

    /// Idle reclaim that keeps devices with an open thread session (canonical UDIDs in
    /// `protected`) awake and tunneled even with no stream viewer; pause still releases them.
    ///
    /// Sleeping a device, closing a tunnel or stopping the sidecar needs the service to itself
    /// (no request may lose the sidecar mid-flight), so only a pass with such work takes the
    /// activity gate for writing, and only for a bounded wait: a queued writer holds back every
    /// new request (screenshots included), and a pass that cannot get the gate runs again on the
    /// next sweep. Keep-awake revalidation is a device call per viewed phone and runs beside
    /// requests on the read side.
    pub async fn reclaim_idle_at_protecting(
        &self,
        now: Instant,
        protected: &std::collections::HashSet<String>,
    ) -> IdleStepReport {
        let list_idle_due = || {
            !self.has_device_activity.load(Ordering::Acquire)
                && self.last_list_activity.locked().is_some_and(|last| {
                    now.saturating_duration_since(last) >= self.list_idle_close_after
                })
        };
        let mut report = IdleStepReport::default();
        if self.idle.has_reclaim_work(now, protected) || list_idle_due() {
            let Ok(_activity) =
                tokio::time::timeout(RECLAIM_GATE_WAIT, self.activity_gate.write()).await
            else {
                tracing::debug!("physical iOS idle reclaim deferred: requests in flight");
                return report;
            };
            if self.shutting_down.load(Ordering::Acquire) {
                return report;
            }
            report = self
                .idle
                .step_at_protecting(self.backend.as_ref(), now, protected)
                .await;
            if report.stopped_sidecar {
                self.has_device_activity.store(false, Ordering::Release);
                *self.last_list_activity.locked() = None;
                return report;
            }
            if report.slept.is_empty()
                && report.closed_tunnels.is_empty()
                && !self.has_device_activity.load(Ordering::Acquire)
            {
                let last_list = *self.last_list_activity.locked();
                if last_list.is_some_and(|last| {
                    now.saturating_duration_since(last) >= self.list_idle_close_after
                }) && self.backend.stop_sidecar().await.is_ok()
                {
                    report.stopped_sidecar = true;
                    let mut activity = self.last_list_activity.locked();
                    if *activity == last_list {
                        *activity = None;
                    }
                    return report;
                }
            }
        }
        let _activity = self.activity_gate.read().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return report;
        }
        futures_util::future::join_all(self.idle.keep_awake_targets(protected).iter().map(|id| {
            self.idle
                .engage_keep_awake_at(id, self.backend.clone(), now)
        }))
        .await;
        report
    }

    #[cfg(test)]
    pub(crate) fn idle_acquire_viewer_for_test(&self, id: &str, now: Instant) -> ViewerGuard {
        self.idle.acquire_viewer_at(id, now)
    }

    #[cfg(test)]
    pub(crate) fn active_viewers_for_test(&self, id: &str) -> usize {
        self.idle.active_viewers(id)
    }

    pub async fn shutdown(&self) -> IdleStepReport {
        self.shutting_down.store(true, Ordering::Release);
        self.clear_all_active_live_touches();
        self.backend.seal_shutdown();
        self.revoke();
        *self.last_list_activity.locked() = None;
        let timeout = self
            .idle
            .stop_media_timeout()
            .saturating_mul(3)
            .max(Duration::from_secs(10));
        // seal_shutdown() permanently prevents cold-starting any new sidecar and cancels any
        // in-flight install/startup immediately; wait briefly for active RPCs, then force stop.
        let gate_guard = match tokio::time::timeout(
            Duration::from_millis(250),
            self.activity_gate.write(),
        )
        .await
        {
            Ok(guard) => Some(guard),
            Err(_) => {
                let _ = tokio::time::timeout(timeout, self.backend.stop_sidecar()).await;
                tokio::time::timeout(timeout, self.activity_gate.write())
                    .await
                    .ok()
            }
        };
        let Some(_activity) = gate_guard else {
            return IdleStepReport {
                stopped_sidecar: matches!(
                    tokio::time::timeout(timeout, self.backend.stop_sidecar()).await,
                    Ok(Ok(()))
                ),
                ..Default::default()
            };
        };
        match tokio::time::timeout(
            timeout,
            self.idle
                .shutdown_all(self.backend.as_ref(), Instant::now()),
        )
        .await
        {
            Ok(report) => report,
            Err(_) => IdleStepReport {
                stopped_sidecar: matches!(
                    tokio::time::timeout(timeout, self.backend.stop_sidecar()).await,
                    Ok(Ok(()))
                ),
                ..Default::default()
            },
        }
    }
}
