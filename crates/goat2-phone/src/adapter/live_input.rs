//! Entry points for live input: one event, or text that belongs to one app.

use super::*;

/// Taints the session when text on its way to the phone is dropped before the driver answered.
struct TextOnItsWay<'a> {
    adapter: &'a Goat2PhoneAdapter,
    device_id: &'a str,
    answered: bool,
}

impl Drop for TextOnItsWay<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.adapter.mark_adapter_tainted(self.device_id);
        }
    }
}

impl Goat2PhoneAdapter {
    /// Dispatches a low-latency 60Hz interactive live input event enforcing `control_epoch`,
    /// [`PrivacyCurtainGate`], [`PolicyGuard`], taint, and Tier-A foreground binding.
    pub async fn send_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        self.send_live_input_to(device_id, control_epoch, event, None)
            .await
    }

    /// Types `text` where the focus is, refused with `foreground_changed` unless `app` is in front.
    /// Taints the session when the text may have landed without a word from the driver.
    pub async fn send_text_to_app(
        &self,
        device_id: &str,
        control_epoch: u64,
        text: &str,
        app: &str,
    ) -> Result<ActionEffect, PhoneError> {
        let event = LiveInputEvent::Text {
            text: text.to_owned(),
        };
        let mut on_its_way = TextOnItsWay {
            adapter: self,
            device_id,
            answered: false,
        };
        let result = self
            .send_live_input_to(device_id, control_epoch, event, Some(app))
            .await;
        on_its_way.answered = !matches!(result, Ok(ActionEffect::Unknown));
        result
    }

    async fn send_live_input_to(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
        app: Option<&str>,
    ) -> Result<ActionEffect, PhoneError> {
        let target =
            CommandTarget::with_epoch(device_id, control_epoch).fenced(&self.privacy_curtain);
        let dev_lock = self.device_recovery_lock(device_id);
        let _recovery_guard = dev_lock.lock().await;
        // Even the first event may have landed before the reply was lost. Record
        // that uncertainty before releasing the device lock to the next action.
        let result = self
            .send_live_input_locked(&target, control_epoch, event, app)
            .await;
        if !matches!(result, Ok(ActionEffect::NotSent)) {
            self.mark_mutated_since_observe(device_id);
        }
        if let Err(err) = &result {
            self.note_error_lock(device_id, err);
        }
        if matches!(result, Err(PhoneError::Transport(_))) {
            self.mark_adapter_tainted(device_id);
        }
        result
    }
}
