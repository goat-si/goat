//! Host-owned access policy and lifecycle event propagation for `screen.phone()`.
//!
//! Bridges Layer-4 [`crate::device::DeviceService`] and host emergency-stop state into the
//! Layer-2 [`crate::screen::phone_port::PhoneEngine`] port without violating the Layer DAG.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{ComputerUseControlState, ThreadId};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::device::{DeviceHostStatus, DeviceService, DeviceServiceState};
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
                next_step: "Computer use emergency stop is active; resume before using phone automation.",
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
        let matching: Vec<_> = state
            .devices
            .iter()
            .filter(|d| d.id.eq_ignore_ascii_case(device_id))
            .collect();
        if matching.is_empty() {
            return PhoneAccessDecision::Denied {
                code: "device_control_unapproved",
                next_step: "Device is not recognized or approved in DeviceService; nothing was sent.",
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
}

/// Spawns a background watcher propagating [`DeviceService`] disable/shutdown, pause, and
/// read-only/control-disabled transitions to `engine`.
///
/// Holds only weak references to `devices` and `engine` so dropping the host terminates the task.
pub fn spawn_device_event_watcher(
    devices: &Arc<DeviceService>,
    engine: &Arc<dyn PhoneEngine>,
) -> Option<tokio::task::JoinHandle<()>> {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return None;
    };
    let mut events_rx = devices.subscribe();
    let mut revocation_rx = devices.media_revocation_watch();
    let _ = revocation_rx.borrow_and_update();
    let weak_devices = Arc::downgrade(devices);
    let weak_engine = Arc::downgrade(engine);

    Some(runtime.spawn(async move {
        loop {
            tokio::select! {
                rev = revocation_rx.changed() => {
                    let Some(engine) = weak_engine.upgrade() else {
                        break;
                    };
                    match rev {
                        Ok(()) => {
                            let _ = engine.emergency_stop_all().await;
                        }
                        Err(_) => break,
                    }
                }
                evt = events_rx.recv() => {
                    let Some(engine) = weak_engine.upgrade() else {
                        break;
                    };
                    match evt {
                        Ok(state) => sync_state_to_engine(&engine, &state).await,
                        Err(RecvError::Lagged(_)) => {
                            if let Some(devices) = weak_devices.upgrade() {
                                let state = devices.state().await;
                                sync_state_to_engine(&engine, &state).await;
                            }
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        }
    }))
}

async fn sync_state_to_engine(engine: &Arc<dyn PhoneEngine>, state: &DeviceServiceState) {
    if state.host_status == DeviceHostStatus::Disabled {
        let _ = engine.emergency_stop_all().await;
        return;
    }
    for device in &state.devices {
        if device.paused == Some(true) {
            engine.pause_device(&device.id).await;
        } else if device.physical && device.allow_control == Some(false) {
            engine.revoke_device_control(&device.id).await;
        }
    }
}

#[cfg(test)]
#[path = "phone_policy_tests.rs"]
mod tests;
