//! Companion phones on [`Goat2PhoneAdapter`]: they never go to the sidecar.

use async_trait::async_trait;
use base64::Engine as _;

use super::*;
use crate::companion::CompanionDriverRegistrar;

#[async_trait]
impl CompanionDriverRegistrar for Goat2PhoneAdapter {
    async fn register_companion(&self, descriptor: DeviceDescriptor, driver: Arc<dyn PhoneDriver>) {
        self.note_device_platform(&descriptor.device_id, descriptor.platform);
        self.engine.register_companion(descriptor, driver).await;
        self.notify_pause_state_changed();
    }

    async fn unregister_companion(&self, device_id: &str) {
        self.engine.unregister_companion(device_id).await;
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device_id);
    }
}

impl Goat2PhoneAdapter {
    /// Whether `device_id` is a companion phone, connected or away.
    pub async fn is_companion(&self, device_id: &str) -> bool {
        self.engine.is_companion(device_id).await
    }

    /// The connected companion phone `device_id`, found without asking (or starting) the sidecar.
    pub async fn companion_device(&self, device_id: &str) -> Option<DeviceDescriptor> {
        self.engine
            .companion_devices()
            .await
            .into_iter()
            .find(|d| d.device_id.eq_ignore_ascii_case(device_id))
    }

    /// The control epoch `owner` may use on a companion phone right now, for host operations that
    /// are not phone commands (notification replies). The error is a refusal code.
    pub async fn admit_companion_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<u64, &'static str> {
        if self.is_device_stopped(device_id) {
            return Err("control_paused");
        }
        if self.is_adapter_tainted(device_id) {
            return Err("tainted_session");
        }
        self.engine.admit_companion_control(device_id, owner).await
    }

    /// Adds the driver's picture to a confirmed observation of an unlocked, unsecured screen. The
    /// caller still drops it when its own curtain or context checks fail.
    pub(super) async fn attach_in_process_image(&self, device_id: &str, detail: &mut Value) {
        let is_false = |key: &str| detail.get(key).and_then(Value::as_bool) == Some(false);
        if !is_false("locked")
            || !is_false("secureScreenDetected")
            || self.privacy_curtain.is_active(device_id)
        {
            return;
        }
        if let Some(bytes) = self.engine.capture_screen_image(device_id).await
            && let Some(obj) = detail.as_object_mut()
        {
            obj.insert(
                "screenshotBase64".to_owned(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
            );
        }
    }
}
