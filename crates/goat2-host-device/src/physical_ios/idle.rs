use super::PhysicalIosBackend;
use std::{
    collections::HashMap,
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
            stop_media_confirmed: false,
            session_generation: 0,
            paused: false,
        }
    }
}
type Devices = Arc<Mutex<HashMap<String, Device>>>;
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
        let generation = {
            let mut all = self.devices.lock().unwrap();
            let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
            d.hid_active = false;
            d.keep_awake_active = false;
            d.session_generation
        };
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
                .filter(|(_, d)| {
                    d.state == DeviceIdleState::ActiveStreaming
                        && d.active_viewers == 0
                        && (d.paused
                            || now.saturating_duration_since(d.last_activity)
                                >= self.config.idle_sleep_after)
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
                .filter(|(_, d)| {
                    d.state == DeviceIdleState::IdleSleeping
                        && d.active_viewers == 0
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
