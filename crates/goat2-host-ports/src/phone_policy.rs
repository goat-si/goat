//! Host-owned access policy and lifecycle event propagation for `screen.phone()`.
//!
//! Bridges Layer-4 [`crate::device::DeviceService`] and host emergency-stop state into the
//! Layer-2 [`crate::screen::phone_port::PhoneEngine`] port without violating the Layer DAG.

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use goat2_contracts::{ComputerUseControlState, ThreadId};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::device::{
    DeviceHostStatus, DeviceService, DeviceServiceState, LOCAL_DEVICE_HOST_ID, PhoneEngineBridge,
};
use crate::screen::phone_port::{
    PhoneAccessDecision, PhoneAccessPolicy, PhoneEngine, PhoneReadiness,
};

/// Lookup function resolving a thread's owning project ID (if any) without holding `Host::inner`.
pub type ThreadProjectLookup = Arc<dyn Fn(&ThreadId) -> Option<String> + Send + Sync>;

/// Production [`PhoneAccessPolicy`] backed by [`DeviceService`] and host emergency-stop state.
pub struct HostPhoneAccessPolicy {
    devices: Arc<DeviceService>,
    computer_use_state: watch::Receiver<ComputerUseControlState>,
    thread_project: ThreadProjectLookup,
}

impl HostPhoneAccessPolicy {
    pub fn new(
        devices: Arc<DeviceService>,
        computer_use_state: watch::Receiver<ComputerUseControlState>,
        thread_project: ThreadProjectLookup,
    ) -> Self {
        Self {
            devices,
            computer_use_state,
            thread_project,
        }
    }
}

