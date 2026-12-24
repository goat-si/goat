//! `DeviceService` restart of a device hub that exited while a session still needs it.
use super::*;

/// Shortest time between two hub starts made for proxied requests, counted from the end of the last one: a hub that
/// cannot start, or dies again at once, is not started for every retry of a stream.
const HUB_RESTART_COOLDOWN: Duration = Duration::from_secs(30);

/// Bound on attaching the open Simulators' streams to a restarted hub.
const REATTACH_TIMEOUT: Duration = Duration::from_secs(30);

/// When a proxied request last started the hub.
#[derive(Default)]
pub(super) struct HubRestartCooldown {
    last: StdMutex<Option<Instant>>,
}

impl HubRestartCooldown {
    fn is_over(&self, now: Instant) -> bool {
        self.last
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none_or(|at| now.saturating_duration_since(at) >= HUB_RESTART_COOLDOWN)
    }

    fn begin(&self, now: Instant) {
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(now);
    }
}

impl DeviceService {
    /// Origin of the running hub. When the hub is gone while device support is on and a session needs it, it is
    /// started again first; every other case is `None`.
    pub(crate) async fn hub_origin_or_restart(self: &Arc<Self>) -> Option<String> {
        if let Some(origin) = self.host.hub_origin().await {
            return Some(origin);
        }
        if !self.may_restart_hub() {
            return None;
        }
        // On its own task: a client that gives up must not kill a hub that is half way up.
        let service = self.clone();
        tokio::spawn(async move { service.restart_hub_for_sessions().await })
            .await
            .ok()
            .flatten()
    }

    fn may_restart_hub(&self) -> bool {
        self.is_enabled_and_active()
            && self.hub_restart.is_over(Instant::now())
            && !self.hub_sessions().is_empty()
    }

    /// Open sessions the hub serves; a physical iPhone or iPad has its own daemon.
    fn hub_sessions(&self) -> Vec<DeviceSession> {
        let sessions = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .sessions
            .clone();
        sessions
            .into_iter()
            .filter(|s| {
                s.host_id == LOCAL_DEVICE_HOST_ID
                    && !self.is_known_physical_ios(&s.host_id, &s.device_id)
            })
            .collect()
    }

    async fn restart_hub_for_sessions(&self) -> Option<String> {
        let ready = {
            let _lifecycle = self.lifecycle_lock.lock().await;
            // Requests that waited here share the hub, or the failure, of the first one.
            if let Some(origin) = self.host.hub_origin().await {
                return Some(origin);
            }
            if !self.may_restart_hub() {
                return None;
            }
            self.hub_restart.begin(Instant::now());
            let started = self.readiness_locked(LOCAL_DEVICE_HOST_ID).await;
            self.hub_restart.begin(Instant::now());
            started.ok()?
        };
        tracing::info!("restarted the device hub for an open session");
        self.reattach_simulators(&ready.origin).await;
        Some(ready.origin)
    }

    /// A new hub knows no Simulator stream yet: attach those of the open sessions.
    async fn reattach_simulators(&self, origin: &str) {
        let sessions = self.hub_sessions();
        let simulators: Vec<DeviceSummary> = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .devices
            .iter()
            .filter(|d| {
                d.platform == DevicePlatform::Ios
                    && d.booted
                    && sessions
                        .iter()
                        .any(|s| s.host_id == d.host_id && s.device_id == d.id)
            })
            .cloned()
            .collect();
        let attach = futures_util::future::join_all(
            simulators
                .iter()
                .map(|device| operations::attach_device(self.host.http(), origin, device)),
        );
        let attached = tokio::time::timeout(REATTACH_TIMEOUT, attach).await;
        if !attached.is_ok_and(|results| results.iter().all(Result::is_ok)) {
            tracing::warn!("a Simulator stream could not be attached to the restarted device hub");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b1_the_restart_cooldown_ends() {
        let cooldown = HubRestartCooldown::default();
        let t0 = Instant::now();
        assert!(cooldown.is_over(t0));
        cooldown.begin(t0);
        assert!(!cooldown.is_over(t0 + HUB_RESTART_COOLDOWN / 2));
        assert!(cooldown.is_over(t0 + HUB_RESTART_COOLDOWN));
    }
}
