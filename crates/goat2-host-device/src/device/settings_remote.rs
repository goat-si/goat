//! Settings > Devices for a person on another machine (`device_settings` over Pen 2): the same steps
//! the local `/api/device/*` routes run, answered as JSON. The physical iOS steps record the list and
//! the control policy into this service the same way the local proxy does.

use std::sync::Arc;

use serde_json::{Value, json};

use super::DeviceService;
use crate::physical_ios::PhysicalIosError;

impl super::DeviceConfigureInput {
    /// The configure step a person on another machine sent (`DeviceSettingsRequest::Configure`),
    /// as the local `POST /api/device/configure` input; `None` for any other step.
    pub fn from_settings_request(request: &goat2_contracts::DeviceSettingsRequest) -> Option<Self> {
        let goat2_contracts::DeviceSettingsRequest::Configure {
            enable_device_support,
            enable_agent_device_access,
            onboarding_completed,
            block_sensitive_apps,
            phone_secure_screen_curtain,
            project_agent_access,
            protected_apps,
        } = request
        else {
            return None;
        };
        Some(Self {
            enabled: *enable_device_support,
            agent_access_enabled: *enable_agent_device_access,
            onboarding_completed: *onboarding_completed,
            block_sensitive_apps: *block_sensitive_apps,
            phone_secure_screen_curtain: *phone_secure_screen_curtain,
            project_agent_access: project_agent_access.clone(),
            protected_apps: protected_apps.clone(),
        })
    }
}

/// A failed `physicalIosList` for another machine: the public message, and the recovery id a person
/// acts on there (sent as `CommandError.details.recovery`). Never the probe's own error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalIosListError {
    pub message: String,
    pub recovery: Option<&'static str>,
}

impl From<PhysicalIosError> for PhysicalIosListError {
    fn from(err: PhysicalIosError) -> Self {
        Self {
            recovery: err.recovery().map(|recovery| recovery.id()),
            message: err.to_string(),
        }
    }
}

impl PhysicalIosListError {
    /// `CommandError.details` for the asking window: the recovery id, when there is one.
    pub fn details(&self) -> Option<Value> {
        self.recovery
            .map(|recovery| json!({ "recovery": recovery }))
    }
}

impl DeviceService {
    /// The physical iPhones and iPads connected here (`GET /api/device/physical-ios/devices`).
    pub async fn settings_physical_ios_devices(
        self: &Arc<Self>,
    ) -> Result<Value, PhysicalIosListError> {
        if !self.is_enabled_and_active() {
            return Err(PhysicalIosListError {
                message: "device support unavailable".into(),
                recovery: None,
            });
        }
        let phys = self.resolve_physical_ios()?;
        let devices = phys.list_devices().await?;
        self.record_physical_ios_devices(&phys, &devices);
        Ok(json!({ "ok": true, "devices": devices }))
    }

    /// Let agents control one physical iPhone or iPad here, or stop them
    /// (`POST /api/device/physical-ios/{udid}/control-mode`).
    pub async fn settings_physical_ios_control_mode(
        self: &Arc<Self>,
        udid: &str,
        allow_control: bool,
    ) -> Result<Value, String> {
        if !self.is_enabled_and_active() {
            return Err("device support unavailable".into());
        }
        let phys = self.resolve_physical_ios().map_err(|e| e.to_string())?;
        self.set_physical_ios_control(&phys, udid, allow_control)
            .await
            .map_err(|e| e.to_string())?;
        self.update_physical_ios_policy(udid, None, Some(allow_control));
        Ok(json!({ "ok": true, "allowControl": allow_control }))
    }
}