#[async_trait]
impl PhoneAccessPolicy for HostPhoneAccessPolicy {
    async fn check_readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        if self.computer_use_state.borrow().emergency_stopped {
            return PhoneReadiness::NotReady {
                code: "computer_use_emergency_stopped",
                next_step: "The person's emergency stop is active on this machine; they resume it from the stop banner before phone automation continues.",
            };
        }
        let state = self.devices.state().await;
        if state.host_status == DeviceHostStatus::Disabled
            || *self.devices.media_stop_watch().borrow()
        {
            return PhoneReadiness::NotReady {
                code: "device_support_disabled",
                next_step: "Device support is off; enable it in Settings -> Devices before using phone automation.",
            };
        }
        let project_id = (self.thread_project)(thread);
        if !self
            .devices
            .agent_access_allowed_for(project_id.as_deref())
            .await
        {
            return PhoneReadiness::NotReady {
                code: "device_agent_access_disabled",
                next_step: "Agent device access is off for this thread; enable it in Settings -> Devices.",
            };
        }
        PhoneReadiness::Ready
    }

    async fn check_mutation(&self, thread: &ThreadId, device_id: &str) -> PhoneAccessDecision {
        if let PhoneReadiness::NotReady { code, next_step } = self.check_readiness(thread).await {
            return PhoneAccessDecision::Denied { code, next_step };
        }
        let state = self.devices.state().await;
        let resolved = self
            .devices
            .resolve_device_alias(LOCAL_DEVICE_HOST_ID, device_id);
        let matching: Vec<_> = state
            .devices
            .iter()
            .filter(|d| {
                d.id.eq_ignore_ascii_case(device_id) || d.id.eq_ignore_ascii_case(&resolved)
            })
            .collect();
        if matching.is_empty() {
            return PhoneAccessDecision::Denied {
                code: "device_control_unapproved",
                next_step: "Device is not yet opened or approved in DeviceService; call device.open for this device first, then retry phone.claimControl().",
            };
        }
        if matching.iter().any(|d| d.paused == Some(true)) {
            return PhoneAccessDecision::Denied {
                code: "device_paused",
                next_step: "Device is paused; resume it in the Device panel before mutating.",
            };
        }
        if matching
            .iter()
            .any(|d| d.physical && d.allow_control != Some(true))
        {
            return PhoneAccessDecision::Denied {
                code: "control_disabled",
                next_step: "Device is in read-only mode; enable control in the Device panel before mutating.",
            };
        }
        PhoneAccessDecision::Allowed
    }

    async fn resolve_device_alias(&self, requested: &str) -> Option<String> {
        let resolved = self
            .devices
            .resolve_device_alias(LOCAL_DEVICE_HOST_ID, requested);
        (resolved != requested).then_some(resolved)
    }

    async fn expects_android_phone(&self, device_id: &str) -> bool {
        self.devices.expects_android_phone(device_id)
    }

    async fn ensure_android_phone_listed(&self, device_id: &str) {
        // On its own task: a bind that stops waiting must not cut off a hub that is starting.
        let (devices, device_id) = (Arc::clone(&self.devices), device_id.to_owned());
        let relist =
            tokio::spawn(async move { devices.ensure_android_phone_listed(&device_id).await });
        let _ = relist.await;
    }

    async fn has_open_session(&self, thread: &ThreadId, device_id: &str) -> bool {
        let state = self.devices.state().await;
        let resolved = self
            .devices
            .resolve_device_alias(LOCAL_DEVICE_HOST_ID, device_id);
        state.sessions.iter().any(|s| {
            s.host_id == LOCAL_DEVICE_HOST_ID
                && s.thread_id == thread.as_str()
                && (s.device_id.eq_ignore_ascii_case(device_id)
                    || s.device_id.eq_ignore_ascii_case(&resolved))
        })
    }

    async fn can_reclaim_stale_lease(&self, device_id: &str, owner: &str) -> bool {
        if self.computer_use_state.borrow().emergency_stopped
            || *self.devices.media_stop_watch().borrow()
        {
            return false;
        }
        let state = self.devices.state().await;
        if state.host_status == DeviceHostStatus::Disabled {
            return false;
        }
        let resolved = self
            .devices
            .resolve_device_alias(LOCAL_DEVICE_HOST_ID, device_id);
        let matching: Vec<_> = state
            .devices
            .iter()
            .filter(|d| {
                d.host_id == LOCAL_DEVICE_HOST_ID
                    && (d.id.eq_ignore_ascii_case(device_id)
                        || d.id.eq_ignore_ascii_case(&resolved))
            })
            .collect();
        if matching.is_empty()
            || matching.iter().any(|d| d.paused == Some(true))
            || matching
                .iter()
                .any(|d| d.physical && d.allow_control != Some(true))
        {
            return false;
        }
        if owner == "physical-ios-service" {
            return self
                .devices
                .can_reclaim_stale_physical_ios_service_lease(&resolved)
                .await;
        }
        if let Some(other_thread) = owner.strip_prefix("screen-cell:") {
            let holder_has_open_session = state.sessions.iter().any(|s| {
                s.host_id == LOCAL_DEVICE_HOST_ID
                    && s.thread_id == other_thread
                    && (s.device_id.eq_ignore_ascii_case(device_id)
                        || s.device_id.eq_ignore_ascii_case(&resolved))
            });
            return !holder_has_open_session;
        }
        false
    }
}

struct DevicePhoneBridge {
    engine: Weak<dyn PhoneEngine>,
}

#[async_trait]
impl PhoneEngineBridge for DevicePhoneBridge {
    fn is_emergency_stopped(&self) -> bool {
        self.engine
            .upgrade()
            .is_some_and(|engine| engine.is_emergency_stopped())
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        self.engine
            .upgrade()
            .is_some_and(|engine| engine.is_device_stopped(device_id))
    }

