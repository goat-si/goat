//! Settings > Devices for a person on another machine (`device_settings` over Pen 2): the same steps
//! the local `/api/device/*` routes run, answered as JSON. The physical iOS steps record the list and
//! the control policy into this service the same way the local proxy does.

use std::sync::Arc;

use serde_json::{Value, json};

use super::DeviceService;

impl DeviceService {
    /// The physical iPhones and iPads connected here (`GET /api/device/physical-ios/devices`).
    pub async fn settings_physical_ios_devices(self: &Arc<Self>) -> Result<Value, String> {
        if !self.is_enabled_and_active() {
            return Err("device support unavailable".into());
        }
        let phys = self.resolve_physical_ios().map_err(|e| e.to_string())?;
        let devices = phys.list_devices().await.map_err(|e| e.to_string())?;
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
