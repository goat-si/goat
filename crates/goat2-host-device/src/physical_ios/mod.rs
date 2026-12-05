//! Physical iOS service and protocol primitives.
pub mod hevc;
pub mod idle;
pub mod phone_use;
pub mod protocol;
pub mod sidecar;
pub mod stream_proxy;
#[cfg(test)]
mod tests;
pub use hevc::*;
pub use idle::*;
pub use phone_use::*;
pub use protocol::*;
pub use sidecar::*;
pub use stream_proxy::*;

use async_trait::async_trait;
use axum::http::StatusCode;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use tokio::sync::{Mutex, watch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalIosError {
    NotFound,
    InvalidInput(String),
    Unauthorized,
    Forbidden,
    OperatorOnly,
    ControlDisabled,
    DevicePaused,
    BlockedBundle,
    DeviceLocked,
    ForegroundUnknown,
    IncomingCallActive,
    StaleScreen,
    ControlLockHeld,
    UnsupportedIosVersion,
    SensorConflict9022,
    RemoteVpnBlocked,
    SidecarUnavailable(String),
    Timeout,
    UpstreamError(String),
}
impl PhysicalIosError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidInput(_) => "invalid_input",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::OperatorOnly => "operator_only",
            Self::ControlDisabled => "control_disabled",
            Self::DevicePaused => "device_paused",
            Self::BlockedBundle => "blocked_bundle",
            Self::DeviceLocked => "device_locked",
            Self::ForegroundUnknown => "foreground_unknown",
            Self::IncomingCallActive => "incoming_call_active",
            Self::StaleScreen => "stale_screen",
            Self::ControlLockHeld => "control_lock_held",
            Self::UnsupportedIosVersion => "unsupported_ios_version",
            Self::SensorConflict9022 => "sensor_conflict_9022",
            Self::RemoteVpnBlocked => "remote_vpn_blocked",
            Self::SidecarUnavailable(_) => "sidecar_unavailable",
            Self::Timeout => "timeout",
            Self::UpstreamError(_) => "upstream_error",
        }
    }
    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::InvalidInput(_) | Self::RemoteVpnBlocked => StatusCode::BAD_REQUEST,
            Self::UnsupportedIosVersion => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden | Self::OperatorOnly | Self::ControlDisabled | Self::BlockedBundle => {
                StatusCode::FORBIDDEN
            }
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::SidecarUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::UpstreamError(_) => StatusCode::BAD_GATEWAY,
            _ => StatusCode::CONFLICT,
        }
    }
    pub fn public_message(&self) -> &'static str {
        match self {
            Self::NotFound => "Device not found",
            Self::InvalidInput(_) => "Invalid input",
            Self::Unauthorized => "Unauthorized",
            Self::Forbidden => "Forbidden",
            Self::OperatorOnly => "Operator access required",
            Self::ControlDisabled => "Control is disabled",
            Self::DevicePaused => "Device is paused",
            Self::BlockedBundle => "App is blocked",
            Self::DeviceLocked => "Device is locked",
            Self::ForegroundUnknown => "Foreground app is unknown",
            Self::IncomingCallActive => "Incoming call is active",
            Self::StaleScreen => "Screen observation is stale",
            Self::ControlLockHeld => "Control lock is held",
            Self::UnsupportedIosVersion => {
                "Live video requires iOS/iPadOS 27.0 or newer (26.x emits 0 frames)"
            }
            Self::SensorConflict9022 => {
                "Device media sensor is busy (error 9022); call stop-all-streams"
            }
            Self::RemoteVpnBlocked => LAN_WIFI_HOST_DIAGNOSTIC,
            Self::SidecarUnavailable(_) => "Device service unavailable",
            Self::Timeout => "Device operation timed out",
            Self::UpstreamError(_) => "Device operation failed",
        }
    }
}
impl std::fmt::Display for PhysicalIosError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.public_message())
    }
}
impl std::error::Error for PhysicalIosError {}
#[derive(Debug, Clone)]
pub struct ForegroundState {
    pub bundle_id: Option<String>,
    pub locked: bool,
    pub incoming_call_detected: bool,
    pub top_banner_detected: bool,
}
#[derive(Debug, Clone)]
pub struct PairWifiResult {
    pub udid: String,
    pub paired: bool,
    pub address: Option<String>,
}
#[derive(Clone)]
pub struct SidecarWsEndpoint {
    pub url: String,
    pub bearer_token: String,
    pub wifi_host: Option<String>,
}
#[async_trait]
pub trait PhysicalIosBackend: Send + Sync {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError>;
    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError>;
    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError>;
    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError>;
    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError>;
    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError>;
    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError>;
    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError>;
    async fn springboard_icons(&self, udid: &str)
    -> Result<SpringBoardIconState, PhysicalIosError>;
    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError>;
    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError>;
    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError>;
    async fn ax_elements(&self, udid: &str) -> Result<serde_json::Value, PhysicalIosError>;
    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError>;
    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError>;
    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError>;
    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError>;
    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
}
#[derive(Debug, Clone, Copy, Default)]
pub struct DevicePolicy {
    pub allow_control: bool,
    pub paused: bool,
}
pub struct PhysicalIosService {
    backend: Arc<dyn PhysicalIosBackend>,
    policies: StdMutex<HashMap<String, DevicePolicy>>,
    wifi_hosts: StdMutex<HashMap<String, String>>,
    control_epochs: StdMutex<HashMap<String, u64>>,
    locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    idle: IdleReclaimer,
    leases: StdMutex<ControlLockTable>,
    observations: StdMutex<HashMap<String, ObserveResult>>,
    extra_blocked: Vec<String>,
    revocation_tx: watch::Sender<u64>,
    shutting_down: AtomicBool,
}
impl PhysicalIosService {
    pub fn new(backend: Arc<dyn PhysicalIosBackend>) -> Self {
        Self::with_config(backend, IdleReclaimConfig::default(), vec![])
    }
    pub fn with_config(
        backend: Arc<dyn PhysicalIosBackend>,
        config: IdleReclaimConfig,
        extra_blocked: Vec<String>,
    ) -> Self {
        let (revocation_tx, _) = watch::channel(0);
        Self {
            backend,
            policies: StdMutex::new(HashMap::new()),
            wifi_hosts: StdMutex::new(HashMap::new()),
            control_epochs: StdMutex::new(HashMap::new()),
            locks: StdMutex::new(HashMap::new()),
            idle: IdleReclaimer::new(config),
            leases: StdMutex::new(ControlLockTable::default()),
            observations: StdMutex::new(HashMap::new()),
            extra_blocked,
            revocation_tx,
            shutting_down: AtomicBool::new(false),
        }
    }
    fn lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone()
    }
    fn ensure(&self, id: &str, control: bool) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        let p = self.device_policy(id);
        if p.paused {
            return Err(PhysicalIosError::DevicePaused);
        }
        if control && !p.allow_control {
            return Err(PhysicalIosError::ControlDisabled);
        }
        Ok(())
    }
    fn control_epoch(&self, id: &str) -> u64 {
        self.control_epochs
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or(0)
    }
    fn bump_control_epoch(&self, id: &str) -> u64 {
        let mut epochs = self.control_epochs.lock().unwrap();
        let entry = epochs.entry(id.into()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }
    fn revoke(&self) {
        self.revocation_tx.send_modify(|n| *n = n.wrapping_add(1));
    }
    pub fn subscribe_revocations(&self) -> watch::Receiver<u64> {
        self.revocation_tx.subscribe()
    }
    pub fn device_policy(&self, id: &str) -> DevicePolicy {
        self.policies
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or_default()
    }
    pub async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let mut devices = self.backend.list_devices().await?;
        for d in &mut devices {
            let p = self.device_policy(&d.udid);
            d.paused = p.paused;
            d.allow_control = p.allow_control;
            if let Some(host) = self.wifi_hosts.lock().unwrap().get(&d.udid).cloned() {
                d.wifi_host = Some(host);
            }
        }
        Ok(devices)
    }
    pub async fn screenshot_png(&self, id: &str) -> Result<Vec<u8>, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.idle.record_activity_at(&id, Instant::now());
        self.backend.screenshot_png(&id).await
    }
    pub async fn observe(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let result = self.backend.observe(&id, opts).await?;
        self.observations
            .lock()
            .unwrap()
            .insert(id.clone(), result.clone());
        self.idle.record_activity_at(&id, Instant::now());
        Ok(result)
    }
    pub async fn wait_stable(
        &self,
        id: &str,
        opts: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_stable(&id, opts).await
    }
    pub async fn wait_auth(
        &self,
        id: &str,
        opts: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_auth(&id, opts).await
    }
    pub async fn pair_wifi_with_host(
        &self,
        id: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let validated = match wifi_host {
            Some(host) => Some(validate_lan_wifi_host(host)?),
            None => None,
        };
        let result = self.backend.pair_wifi(&id, validated.as_deref()).await?;
        if result.paired
            && let Some(addr) = result.address.as_deref().or(validated.as_deref())
            && validate_lan_wifi_host(addr).is_ok()
        {
            self.wifi_hosts.lock().unwrap().insert(id, addr.to_owned());
        }
        Ok(result)
    }
    pub async fn pair_wifi(&self, id: &str) -> Result<PairWifiResult, PhysicalIosError> {
        self.pair_wifi_with_host(id, None).await
    }
    pub async fn list_apps(&self, id: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        Ok(annotate_installed_apps(
            self.backend.list_apps(&id).await?,
            &self.extra_blocked,
        ))
    }
    pub async fn springboard_icons(
        &self,
        id: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.springboard_icons(&id).await
    }
    pub async fn ax_elements(&self, id: &str) -> Result<serde_json::Value, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.ax_elements(&id).await
    }
    pub fn acquire_control_lock(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        self.acquire_control_lock_at(id, owner, ttl, Instant::now())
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
        self.leases.lock().unwrap().acquire_at(&id, owner, ttl, now)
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
        self.leases
            .lock()
            .unwrap()
            .release_at(&id, owner, lease, now)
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
    /// The device can change foreground after the check and before the HID event; the device-side race cannot be eliminated here.
    pub async fn execute_action_at(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        now: Instant,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        let start_epoch = self.control_epoch(&id);
        self.ensure(&id, true)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        if self.control_epoch(&id) != start_epoch {
            return Err(if self.device_policy(&id).paused {
                PhysicalIosError::DevicePaused
            } else {
                PhysicalIosError::ControlDisabled
            });
        }
        self.ensure(&id, true)?;
        self.leases.lock().unwrap().verify_holder_at(
            &id,
            owner,
            request.control_lease_id.as_deref(),
            now,
        )?;
        let mut command = request.command;
        {
            let observations = self.observations.lock().unwrap();
            let obs = observations.get(&id);
            if let Some(expected) = request.expected_observation_id.as_ref()
                && obs.is_none_or(|o| &o.observation_id != expected)
            {
                return Err(PhysicalIosError::StaleScreen);
            }
            if let PhysicalInputCommand::TapRef { ref_id } = &command {
                let observation = obs.ok_or(PhysicalIosError::StaleScreen)?;
                let element = resolve_element_ref(observation, ref_id)?;
                command = PhysicalInputCommand::Tap {
                    x: element.center[0],
                    y: element.center[1],
                };
            }
        }
        match &command {
            PhysicalInputCommand::Tap { x, y } => {
                transform_hid_point(*x, *y, Orientation::Portrait)?;
            }
            PhysicalInputCommand::Swipe { x1, y1, x2, y2, .. } => {
                transform_hid_point(*x1, *y1, Orientation::Portrait)?;
                transform_hid_point(*x2, *y2, Orientation::Portrait)?;
            }
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                validate_bundle_id(bundle_id)?;
                if is_bundle_blocked(bundle_id, &self.extra_blocked) {
                    return Err(PhysicalIosError::BlockedBundle);
                }
            }
            _ => {}
        }
        let fg = self.backend.foreground_state(&id).await?;
        // Re-check revocation & control epoch AFTER awaiting foreground_state so a concurrent
        // pause() or set_control_mode(false) aborts before any HID event can be injected.
        if self.control_epoch(&id) != start_epoch {
            return Err(if self.device_policy(&id).paused {
                PhysicalIosError::DevicePaused
            } else {
                PhysicalIosError::ControlDisabled
            });
        }
        self.ensure(&id, true)?;
        self.leases.lock().unwrap().verify_holder_at(
            &id,
            owner,
            request.control_lease_id.as_deref(),
            now,
        )?;
        if fg.locked {
            return Err(PhysicalIosError::DeviceLocked);
        }
        // Always fail closed on incoming calls (never caller-disableable).
        if fg.incoming_call_detected {
            return Err(PhysicalIosError::IncomingCallActive);
        }
        let bundle = fg.bundle_id.ok_or(PhysicalIosError::ForegroundUnknown)?;
        if is_bundle_blocked(&bundle, &self.extra_blocked) {
            return Err(PhysicalIosError::BlockedBundle);
        }
        let mut banner_dismissed = false;
        if request.banner_guard
            && fg.top_banner_detected
            && matches!(&command,PhysicalInputCommand::Tap{y,..} if is_top_banner_tap(*y))
        {
            self.backend
                .send_input(
                    &id,
                    PhysicalInputCommand::Swipe {
                        x1: 0.5,
                        y1: 0.1,
                        x2: 0.5,
                        y2: 0.0,
                        duration_ms: 250,
                    },
                    start_epoch,
                )
                .await?;
            banner_dismissed = true;
            // Re-check revocation right before the final HID tap after banner dismissal.
            if self.control_epoch(&id) != start_epoch {
                return Err(if self.device_policy(&id).paused {
                    PhysicalIosError::DevicePaused
                } else {
                    PhysicalIosError::ControlDisabled
                });
            }
            self.ensure(&id, true)?;
        }
        let text_strategy = if let PhysicalInputCommand::TypeText { text, strategy } = &mut command
        {
            let s = select_text_input_strategy(text);
            *strategy = Some(s);
            Some(s)
        } else {
            None
        };
        match command {
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                let canonical = validate_bundle_id(&bundle_id)?;
                if is_bundle_blocked(&canonical, &self.extra_blocked) {
                    return Err(PhysicalIosError::BlockedBundle);
                }
                self.backend
                    .launch_app(&id, &canonical, start_epoch)
                    .await?
            }
            other => self.backend.send_input(&id, other, start_epoch).await?,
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
            Some(
                self.observe(&id, request.observe_options.unwrap_or_default())
                    .await?,
            )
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
    pub async fn send_input(
        &self,
        id: &str,
        owner: &str,
        command: PhysicalInputCommand,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action(
            id,
            owner,
            PhysicalActionRequest {
                command,
                expected_observation_id: None,
                control_lease_id: None,
                call_guard: true,
                banner_guard: true,
                observe_after: false,
                settle_before_observe: false,
                observe_options: None,
            },
        )
        .await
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
    pub async fn pause(&self, id: &str) -> Result<StopMediaOutcome, PhysicalIosError> {
        let id = validate_udid(id)?;
        // Flip policy and revoke open sessions immediately before awaiting the per-device lock.
        self.policies
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .paused = true;
        let epoch = self.bump_control_epoch(&id);
        self.leases.lock().unwrap().revoke_udid(&id);
        self.idle.set_paused(&id, true);
        self.revoke();
        // Synchronize revocation with sidecar immediately WITHOUT waiting on the per-UDID lock,
        // so any already-accepted in-flight sidecar request aborts before final HID injection.
        // If sidecar fails to acknowledge, SidecarBackend fences/terminates the sidecar fail-closed.
        let revoke_res = self.backend.revoke_control(&id, epoch).await;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        let outcome = self
            .idle
            .sleep_device_now(&id, self.backend.as_ref(), Instant::now())
            .await;
        if let Err(err) = revoke_res {
            return Ok(StopMediaOutcome::Failed(err.code().into()));
        }
        Ok(outcome)
    }
    pub async fn resume(&self, id: &str) -> Result<(), PhysicalIosError> {
        let id = validate_udid(id)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.policies
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .paused = false;
        self.idle.set_paused(&id, false);
        Ok(())
    }
    pub async fn set_control_mode(&self, id: &str, enabled: bool) -> Result<(), PhysicalIosError> {
        let id = validate_udid(id)?;
        if !enabled {
            self.policies
                .lock()
                .unwrap()
                .entry(id.clone())
                .or_default()
                .allow_control = false;
            let epoch = self.bump_control_epoch(&id);
            self.leases.lock().unwrap().revoke_udid(&id);
            self.revoke();
            self.backend.revoke_control(&id, epoch).await?;
        }
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.policies
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .allow_control = enabled;
        if !enabled {
            let _ = self.backend.release_hid(&id).await;
        }
        Ok(())
    }
    pub async fn stop_all_streams(&self, id: &str) -> Result<(), PhysicalIosError> {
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
    ) -> Result<(SidecarWsEndpoint, ViewerGuard), PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let devices = self.list_devices().await?;
        let device = devices
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(&id))
            .ok_or(PhysicalIosError::NotFound)?;
        if let Some(major) = parse_ios_major_version(&device.ios_version)
            && major < MIN_LIVE_VIDEO_IOS_MAJOR
        {
            return Err(PhysicalIosError::UnsupportedIosVersion);
        }
        let viewer = self.idle.acquire_viewer_at(&id, Instant::now());
        let endpoint = self.backend.stream_ws_endpoint(&id).await?;
        self.ensure(&id, false)?;
        Ok((endpoint, viewer))
    }
    pub async fn open_input_channel(
        &self,
        id: &str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        let endpoint = self.backend.input_ws_endpoint(&id).await?;
        self.ensure(&id, true)?;
        Ok(endpoint)
    }
    pub async fn reclaim_idle_at(&self, now: Instant) -> IdleStepReport {
        self.idle.step_at(self.backend.as_ref(), now).await
    }
    #[cfg(test)]
    pub(crate) fn idle_acquire_viewer_for_test(&self, id: &str, now: Instant) -> ViewerGuard {
        self.idle.acquire_viewer_at(id, now)
    }
    pub async fn shutdown(&self) -> IdleStepReport {
        self.shutting_down.store(true, Ordering::Release);
        self.revoke();
        self.idle
            .shutdown_all(self.backend.as_ref(), Instant::now())
            .await
    }
}
