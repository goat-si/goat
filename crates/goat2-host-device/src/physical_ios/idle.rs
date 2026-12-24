use super::{PhysicalIosBackend, PhysicalIosError};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, PoisonError,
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
    /// A keep-awake start is talking to the device right now (at most one per device).
    keep_awake_in_flight: bool,
    /// Bumped by every release (sleep, pause, shutdown): a start that began under an older
    /// value lost a race with that release and must be undone.
    keep_awake_epoch: u64,
    stop_media_confirmed: bool,
    /// Failed tunnel closes in a row, and when the next one may run.
    close_failures: u8,
    close_retry_after: Option<Instant>,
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
            keep_awake_in_flight: false,
            keep_awake_epoch: 0,
            stop_media_confirmed: false,
            close_failures: 0,
            close_retry_after: None,
            session_generation: 0,
            paused: false,
        }
    }
}
impl Device {
    fn close_due(&self, now: Instant) -> bool {
        self.close_retry_after.is_none_or(|at| now >= at)
    }
}
type Devices = Arc<Mutex<HashMap<String, Device>>>;
/// After a failed keep-awake start, wait this long before asking the sidecar again so a
/// device without power-assertion support is not re-probed on every action.
const KEEP_AWAKE_RETRY_BACKOFF: Duration = Duration::from_secs(30);
/// A keep-awake confirmation older than this is re-checked on the next activity (the sidecar's
/// start is idempotent), so a sidecar that lost its RSD and keep-awake is noticed and restarted.
const KEEP_AWAKE_REVALIDATE_AFTER: Duration = Duration::from_secs(15);
/// Bound on one keep-awake start; the daemon answers in milliseconds when healthy, and a start
/// that does not answer must not hold anything that screenshots or control wait on.
const KEEP_AWAKE_CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// A tunnel close needs the service to itself, so a failing one is tried at most this often. After
/// the last try the device counts as closed, and stopping the idle daemon drops what it still holds.
const TUNNEL_CLOSE_ATTEMPTS: u8 = 3;
const TUNNEL_CLOSE_RETRY_BACKOFF: Duration = Duration::from_secs(30);
pub struct ViewerGuard {
    devices: Devices,
    udid: String,
    released: AtomicBool,
}
impl ViewerGuard {
    pub fn release(&self) {
        if !self.released.swap(true, Ordering::AcqRel)
            && let Some(d) = self
                .devices
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_mut(&self.udid)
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
        let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
        d.last_activity = now;
        d.state = DeviceIdleState::ActiveStreaming;
        d.close_failures = 0;
        d.close_retry_after = None;
        d.session_generation = d.session_generation.wrapping_add(1);
    }
    pub fn acquire_viewer_at(&self, udid: &str, now: Instant) -> ViewerGuard {
        let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
        d.active_viewers += 1;
        d.last_activity = now;
        d.state = DeviceIdleState::ActiveStreaming;
        d.close_failures = 0;
        d.close_retry_after = None;
        d.session_generation = d.session_generation.wrapping_add(1);
        ViewerGuard {
            devices: self.devices.clone(),
            udid: udid.into(),
            released: AtomicBool::new(false),
        }
    }
    pub fn device_state(&self, udid: &str) -> Option<DeviceIdleState> {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(udid)
            .map(|d| d.state)
    }
    pub fn active_viewers(&self, udid: &str) -> usize {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(udid)
            .map_or(0, |d| d.active_viewers)
    }
    /// Whether the sidecar last confirmed keep-awake holding for `udid`.
    pub fn keep_awake_active(&self, udid: &str) -> bool {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(udid)
            .is_some_and(|d| d.keep_awake_active)
    }
    /// Start the two-part keep-awake for an active, unpaused device. Holds no lock across the
    /// device call: one start per device is in flight at a time (others return the last known
    /// state at once), the call is bounded, and a start overtaken by a sleep, pause or shutdown
    /// is released again, so the release always wins. The device call runs in its own task, so
    /// a caller that stops waiting leaves neither the start marked in flight nor a late start
    /// unreleased.
    pub async fn engage_keep_awake(
        &self,
        udid: &str,
        backend: Arc<dyn PhysicalIosBackend>,
    ) -> bool {
        self.engage_keep_awake_at(udid, backend, Instant::now())
            .await
    }
    /// [`Self::engage_keep_awake`] in the background, for callers (interactive actions) that
    /// must never wait on the device's power-assertion call.
    pub fn kick_keep_awake(&self, udid: &str, backend: Arc<dyn PhysicalIosBackend>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let now = Instant::now();
        let Ok(epoch) = begin_keep_awake(&self.devices, udid, now) else {
            return;
        };
        handle.spawn(finish_keep_awake(
            self.devices.clone(),
            udid.to_owned(),
            backend,
            now,
            epoch,
        ));
    }
    pub async fn engage_keep_awake_at(
        &self,
        udid: &str,
        backend: Arc<dyn PhysicalIosBackend>,
        now: Instant,
    ) -> bool {
        let epoch = match begin_keep_awake(&self.devices, udid, now) {
            Ok(epoch) => epoch,
            Err(answer) => return answer,
        };
        let start = finish_keep_awake(self.devices.clone(), udid.to_owned(), backend, now, epoch);
        // A panicked start already cleared its flight (see [`KeepAwakeFlight`]).
        tokio::spawn(start).await.unwrap_or(false)
    }
    /// Devices whose keep-awake should be holding right now: active, unpaused, and viewed or
    /// held by an open session. The reclaim pass re-checks these so an idle open viewer also
    /// notices a sidecar that lost its RSD.
    pub fn keep_awake_targets(&self, protected: &HashSet<String>) -> Vec<String> {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
        let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        let d = all
            .entry(udid.into())
            .or_insert_with(|| Device::new(Instant::now()));
        d.paused = paused;
        d.session_generation = d.session_generation.wrapping_add(1);
    }
    /// Whether an idle pass at `now` would sleep a device or close a tunnel: the only parts of
    /// a pass that need the device service to themselves.
    pub fn has_reclaim_work(&self, now: Instant, protected: &HashSet<String>) -> bool {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(id, d)| {
                let unprotected = d.paused || !protected.contains(id.as_str());
                let idle_for = now.saturating_duration_since(d.last_activity);
                d.active_viewers == 0
                    && unprotected
                    && match d.state {
                        DeviceIdleState::ActiveStreaming => {
                            d.paused || idle_for >= self.config.idle_sleep_after
                        }
                        DeviceIdleState::IdleSleeping => {
                            idle_for >= self.config.tunnel_close_after && d.close_due(now)
                        }
                        DeviceIdleState::TunnelClosed => false,
                    }
            })
    }
    async fn sleep_inner(
        &self,
        udid: &str,
        backend: &dyn PhysicalIosBackend,
        now: Instant,
    ) -> StopMediaOutcome {
        let (generation, release_keep_awake) = {
            let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
            let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
            d.hid_active = false;
            let release_keep_awake =
                d.keep_awake_active || d.keep_awake_requested || d.keep_awake_in_flight;
            d.keep_awake_active = false;
            d.keep_awake_requested = false;
            d.keep_awake_retry_after = None;
            d.keep_awake_confirmed_at = None;
            d.keep_awake_epoch = d.keep_awake_epoch.wrapping_add(1);
            (d.session_generation, release_keep_awake)
        };
        if release_keep_awake {
            match tokio::time::timeout(KEEP_AWAKE_CALL_TIMEOUT, backend.set_keep_awake(udid, false))
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "physical iOS keep-awake release failed")
                }
                Err(_) => tracing::warn!("physical iOS keep-awake release timed out"),
            }
        }
        let release = tokio::time::timeout(KEEP_AWAKE_CALL_TIMEOUT, backend.release_hid(udid))
            .await
            .unwrap_or(Err(PhysicalIosError::Timeout));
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
        let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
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
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .any(|d| d.state != DeviceIdleState::TunnelClosed)
        };
        let sleep: Vec<String> = {
            self.devices
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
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
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(id, d)| {
                    d.state == DeviceIdleState::IdleSleeping
                        && d.active_viewers == 0
                        && (d.paused || !protected.contains(id.as_str()))
                        && now.saturating_duration_since(d.last_activity)
                            >= self.config.tunnel_close_after
                        && d.close_due(now)
                })
                .map(|(id, d)| (id.clone(), d.session_generation))
                .collect()
        };
        for (id, generation) in close {
            let needs_retry_stop = {
                match self
                    .devices
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&id)
                {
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
                let still_valid = self
                    .devices
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&id)
                    .is_some_and(|d| {
                        d.session_generation == generation
                            && d.active_viewers == 0
                            && d.state == DeviceIdleState::IdleSleeping
                    });
                if !still_valid {
                    continue;
                }
            }
            let closed = backend.close_tunnel(&id).await;
            let mut all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(d) = all.get_mut(&id)
                && d.session_generation == generation
            {
                if let Err(err) = closed {
                    d.close_failures = d.close_failures.saturating_add(1);
                    tracing::warn!(
                        code = err.code(),
                        attempt = d.close_failures,
                        "closing an idle physical iOS device failed"
                    );
                    if d.close_failures < TUNNEL_CLOSE_ATTEMPTS {
                        let wait = TUNNEL_CLOSE_RETRY_BACKOFF * u32::from(d.close_failures);
                        d.close_retry_after = Some(now + wait);
                        continue;
                    }
                }
                d.close_failures = 0;
                d.close_retry_after = None;
                d.state = DeviceIdleState::TunnelClosed;
                report.closed_tunnels.push(id);
            }
        }
        let all_closed = {
            let all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
            !all.is_empty()
                && all
                    .values()
                    .all(|d| d.state == DeviceIdleState::TunnelClosed && d.active_viewers == 0)
        };
        if before && all_closed {
            let still_all_closed = {
                let all = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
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
                .unwrap_or_else(PoisonError::into_inner)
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
                if let Some(d) = self
                    .devices
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&id)
                {
                    d.state = DeviceIdleState::TunnelClosed;
                }
                report.closed_tunnels.push(id);
            }
        }
        report.stopped_sidecar = backend.stop_sidecar().await.is_ok();
        report
    }
}
/// Marks a keep-awake start in flight for `udid` and returns the release epoch it starts
/// under, or `Err(answer)` when no start is needed or allowed now (`answer` is the known
/// state).
fn begin_keep_awake(devices: &Devices, udid: &str, now: Instant) -> Result<u64, bool> {
    let mut all = devices.lock().unwrap_or_else(PoisonError::into_inner);
    let d = all.entry(udid.into()).or_insert_with(|| Device::new(now));
    if d.paused || d.state != DeviceIdleState::ActiveStreaming {
        return Err(false);
    }
    if d.keep_awake_active
        && d.keep_awake_confirmed_at
            .is_some_and(|at| now.saturating_duration_since(at) < KEEP_AWAKE_REVALIDATE_AFTER)
    {
        return Err(true);
    }
    if d.keep_awake_in_flight {
        return Err(d.keep_awake_active);
    }
    if d.keep_awake_retry_after.is_some_and(|at| now < at) {
        return Err(false);
    }
    // Stays set until a release: a start whose answer is lost may still have taken effect.
    d.keep_awake_requested = true;
    d.keep_awake_in_flight = true;
    Ok(d.keep_awake_epoch)
}

