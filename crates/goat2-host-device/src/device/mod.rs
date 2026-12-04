//! Local iOS Simulator device subsystem (`DeviceService` orchestration & config persistence).
//!
//! Port of GOAT 1 `DeviceService.ts` (`916b5ccc1b2`). Re-exports all wire types from `types.rs`.

pub mod agent;
pub mod agent_proxy;
pub mod host;
pub mod local_host;
pub mod operations;
pub mod proxy;
pub mod toolchain;

mod actions;
mod config;
mod hub_proxy;
mod local_host_proc;
mod mjpeg;
#[cfg(test)]
mod proxy_tests;
#[cfg(test)]
mod seam_tests;
#[cfg(test)]
mod test_exec;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod types;

pub use types::*;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};

use self::config::{PersistedDeviceConfig, load_persisted_config, save_persisted_config};

use self::agent::{
    AgentSessionReleaser, AgentSessionTarget, agent_device_config_path_for,
    agent_device_quick_start, agent_device_session, agent_device_target_args,
    ensure_agent_device_shim, reconcile_agent_device_configs, remove_all_agent_device_configs,
    write_agent_device_config_for,
};
use self::host::DeviceHost;
use self::local_host::{LocalDeviceHost, LocalHostAgentReady, LocalHostReady};
use self::toolchain::{
    DeviceToolKind, inspect_tool_versions, is_agent_device_installed, is_device_hub_installed,
};

struct DeviceServiceInner {
    config: PersistedDeviceConfig,
    state: DeviceServiceState,
    discovery_details: HashMap<String, String>,
}

/// Central Stage 1 local iOS Simulator device service.
pub struct DeviceService {
    data_dir: PathBuf,
    ui_token: String,
    host: Arc<dyn DeviceHost>,
    agent_proxy: agent_proxy::AgentDaemonProxy,
    lifecycle_lock: AsyncMutex<()>,
    close_lock: AsyncMutex<()>,
    inner: Arc<StdMutex<DeviceServiceInner>>,
    events_tx: broadcast::Sender<DeviceServiceState>,
    media_stop_tx: watch::Sender<bool>,
    /// Counts media stops (device support off, host shutdown). Unlike the boolean stop watch, a disable quickly
    /// followed by a re-enable can never coalesce away: any change seen means at least one stop happened.
    media_revocations: watch::Sender<u64>,
    agent_releaser: AgentSessionReleaser,
}

impl DeviceService {
    pub fn new(data_dir: PathBuf, ui_token: String) -> Arc<Self> {
        let host = Arc::new(LocalDeviceHost::new(data_dir.clone()));
        Self::with_host(data_dir, ui_token, host)
    }