    async fn resume_device(&self, device_id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.resume_device(device_id).await;
        }
    }

    async fn resume_all(&self) {
        if let Some(engine) = self.engine.upgrade() {
            let _ = engine.resume_all().await;
        }
    }

    async fn revoke_device_control(&self, device_id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.revoke_device_control(device_id).await;
        }
    }

    async fn release_thread_control(&self, device_id: &str, thread_id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.release_thread_control(device_id, thread_id).await;
        }
    }

    async fn pause_device(&self, device_id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.pause_device(device_id).await;
        }
    }

    fn pause_source(&self, device_id: &str) -> Option<&'static str> {
        self.engine
            .upgrade()
            .and_then(|engine| engine.pause_source(device_id))
    }

    async fn recover_transition_pause(&self, device_id: &str, may_start: bool) -> bool {
        match self.engine.upgrade() {
            Some(engine) => engine.recover_transition_pause(device_id, may_start).await,
            None => false,
        }
    }

    async fn clear_ephemeral_pause(&self, device_id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.clear_ephemeral_pause(device_id).await;
        }
    }

    async fn admit_control(&self, device_id: &str, thread_id: &str) -> Result<u64, &'static str> {
        match self.engine.upgrade() {
            Some(engine) => engine.admit_companion_control(device_id, thread_id).await,
            None => Err("phone_engine_unavailable"),
        }
    }
}

#[derive(Default)]
struct WatcherSyncState {
    disabled: bool,
    paused_ids: HashSet<String>,
    read_only_ids: HashSet<String>,
    /// Local emulators and simulators that ran in the last list.
    running_virtual: HashSet<String>,
    /// Those that came back since, or were first seen, and are not known to accept input again.
    returned_virtual: HashSet<String>,
}