/// One keep-awake start that [`begin_keep_awake`] marked in flight. Landing it clears the mark
/// under the caller's lock; dropping it unlanded (a panic, a runtime going away) clears it too
/// and leaves the start counted as requested, so the next sleep or pause releases it.
struct KeepAwakeFlight {
    devices: Devices,
    udid: String,
    landed: bool,
}
impl KeepAwakeFlight {
    fn land(&mut self, d: &mut Device) {
        d.keep_awake_in_flight = false;
        self.landed = true;
    }
}
impl Drop for KeepAwakeFlight {
    fn drop(&mut self) {
        if self.landed {
            return;
        }
        let mut all = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(d) = all.get_mut(&self.udid) {
            d.keep_awake_in_flight = false;
            d.keep_awake_requested = true;
        }
    }
}

/// The device side of a start [`begin_keep_awake`] marked in flight at release `epoch`. Owns
/// everything it needs so it runs to its end in its own task, whoever stops waiting for it.
async fn finish_keep_awake(
    devices: Devices,
    udid: String,
    backend: Arc<dyn PhysicalIosBackend>,
    now: Instant,
    epoch: u64,
) -> bool {
    let mut flight = KeepAwakeFlight {
        devices: devices.clone(),
        udid: udid.clone(),
        landed: false,
    };
    let udid = udid.as_str();
    let result = tokio::time::timeout(KEEP_AWAKE_CALL_TIMEOUT, backend.set_keep_awake(udid, true))
        .await
        .unwrap_or(Err(PhysicalIosError::Timeout));
    if let Err(err) = &result {
        tracing::warn!(error = %err, "physical iOS keep-awake start failed");
    }
    let active = matches!(result, Ok(true));
    {
        let mut all = devices.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(d) = all.get_mut(udid)
            && d.keep_awake_epoch == epoch
            && !d.paused
            && d.state == DeviceIdleState::ActiveStreaming
        {
            flight.land(d);
            d.keep_awake_active = active;
            d.keep_awake_confirmed_at = active.then_some(now);
            d.keep_awake_retry_after = (!active).then(|| now + KEEP_AWAKE_RETRY_BACKOFF);
            return active;
        }
    }
    // A sleep, pause or shutdown released keep-awake while this start was in flight, and the
    // start may have reached the device after that release: release it again. The start stays
    // marked in flight until then, so no newer start can be undone by this release.
    let released =
        match tokio::time::timeout(KEEP_AWAKE_CALL_TIMEOUT, backend.set_keep_awake(udid, false))
            .await
        {
            Ok(Ok(_)) => true,
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "physical iOS keep-awake release failed");
                false
            }
            Err(_) => {
                tracing::warn!("physical iOS keep-awake release timed out");
                false
            }
        };
    if let Some(d) = devices
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(udid)
    {
        flight.land(d);
        // Not known released: the next sleep or pause releases it again.
        d.keep_awake_requested |= !released;
    }
    false
}
