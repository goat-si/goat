use super::PhysicalIosBackend;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceIdleState {
    ActiveStreaming,
    IdleSleeping,
    TunnelClosed,
}
#[derive(Debug, Clone)]
pub struct IdleReclaimConfig {
    pub idle_sleep_after: Duration,
    pub stop_media_timeout: Duration,
    pub tunnel_close_after: Duration,
}
impl Default for IdleReclaimConfig {
    fn default() -> Self {
        Self {
            idle_sleep_after: Duration::from_secs(45),
            stop_media_timeout: Duration::from_secs(6),
            tunnel_close_after: Duration::from_secs(300),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopMediaOutcome {
    Stopped,
    TimedOut,
    Failed(String),
}
#[derive(Debug, Default)]
pub struct IdleStepReport {
    pub slept: Vec<(String, StopMediaOutcome)>,
    pub closed_tunnels: Vec<String>,
    pub stopped_sidecar: bool,
}
struct Device {
    state: DeviceIdleState,
    active_viewers: usize,
    last_activity: Instant,
    slept_at: Option<Instant>,
    hid_active: bool,
    keep_awake_active: bool,
    keep_awake_requested: bool,
    keep_awake_retry_after: Option<Instant>,
    keep_awake_confirmed_at: Option<Instant>,
    stop_media_confirmed: bool,
    session_generation: u64,
    paused: bool,
}
impl Device {
    fn new(now: Instant) -> Self {
        Self {
            state: DeviceIdleState::ActiveStreaming,
            active_viewers: 0,
            last_activity: now,
            slept_at: None,
            hid_active: false,
            keep_awake_active: false,
            keep_awake_requested: false,
            keep_awake_retry_after: None,
            keep_awake_confirmed_at: None,
            stop_media_confirmed: false,
            session_generation: 0,
            paused: false,
        }
    }
}
type Devices = Arc<Mutex<HashMap<String, Device>>>;
/// After a failed keep-awake start, wait this long before asking the sidecar again so a
/// device without power-assertion support is not re-probed on every action.
const KEEP_AWAKE_RETRY_BACKOFF: Duration = Duration::from_secs(30);
/// A keep-awake confirmation older than this is re-checked on the next activity (the sidecar's
/// start is idempotent), so a sidecar that lost its RSD and keep-awake is noticed and restarted.
const KEEP_AWAKE_REVALIDATE_AFTER: Duration = Duration::from_secs(15);
pub struct ViewerGuard {
    devices: Devices,
    udid: String,
    released: AtomicBool,
}
impl ViewerGuard {
    pub fn release(&self) {
        if !self.released.swap(true, Ordering::AcqRel)
            && let Some(d) = self.devices.lock().unwrap().get_mut(&self.udid)
        {
            d.active_viewers = d.active_viewers.saturating_sub(1);
            d.last_activity = Instant::now();
        }
    }
}
impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.release();
    }
}
pub struct IdleReclaimer {
    config: IdleReclaimConfig,
    devices: Devices,
    operation: tokio::sync::Mutex<()>,
}
impl IdleReclaimer {
    pub fn new(config: IdleReclaimConfig) -> Self {
        Self {
            config,
            devices: Arc::new(Mutex::new(HashMap::new())),
            operation: tokio::sync::Mutex::new(()),
        }
    }
    pub fn stop_media_timeout(&self) -> Duration {
        self.config.stop_media_timeout
    }
    pub fn record_activity_at(&self, udid: &str, now: Instant) {
        let mut all = self.devices.lock().unwrap();
        let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
        d.last_activity = now;
        d.state = DeviceIdleState::ActiveStreaming;
        d.session_generation = d.session_generation.wrapping_add(1);
    }
    pub fn acquire_viewer_at(&self, udid: &str, now: Instant) -> ViewerGuard {
        let mut all = self.devices.lock().unwrap();
        let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
        d.active_viewers += 1;
        d.last_activity = now;
        d.state = DeviceIdleState::ActiveStreaming;
        d.session_generation = d.session_generation.wrapping_add(1);
        ViewerGuard {
            devices: self.devices.clone(),
            udid: udid.into(),
            released: AtomicBool::new(false),
        }
    }
    pub fn device_state(&self, udid: &str) -> Option<DeviceIdleState> {
        self.devices.lock().unwrap().get(udid).map(|d| d.state)
    }
    pub fn active_viewers(&self, udid: &str) -> usize {
        self.devices
            .lock()
            .unwrap()
            .get(udid)
            .map_or(0, |d| d.active_viewers)
    }
    /// Whether the sidecar last confirmed keep-awake holding for `udid`.
    pub fn keep_awake_active(&self, udid: &str) -> bool {
        self.devices
            .lock()
            .unwrap()
            .get(udid)
            .is_some_and(|d| d.keep_awake_active)
    }
    /// Start the two-part keep-awake for an active, unpaused device. Serialized with sleep and
    /// shutdown on `operation`, so a concurrent pause or idle sleep always releases it last.
    pub async fn engage_keep_awake(&self, udid: &str, backend: &dyn PhysicalIosBackend) -> bool {
        self.engage_keep_awake_at(udid, backend, Instant::now())
            .await
    }
    pub async fn engage_keep_awake_at(
        &self,
        udid: &str,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
    ) -> bool {
        let _guard = self.operation.lock().await;
        {
            let mut all = self.devices.lock().unwrap();
            let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
            if d.paused || d.state != DeviceIdleState::ActiveStreaming {
                return false;
            }
            if d.keep_awake_active
                && d.keep_awake_confirmed_at.is_some_and(|at| {
                    now.saturating_duration_since(at) < KEEP_AWAKE_REVALIDATE_AFTER
                })
            {
                return true;
            }
            if d.keep_awake_retry_after.is_some_and(|at| now < at) {
                return false;
            }
            d.keep_awake_requested = true;
        }
        let result = backend.set_keep_awake(udid, true).await;
        if let Err(err) = &result {
            tracing::warn!(error = %err, "physical iOS keep-awake start failed");
        }
        let active = matches!(result, Ok(true));
        let mut all = self.devices.lock().unwrap();
        if let Some(d) = all.get_mut(udid) {
            d.keep_awake_active = active;
            d.keep_awake_confirmed_at = active.then_some(now);
            d.keep_awake_retry_after = (!active).then(|| now + KEEP_AWAKE_RETRY_BACKOFF);
        }
        active
    }
    /// Devices whose keep-awake should be holding right now: active, unpaused, and viewed or
    /// held by an open session. The reclaim pass re-checks these so an idle open viewer also
    /// notices a sidecar that lost its RSD.
    pub fn keep_awake_targets(&self, protected: &HashSet<String>) -> Vec<String> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, d)| {
                d.state == DeviceIdleState::ActiveStreaming
                    && !d.paused
                    && (d.active_viewers > 0 || protected.contains(id.as_str()))
            })
            .map(|(id, _)| id.clone())
            .collect()
    }
    pub fn set_paused(&self, udid: &str, paused: bool) {
        let mut all = self.devices.lock().unwrap();
        let d = all
            .entry(udid.into())
            .or_insert_with(|| Device::new(Instant::now()));
        d.paused = paused;
        d.session_generation = d.session_generation.wrapping_add(1);
    }
    async fn sleep_inner(
        &self,
        udid: &str,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
    ) -> StopMediaOutcome {
        let (generation, release_keep_awake) = {
            let mut all = self.devices.lock().unwrap();
            let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
            d.hid_active = false;
            let release_keep_awake = d.keep_awake_active || d.keep_awake_requested;
            d.keep_awake_active = false;
            d.keep_awake_requested = false;
            d.keep_awake_retry_after = None;
            d.keep_awake_confirmed_at = None;
            (d.session_generation, release_keep_awake)
        };
        if release_keep_awake && let Err(err) = backend.set_keep_awake(udid, false).await {
            tracing::warn!(error = %err, "physical iOS keep-awake release failed");
        }
        let release = backend.release_hid(udid).await;
        let stopped = tokio::time::timeout(
            self.config.stop_media_timeout,
            backend.stop_media_stream(udid, true),
        )
        .await;
        let result = match (release, stopped) {
            (_, Err(_)) => StopMediaOutcome::TimedOut,
            (_, Ok(Err(e))) | (Err(e), Ok(Ok(()))) => StopMediaOutcome::Failed(e.to_string()),
            (Ok(()), Ok(Ok(()))) => StopMediaOutcome::Stopped,
        };
        let mut all = self.devices.lock().unwrap();
        if let Some(d) = all.get_mut(udid)
            && d.session_generation == generation
        {
            d.stop_media_confirmed = matches!(result, StopMediaOutcome::Stopped);
            d.state = DeviceIdleState::IdleSleeping;
            d.slept_at = Some(now);
        }
        result
    }
    pub async fn sleep_device_now(
        &self,
        udid: &str,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
    ) -> StopMediaOutcome {
        let _guard = self.operation.lock().await;
        self.sleep_inner(udid, backend, now).await
    }
    pub async fn step_at(&self, backend: &dyn PhysicalIosBackend, now: Instant) -> IdleStepReport {
        self.step_at_protecting(backend, now, &HashSet::new()).await
    }
    /// One idle pass. Devices in `protected` (open thread sessions) count as viewed: they are
    /// neither put to sleep nor have their tunnel closed unless paused, so minimizing the
    /// window or switching threads (stream viewer gone) keeps keep-awake and the tunnel alive.
    pub async fn step_at_protecting(
        &self,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
        protected: &HashSet<String>,
    ) -> IdleStepReport {
        let _guard = self.operation.lock().await;
        let mut report = IdleStepReport::default();
        let before = {
            self.devices
                .lock()
                .unwrap()
                .values()
                .any(|d| d.state != DeviceIdleState::TunnelClosed)
        };
        let sleep: Vec<String> = {
            self.devices
                .lock()
                .unwrap()
                .iter()
                .filter(|(id, d)| {
                    d.state == DeviceIdleState::ActiveStreaming
                        && d.active_viewers == 0
                        && (d.paused
                            || (!protected.contains(id.as_str())
                                && now.saturating_duration_since(d.last_activity)
                                    >= self.config.idle_sleep_after))
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        for id in sleep {
            let outcome = self.sleep_inner(&id, backend, now).await;
            report.slept.push((id, outcome));
        }
        let close: Vec<(String, u64)> = {
            self.devices
                .lock()
                .unwrap()
                .iter()
                .filter(|(id, d)| {
                    d.state == DeviceIdleState::IdleSleeping
                        && d.active_viewers == 0
                        && (d.paused || !protected.contains(id.as_str()))
                        && now.saturating_duration_since(d.last_activity)
                            >= self.config.tunnel_close_after
                })
                .map(|(id, d)| (id.clone(), d.session_generation))
                .collect()
        };
        for (id, generation) in close {
            let needs_retry_stop = {
                match self.devices.lock().unwrap().get(&id) {
                    Some(d)
                        if d.session_generation == generation
                            && d.active_viewers == 0
                            && d.state == DeviceIdleState::IdleSleeping =>
                    {
                        Some(!d.stop_media_confirmed)
                    }
                    _ => None,
                }
            };
            let Some(retry_stop) = needs_retry_stop else {
                continue;
            };
            if retry_stop {
                let _ = self.sleep_inner(&id, backend, now).await;
                let still_valid = self.devices.lock().unwrap().get(&id).is_some_and(|d| {
                    d.session_generation == generation
                        && d.active_viewers == 0
                        && d.state == DeviceIdleState::IdleSleeping
                });
                if !still_valid {
                    continue;
                }
            }
            if backend.close_tunnel(&id).await.is_ok() {
                let mut all = self.devices.lock().unwrap();
                if let Some(d) = all.get_mut(&id)
                    && d.session_generation == generation
                {
                    d.state = DeviceIdleState::TunnelClosed;
                    report.closed_tunnels.push(id);
                }
            }
        }
        let all_closed = {
            let all = self.devices.lock().unwrap();
            !all.is_empty()
                && all
                    .values()
                    .all(|d| d.state == DeviceIdleState::TunnelClosed && d.active_viewers == 0)
        };
        if before && all_closed {
            let still_all_closed = {
                let all = self.devices.lock().unwrap();
                !all.is_empty()
                    && all
                        .values()
                        .all(|d| d.state == DeviceIdleState::TunnelClosed && d.active_viewers == 0)
            };
            if still_all_closed && backend.stop_sidecar().await.is_ok() {
                report.stopped_sidecar = true;
            }
        }
        report
    }
    pub async fn shutdown_all(
        &self,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
    ) -> IdleStepReport {
        let _guard = self.operation.lock().await;
        let mut report = IdleStepReport::default();
        let ids: Vec<(String, DeviceIdleState)> = {
            self.devices
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, d)| d.state != DeviceIdleState::TunnelClosed)
                .map(|(id, d)| (id.clone(), d.state))
                .collect()
        };
        for (id, state) in ids {
            if state == DeviceIdleState::ActiveStreaming {
                let outcome = self.sleep_inner(&id, backend, now).await;
                report.slept.push((id.clone(), outcome));
            }
            if backend.close_tunnel(&id).await.is_ok() {
                if let Some(d) = self.devices.lock().unwrap().get_mut(&id) {
                    d.state = DeviceIdleState::TunnelClosed;
                }
                report.closed_tunnels.push(id);
            }
        }
        report.stopped_sidecar = backend.stop_sidecar().await.is_ok();
        report
    }
}