/// Spawns a background watcher propagating [`DeviceService`] disable/shutdown, pause, resume, and
/// read-only/control-disabled transitions to `engine`, and attaches a weak [`PhoneEngineBridge`]
/// on `devices` so `/api/device/state` and device resume stay synchronized with `engine`.
///
/// Holds only weak references to `devices` and `engine` so dropping the host terminates the task.
pub fn spawn_device_event_watcher(
    devices: &Arc<DeviceService>,
    engine: &Arc<dyn PhoneEngine>,
) -> Option<tokio::task::JoinHandle<()>> {
    // The person's Phone Use guard choices (Settings > Devices) reach the engine and its sidecar.
    if let Some(sink) = engine.phone_guard_sink() {
        devices.attach_phone_guard_sink(sink);
    }
    devices.attach_phone_bridge(Arc::new(DevicePhoneBridge {
        engine: Arc::downgrade(engine),
    }));
    // Holds the devices weakly, so the engine does not keep them after the host is gone.
    engine.attach_device_tools(Arc::new(goat2_host_device::HostPhoneTools::new(devices)));
    let weak_devices_for_notifier = Arc::downgrade(devices);
    engine.attach_state_change_notifier(Arc::new(move || {
        if let Some(devices) = weak_devices_for_notifier.upgrade() {
            devices.notify_state_changed();
        }
    }));
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return None;
    };
    let mut events_rx = devices.subscribe();
    let mut revocation_rx = devices.media_revocation_watch();
    let _ = revocation_rx.borrow_and_update();
    let weak_devices = Arc::downgrade(devices);
    let weak_engine = Arc::downgrade(engine);

    let registrar = engine.companion_registrar();
    Some(runtime.spawn(async move {
        // Companion phones connect to the device service; their drivers belong to this engine.
        if let (Some(registrar), Some(devices)) = (registrar, weak_devices.upgrade()) {
            devices.attach_companion_registrar(registrar).await;
        }
        let mut prev = WatcherSyncState::default();
        loop {
            tokio::select! {
                rev = revocation_rx.changed() => {
                    let Some(engine) = weak_engine.upgrade() else {
                        break;
                    };
                    match rev {
                        Ok(()) => {
                            let Some(devices) = weak_devices.upgrade() else {
                                let _ = engine.emergency_stop_all().await;
                                break;
                            };
                            stop_media_sync(&engine, &devices, &mut prev).await;
                        }
                        Err(_) => break,
                    }
                }
                evt = events_rx.recv() => {
                    let Some(engine) = weak_engine.upgrade() else {
                        break;
                    };
                    match evt {
                        Ok(state) => {
                            let active = weak_devices
                                .upgrade()
                                .is_some_and(|devices| devices.is_enabled_and_active());
                            sync_state_to_engine(&engine, &state, active, &mut prev).await;
                            if let Some(devices) = weak_devices.upgrade() {
                                recover_returned_devices(&engine, &devices, &state, &mut prev).await;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            if let Some(devices) = weak_devices.upgrade() {
                                let state = devices.state().await;
                                let active = devices.is_enabled_and_active();
                                sync_state_to_engine(&engine, &state, active, &mut prev).await;
                                recover_returned_devices(&engine, &devices, &state, &mut prev).await;
                            }
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        }
    }))
}

/// Device media was stopped: device support was turned off, or the host shuts down.
async fn stop_media_sync(
    engine: &Arc<dyn PhoneEngine>,
    devices: &DeviceService,
    prev: &mut WatcherSyncState,
) {
    if devices.is_enabled_and_active() {
        // On again already. A stop now would have nothing left to end it.
        return;
    }
    let _ = engine.stop_for_device_support_off().await;
    prev.disabled = true;
    devices.notify_state_changed();
}

/// Ends the pause that a stopped or lost emulator or simulator left behind once it runs again. The
/// engine keeps a person's pause.
async fn recover_returned_devices(
    engine: &Arc<dyn PhoneEngine>,
    devices: &DeviceService,
    state: &DeviceServiceState,
    prev: &mut WatcherSyncState,
) {
    if state.host_status != DeviceHostStatus::Ready {
        return;
    }
    let running: HashSet<String> = state
        .devices
        .iter()
        .filter(|d| d.host_id == LOCAL_DEVICE_HOST_ID && d.booted && !d.physical)
        .map(|d| d.id.clone())
        .collect();
    prev.returned_virtual
        .extend(running.difference(&prev.running_virtual).cloned());
    prev.returned_virtual.retain(|id| running.contains(id));
    for id in prev.returned_virtual.clone() {
        if !engine.is_device_stopped(&id)
            || devices
                .recover_transition_pause(LOCAL_DEVICE_HOST_ID, &id, false)
                .await
        {
            prev.returned_virtual.remove(&id);
        }
    }
    prev.running_virtual = running;
}

async fn sync_state_to_engine(
    engine: &Arc<dyn PhoneEngine>,
    state: &DeviceServiceState,
    active: bool,
    prev: &mut WatcherSyncState,
) {
    if state.host_status == DeviceHostStatus::Disabled {
        if !prev.disabled {
            let _ = engine.stop_for_device_support_off().await;
            prev.disabled = true;
        }
        return;
    }
    if prev.disabled {
        if !active {
            // Sent while device support was being turned off.
            return;
        }
        prev.disabled = false;
        engine.resume_after_device_support_on().await;
    }
    let mut next_paused = HashSet::new();
    let mut next_read_only = HashSet::new();
    for device in &state.devices {
        if device.paused == Some(true) {
            next_paused.insert(device.id.clone());
            // Skip calling `pause_device` when the engine already considers `device` stopped
            // (e.g. a `SidecarTransition` latch overlaid onto `DeviceService` state by
            // `with_phone_bridge_overlay`): otherwise the watcher would promote a transient
            // `SidecarTransition` latch into `PauseSource::Operator` and block #6793 teardown
            // recovery. Explicit operator pauses synchronously upgrade provenance via
            // `DeviceService::pause_device` -> `PhoneEngineBridge::record_operator_pause`.
            if !prev.paused_ids.contains(&device.id) && !engine.is_device_stopped(&device.id) {
                engine.pause_device(&device.id).await;
            }
        } else {
            if prev.paused_ids.contains(&device.id) {
                engine.follow_device_resume(&device.id).await;
            }
            if device.physical && device.allow_control == Some(false) {
                next_read_only.insert(device.id.clone());
                if !prev.read_only_ids.contains(&device.id) {
                    engine.revoke_device_control(&device.id).await;
                }
            }
        }
    }
    prev.paused_ids = next_paused;
    prev.read_only_ids = next_read_only;
}

#[cfg(test)]
#[path = "phone_policy_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "phone_policy_reentrancy_tests.rs"]
mod reentrancy_tests;