    /// Build the service over any `DeviceHost` (`LocalDeviceHost` in production, `test_support::FakeDeviceHost`
    /// in tests).
    pub fn with_host(data_dir: PathBuf, ui_token: String, host: Arc<dyn DeviceHost>) -> Arc<Self> {
        let config = load_persisted_config(&data_dir);
        let initial_host = DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms: vec![
                host.platform_availability(DevicePlatform::Ios),
                host.platform_availability(DevicePlatform::Android),
            ],
            tools: Some(inspect_tool_versions(&data_dir, None, None)),
            tool_inspection_error: None,
            hub_installed: is_device_hub_installed(&data_dir),
            agent_device_installed: is_agent_device_installed(&data_dir),
        };
        let state = DeviceServiceState {
            supports_host_retry: Some(true),
            supports_tool_update: Some(true),
            supports_tool_inspection: Some(true),
            supports_eas_hosts: Some(false),
            hosts: vec![initial_host],
            host_status: if config.enable_device_support {
                DeviceHostStatus::Idle
            } else {
                DeviceHostStatus::Disabled
            },
            host_status_detail: None,
            host_statuses: BTreeMap::new(),
            devices: Vec::new(),
            sessions: Vec::new(),
            booting_devices: None,
            booted_by: None,
            onboarding_completed: config.onboarding_completed,
            agent_access_enabled: config.enable_agent_device_access,
            project_agent_access: (!config.project_agent_access.is_empty())
                .then(|| config.project_agent_access.clone()),
            hub_base_path: DEVICE_HUB_ROUTE_PREFIX.to_owned(),
            revision: 0,
        };
        let (events_tx, _) = broadcast::channel(128);
        let (media_stop_tx, _) = watch::channel(false);
        let (media_revocations, _) = watch::channel(0u64);
        let inner = Arc::new(StdMutex::new(DeviceServiceInner {
            config,
            state,
            discovery_details: HashMap::new(),
        }));
        let auth_inner = inner.clone();
        let agent_proxy = agent_proxy::AgentDaemonProxy::new(move |project_id| {
            let cfg = &auth_inner.lock().unwrap_or_else(|p| p.into_inner()).config;
            cfg.enable_device_support && config_allows_project(cfg, project_id)
        });
        Arc::new(Self {
            host,
            agent_proxy,
            data_dir,
            ui_token,
            lifecycle_lock: AsyncMutex::new(()),
            close_lock: AsyncMutex::new(()),
            inner,
            events_tx,
            media_stop_tx,
            media_revocations,
            agent_releaser: AgentSessionReleaser::new(),
        })
    }

    pub fn media_stop_watch(&self) -> watch::Receiver<bool> {
        self.media_stop_tx.subscribe()
    }

    /// Changes each time device media is stopped (support turned off, host shutdown); the hub proxy revokes every
    /// media ticket on each change.
    pub fn media_revocation_watch(&self) -> watch::Receiver<u64> {
        self.media_revocations.subscribe()
    }

    fn stop_media(&self) {
        let _ = self.media_stop_tx.send(true);
        self.media_revocations
            .send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn ui_token(&self) -> &str {
        &self.ui_token
    }

    pub fn diagnostics(&self) -> DeviceHostDiagnostics {
        self.host.diagnostics()
    }

    pub async fn state(&self) -> DeviceServiceState {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeviceServiceState> {
        self.events_tx.subscribe()
    }

    pub async fn agent_access_allowed(&self) -> bool {
        self.agent_access_allowed_for(None).await
    }

    /// Live per-project check matching v1 `resolveProjectSettings(settings, projectId)`.
    pub async fn agent_access_allowed_for(&self, project_id: Option<&str>) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support && config_allows_project(&guard.config, project_id)
    }

    pub async fn hub_origin(&self) -> Option<String> {
        self.host.hub_origin().await
    }

    pub async fn sessions_for_thread(&self, thread_id: &str) -> Vec<DeviceSession> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .sessions
            .iter()
            .filter(|s| s.thread_id == thread_id)
            .cloned()
            .collect()
    }

    fn publish<F>(&self, devices_updated: bool, update: F) -> DeviceServiceState
    where
        F: FnOnce(&DeviceServiceState, &mut HashMap<String, String>) -> DeviceServiceState,
    {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let prev = guard.state.clone();
        let mut next = update(&prev, &mut guard.discovery_details);
        next.revision = prev.revision + 1;
        let next = with_boot_records(&prev, next, devices_updated);
        self.agent_releaser.track(&prev.sessions, &next.sessions);
        guard.state = next.clone();
        let _ = self.events_tx.send(next.clone());
        next
    }

    fn set_host_status(&self, host_id: &str, entry: DeviceHostStatusEntry) -> DeviceServiceState {
        self.publish(false, |state, details| {
            with_host_status(state.clone(), host_id, entry, details)
        })
    }

    fn set_booting_device(&self, host_id: &str, device_id: &str, entry: Option<BootingDevice>) {
        self.publish(false, |cur, _| {
            let mut next = cur.clone();
            let mut list: Vec<BootingDevice> = cur
                .booting_devices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter(|e| e.device.host_id != host_id || e.device.id != device_id)
                .cloned()
                .collect();
            if let Some(item) = entry {
                list.push(item);
            }
            next.booting_devices = Some(list);
            next
        });
    }

    fn mark_device_stopped(&self, host: &str, device_id: &str) {
        self.publish(true, |cur, _| {
            let mut next = cur.clone();
            for dev in &mut next.devices {
                if dev.host_id == host && dev.id == device_id {
                    dev.booted = false;
                }
            }
            next.sessions
                .retain(|s| !(s.host_id == host && s.device_id == device_id));
            next
        });
    }

    fn ensure_local_host_id(host_id: Option<&str>) -> Result<&'static str, DeviceError> {
        match host_id {
            None | Some(LOCAL_DEVICE_HOST_ID) => Ok(LOCAL_DEVICE_HOST_ID),
            Some(other) => Err(DeviceError::host_unavailable(other, "Unknown host.")),
        }
    }

    fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .enable_device_support
    }

    async fn readiness(&self, host_id: Option<&str>) -> Result<LocalHostReady, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let host = Self::ensure_local_host_id(host_id)?;
        if !self.is_enabled() {
            return Err(DeviceError::host_unavailable(
                host,
                "Device support is off. Enable it in the Device panel before installing or starting device tools.",
            ));
        }
        let result = self
            .host
            .ensure_ready(&|status, detail| {
                self.set_host_status(host, DeviceHostStatusEntry::simple(status, detail));
            })
            .await;
        match result {
            Ok(ready) => {
                let current_status = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .host_statuses
                    .get(host)
                    .map(|e| e.status);
                if current_status != Some(DeviceHostStatus::Ready) {
                    self.set_host_status(
                        host,
                        DeviceHostStatusEntry::simple(DeviceHostStatus::Ready, None),
                    );
                }
                Ok(ready)
            }
            Err(err) => {
                self.set_host_status(
                    host,
                    DeviceHostStatusEntry::simple(
                        DeviceHostStatus::Failed,
                        Some(err.message.clone()),
                    ),
                );
                Err(err)
            }
        }
    }

    async fn readiness_if_supported(
        &self,
        host_id: Option<&str>,
    ) -> Result<Option<LocalHostReady>, DeviceError> {
        if !self.is_enabled() {
            return Ok(None);
        }
        let host = Self::ensure_local_host_id(host_id)?;
        let summary = self.host.summary().await;
        if !summary.platforms.iter().any(|p| p.available) {
            return Ok(None);
        }
        self.readiness(Some(host)).await.map(Some)
    }

    /// Must be called while holding `self.lifecycle_lock` so revocation cannot race daemon startup.
    async fn agent_readiness_locked(
        &self,
        host: &str,
        project_id: Option<&str>,
    ) -> Result<Option<LocalHostAgentReady>, DeviceError> {
        if !self.agent_access_allowed_for(project_id).await {
            return Err(DeviceError::permission_denied(
                "device_access_disabled",
                "Agent device access is turned off.",
            ));
        }
        let summary = self.host.summary().await;
        if !summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Ios && p.available)
        {
            return Ok(None);
        }
        match self
            .host
            .ensure_agent_ready(&|status, detail| {
                self.set_host_status(host, DeviceHostStatusEntry::simple(status, detail));
            })
            .await
        {
            Ok(ready) => {
                if !self.agent_access_allowed_for(project_id).await {
                    self.host.stop_agent().await;
                    return Err(DeviceError::permission_denied(
                        "device_access_disabled",
                        "Agent device access was revoked.",
                    ));
                }
                let updated_summary = self.host.summary().await;
                self.publish(false, |state, details| {
                    let mut next = state.clone();
                    next.hosts = vec![updated_summary];
                    with_host_status(
                        next,
                        host,
                        DeviceHostStatusEntry::simple(DeviceHostStatus::Ready, None),
                        details,
                    )
                });
                Ok(Some(ready))
            }
            Err(err) => {
                self.set_host_status(
                    host,
                    DeviceHostStatusEntry::simple(
                        DeviceHostStatus::Failed,
                        Some(err.message.clone()),
                    ),
                );
                Err(err)
            }
        }
    }

    async fn agent_readiness_if_supported(
        &self,
        host_id: Option<&str>,
        project_id: Option<&str>,
    ) -> Result<Option<LocalHostAgentReady>, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let host = Self::ensure_local_host_id(host_id)?;
        self.agent_readiness_locked(host, project_id).await
    }

    async fn refresh(&self, ready: &LocalHostReady) -> Result<DeviceServiceState, DeviceError> {
        let summary = self.host.summary().await;
        let ios_avail = summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Ios && p.available);
        // Stage 1 fences local discovery strictly to iOS Simulators.
        let listed = operations::list_devices(
            self.host.http(),
            &ready.origin,
            LOCAL_DEVICE_HOST_ID,
            ios_avail,
            false,
        )
        .await?;
        let refreshed_summary = self.host.summary().await;

        let _lifecycle = self.lifecycle_lock.lock().await;
        if !self.is_enabled() {
            return Ok(self.state().await);
        }
        Ok(self.publish(true, |state, details| {
            let has_incomplete =
                !listed.incomplete_platforms.is_empty() || listed.android_discovery_incomplete;
            if let Some(ref detail) = listed.detail
                && has_incomplete
            {
                details.insert(LOCAL_DEVICE_HOST_ID.to_owned(), detail.clone());
            } else {
                details.remove(LOCAL_DEVICE_HOST_ID);
            }
            let mut merged: Vec<DeviceSummary> = state
                .devices
                .iter()
                .filter(|d| {
                    d.host_id != LOCAL_DEVICE_HOST_ID
                        || listed.incomplete_platforms.contains(&d.platform)
                })
                .cloned()
                .collect();
            merged.extend(
                listed
                    .devices
                    .iter()
                    .filter(|d| !listed.incomplete_platforms.contains(&d.platform))
                    .cloned(),
            );
            let mut next = state.clone();
            next.hosts = vec![refreshed_summary];
            next.host_status = DeviceHostStatus::Ready;
            next.host_status_detail = listed.detail.clone();
            next.devices = merged;
            next.host_statuses.insert(
                LOCAL_DEVICE_HOST_ID.to_owned(),
                DeviceHostStatusEntry {
                    status: DeviceHostStatus::Ready,
                    detail: listed.detail.clone(),
                    android_discovery_incomplete: listed
                        .android_discovery_incomplete
                        .then_some(true),
                    incomplete_platforms: (!listed.incomplete_platforms.is_empty())
                        .then(|| listed.incomplete_platforms.clone()),
                },
            );
            next
        }))
    }

    pub async fn list(
        &self,
        inspect_only: bool,
        retry_host_id: Option<&str>,
    ) -> Result<DeviceServiceState, DeviceError> {
        if let Some(host_id) = retry_host_id {
            Self::ensure_local_host_id(Some(host_id))?;
        }
        if inspect_only {
            let summary = self.host.summary().await;
            return Ok(self.publish(false, |state, _| {
                let mut next = state.clone();
                next.hosts = vec![summary];
                next
            }));
        }
        if !self.is_enabled() {
            return Ok(self.state().await);
        }
        let agent_enabled = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .enable_agent_device_access;

        let attempt: Result<(), DeviceError> = async {
            let ready = if retry_host_id.is_some() && agent_enabled {
                match self
                    .agent_readiness_if_supported(retry_host_id, None)
                    .await?
                {
                    Some(a) => Some(a.host),
                    None => self.readiness_if_supported(retry_host_id).await?,
                }
            } else {
                self.readiness_if_supported(retry_host_id).await?
            };
            if let Some(ready) = ready {
                self.refresh(&ready).await?;
            }
            Ok(())
        }
        .await;

        if let Err(err) = attempt {
            self.set_host_status(
                LOCAL_DEVICE_HOST_ID,
                DeviceHostStatusEntry::simple(DeviceHostStatus::Failed, Some(err.message)),
            );
        }
        Ok(self.state().await)
    }

    pub async fn update_tool(
        &self,
        tool: DeviceToolKind,
    ) -> Result<DeviceServiceState, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.host.install_tool(tool).await?;
        let summary = self.host.summary().await;
        Ok(self.publish(false, |state, _| {
            let mut next = state.clone();
            next.hosts = vec![summary];
            next
        }))
    }

    pub async fn configure(
        &self,
        input: DeviceConfigureInput,
    ) -> Result<DeviceServiceState, DeviceError> {
        let (next_enabled, next_agent_access) = {
            let _lifecycle = self.lifecycle_lock.lock().await;
            let mut next_cfg = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config
                .clone();
            if let Some(v) = input.enabled {
                next_cfg.enable_device_support = v;
            }
            if let Some(v) = input.agent_access_enabled {
                next_cfg.enable_agent_device_access = v;
            }
            if let Some(v) = input.onboarding_completed {
                next_cfg.onboarding_completed = v;
            }
            if let Some(overrides) = input.project_agent_access {
                for (pid, val) in overrides {
                    match val {
                        Some(allowed) => {
                            next_cfg.project_agent_access.insert(pid, allowed);
                        }
                        None => {
                            next_cfg.project_agent_access.remove(&pid);
                        }
                    }
                }
            }
            save_persisted_config(&self.data_dir, &next_cfg).await?;

            // Publish config first while holding lifecycle_lock so any waiting agent_target sees revocation immediately.
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                guard.config = next_cfg.clone();
                guard.discovery_details.clear();
            }
            if !next_cfg.enable_device_support {
                self.stop_media();
                self.agent_proxy.clear_all();
                self.host.shutdown().await;
                remove_all_agent_device_configs(&self.data_dir).await;
            } else {
                let _ = self.media_stop_tx.send(false);
                let any_agent_allowed = next_cfg.enable_agent_device_access
                    || next_cfg.project_agent_access.values().any(|&v| v);
                if !any_agent_allowed {
                    self.agent_proxy.clear_all();
                    self.host.stop_agent().await;
                    remove_all_agent_device_configs(&self.data_dir).await;
                } else {
                    let allowed = |pid: Option<&str>| config_allows_project(&next_cfg, pid);
                    self.agent_proxy.reconcile_tokens(allowed);
                    reconcile_agent_device_configs(&self.data_dir, allowed).await;
                }
            }
            let enabled = next_cfg.enable_device_support;
            let agent = next_cfg.enable_agent_device_access;
            let onboarded = next_cfg.onboarding_completed;
            let project_overrides = (!next_cfg.project_agent_access.is_empty())
                .then(|| next_cfg.project_agent_access.clone());
            self.publish(!enabled, |state, _| {
                let mut next = state.clone();
                next.host_status = if enabled {
                    DeviceHostStatus::Idle
                } else {
                    DeviceHostStatus::Disabled
                };
                next.host_status_detail = None;
                next.host_statuses.clear();
                if !enabled {
                    next.devices.clear();
                    next.sessions.clear();
                    next.booting_devices = Some(Vec::new());
                }
                next.agent_access_enabled = agent;
                next.project_agent_access = project_overrides.clone();
                next.onboarding_completed = onboarded;
                next
            });
            (enabled, agent)
        };
        if next_enabled && next_agent_access && input.agent_access_enabled == Some(true) {
            let _ = self.agent_readiness_if_supported(None, None).await;
        }
        self.list(false, None).await
    }

    pub async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError> {
        let host = Self::ensure_local_host_id(input.host_id.as_deref())?;
        operations::validate_udid(&input.device_id)?;
        let avail = self.host.platform_availability(input.platform);
        if !avail.available {
            return Err(DeviceError::platform_unavailable(
                host,
                input.platform,
                avail
                    .reason
                    .unwrap_or_else(|| "Platform toolchain missing.".to_owned()),
            ));
        }

        let ready = self.readiness(Some(host)).await?;
        let state = self.refresh(&ready).await?;
        let mut device = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == input.device_id)
            .cloned()
            .ok_or_else(|| DeviceError::not_found(host, &input.device_id))?;

        if !device.booted && input.boot.unwrap_or(true) {
            let booting = BootingDevice {
                device: device.clone(),
                thread_id: input.thread_id.clone(),
            };
            self.set_booting_device(host, &device.id, Some(booting));
            let boot_res =
                operations::boot_device(self.host.http(), &ready.origin, host, &device).await;
            self.set_booting_device(host, &device.id, None);
            let booted_id = boot_res?;
            let refreshed = self.refresh(&ready).await?;
            let incomplete = refreshed
                .host_statuses
                .get(host)
                .and_then(|s| s.incomplete_platforms.as_ref())
                .is_some_and(|p| p.contains(&device.platform));
            if incomplete {
                return Err(DeviceError::not_found(host, &booted_id));
            }
            device = refreshed
                .devices
                .iter()
                .find(|d| d.host_id == host && d.id == booted_id)
                .or_else(|| {
                    refreshed
                        .devices
                        .iter()
                        .find(|d| d.host_id == host && d.id == device.id)
                })
                .cloned()
                .ok_or_else(|| DeviceError::not_found(host, &booted_id))?;
        } else if device.booted {
            operations::attach_device(self.host.http(), &ready.origin, &device).await?;
        }

        let session = DeviceSession {
            thread_id: input.thread_id,
            host_id: host.to_owned(),
            device_id: device.id,
            platform: device.platform,
            opened_at: crate::util::now_rfc3339(),
        };
        let target =
            AgentSessionTarget::new(&session.thread_id, &session.host_id, &session.device_id);
        self.agent_releaser
            .exclusive(&target, || async {
                let _lifecycle = self.lifecycle_lock.lock().await;
                if !self.is_enabled() {
                    return Err(DeviceError::host_unavailable(
                        host,
                        "Device support was turned off while the device was opening.",
                    ));
                }
                self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| {
                        !(s.thread_id == session.thread_id
                            && s.host_id == session.host_id
                            && s.device_id == session.device_id)
                    });
                    next.sessions.push(session.clone());
                    next
                });
                Ok(())
            })
            .await?;
        Ok(session)
    }

    pub async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError> {
        {
            let _close = self.close_lock.lock().await;
            let state = self.state().await;
            let closing: Vec<DeviceSession> = state
                .sessions
                .into_iter()
                .filter(|s| {
                    s.thread_id == input.thread_id
                        && input.host_id.as_deref().is_none_or(|h| s.host_id == h)
                        && input.device_id.as_deref().is_none_or(|d| s.device_id == d)
                })
                .collect();
            if input.shutdown == Some(true) {
                for session in &closing {
                    self.shutdown_device(Some(&session.host_id), &session.device_id)
                        .await?;
                }
            } else if !closing.is_empty() {
                self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| !closing.contains(s));
                    next
                });
            }
        }
        let host_authority = self.host.current_agent_endpoint().await;
        self.agent_releaser
            .flush(
                &input.thread_id,
                || async { self.state().await.sessions },
                |target| {
                    let authority = host_authority.clone();
                    let issued_config = self.agent_releaser.target_config(&target);
                    async move {
                        self.host
                            .close_agent_session(
                                &target,
                                authority.as_ref(),
                                issued_config.as_deref(),
                            )
                            .await
                    }
                },
            )
            .await
    }

    pub async fn shutdown_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        operations::validate_simulator_uuid(device_id)?;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform != DevicePlatform::Ios || device.physical {
            return Err(DeviceError::action_unavailable(
                "shutdown",
                device.platform,
                "unsupported",
            ));
        }
        operations::shutdown_device(
            self.host.http(),
            &ready.origin,
            &device.host_id,
            &device.id,
            device.platform,
        )
        .await?;
        self.mark_device_stopped(&device.host_id, &device.id);
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    pub async fn erase_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        // Strict UUID + discovered iOS simulator check so bulk simctl selectors ("all", "booted") can never execute.
        operations::validate_simulator_uuid(device_id)?;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform != DevicePlatform::Ios || device.physical {
            return Err(DeviceError::action_unavailable(
                "erase",
                device.platform,
                "unsupported",
            ));
        }
        operations::erase_device(
            self.host.http(),
            Some(&ready.origin),
            &device.host_id,
            &device.id,
            device.platform,
            device.booted,
        )
        .await?;
        self.mark_device_stopped(&device.host_id, &device.id);
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    async fn resolve_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        let ready = self.readiness(Some(host)).await?;
        let state = self.state().await;
        if let Some(dev) = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == device_id)
            .cloned()
        {
            return Ok((ready, dev));
        }
        let refreshed = self.refresh(&ready).await?;
        let dev = refreshed
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == device_id)
            .ok_or_else(|| DeviceError::not_found(host, device_id))?;
        Ok((ready, dev))
    }

    pub async fn detail(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceDetail, DeviceError> {
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    pub async fn run_action(&self, input: DeviceActionInput) -> Result<DeviceDetail, DeviceError> {
        let (ready, device) = self
            .resolve_device(input.host_id(), input.device_id())
            .await?;
        operations::run_action(
            &ready.helpers,
            ready.node_path.as_deref(),
            device.platform,
            &input,
        )
        .await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    pub async fn screenshot(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::screenshot(self.host.http(), &ready.origin, &device).await
    }

    pub async fn agent_target(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
        project_id: Option<&str>,
    ) -> Result<AgentDeviceTargetInfo, DeviceError> {
        let host = Self::ensure_local_host_id(Some(host_id))?;
        operations::validate_udid(device_id)?;
        let (config_path, shim_path) = {
            let _lifecycle = self.lifecycle_lock.lock().await;
            let Some(agent_ready) = self.agent_readiness_locked(host, project_id).await? else {
                return Err(DeviceError::host_unavailable(
                    host,
                    "Agent device tools need device support turned on and an available iOS Simulator on this host.",
                ));
            };
            if !self.agent_access_allowed_for(project_id).await {
                return Err(DeviceError::permission_denied(
                    "device_access_disabled",
                    "Agent device access was revoked.",
                ));
            }
            let proxy_base = self
                .agent_proxy
                .ensure_started(
                    agent_ready.agent.base_url.clone(),
                    agent_ready.agent.token.clone(),
                )
                .await?;
            let proxy_token = self.agent_proxy.issue_token(host, project_id);
            let config_path = agent_device_config_path_for(&self.data_dir, host, project_id);
            write_agent_device_config_for(
                &config_path,
                &proxy_base,
                &proxy_token,
                host,
                project_id,
            )
            .await?;
            let shim_path = ensure_agent_device_shim(
                &self.data_dir,
                &agent_ready.agent.node_path,
                &agent_ready.agent.entry_path,
            )
            .await?;
            (config_path, shim_path)
        };
        let target = AgentSessionTarget::new(thread_id, host, device_id);
        self.agent_releaser
            .record_target_config(&target, config_path.clone());
        let session = agent_device_session(thread_id, host, device_id);
        let target_args = agent_device_target_args(device_id, platform, &config_path, &session);
        let command = shim_path.to_string_lossy().into_owned();
        let state = self.state().await;
        let device = state
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == device_id)
            .unwrap_or_else(|| DeviceSummary {
                host_id: host.to_owned(),
                id: device_id.to_owned(),
                platform,
                name: device_id.to_owned(),
                version: String::new(),
                booted: true,
                physical: false,
            });
        let quick_start = agent_device_quick_start(&device, &target_args, &command);
        Ok(AgentDeviceTargetInfo {
            command,
            target_args,
            quick_start,
        })
    }

    pub async fn release_thread(&self, thread_id: &str) {
        let _ = self
            .close(DeviceCloseInput {
                host_id: None,
                thread_id: thread_id.to_owned(),
                device_id: None,
                shutdown: Some(false),
            })
            .await;
    }

    pub async fn shutdown_all(&self) {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.stop_media();
        self.agent_proxy.shutdown().await;
        self.host.shutdown().await;
    }
}

fn config_allows_project(cfg: &PersistedDeviceConfig, project_id: Option<&str>) -> bool {
    if let Some(pid) = project_id
        && let Some(&allowed) = cfg.project_agent_access.get(pid)
    {
        return allowed;
    }
    cfg.enable_agent_device_access
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
