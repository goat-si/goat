//! One read of the screen judged by `phone.assert`, without replacing the caller's snapshot.

use super::*;
use crate::assertion::{AssertVerdict, ScreenAssertion};
use crate::guards::detail_has_attested_surface_metadata;

const READ_MAX_RETRIES: usize = 3;
const READ_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

impl Goat2PhoneAdapter {
    pub async fn assert_screen(
        &self,
        target: impl Into<CommandTarget>,
        assertion: &ScreenAssertion,
    ) -> AssertVerdict {
        let target = target.into();
        let device_id = target.device_id.clone();
        let before = self.privacy_curtain.snapshot(&device_id);
        if before.active {
            return AssertVerdict::Refused("privacy_curtain_active".to_owned());
        }
        let use_sidecar = self.use_sidecar_for(&device_id).await;
        let mut receipt = if use_sidecar {
            self.observe_sidecar_with_transition_retries(
                &device_id,
                READ_MAX_RETRIES,
                READ_RETRY_DELAY,
                || self.observe_background_for_wait(&target),
            )
            .await
            .0
        } else {
            self.engine.peek(&device_id).await
        };
        if self.privacy_curtain.snapshot(&device_id) != before {
            return AssertVerdict::Refused("privacy_curtain_active".to_owned());
        }
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if receipt.verdict != CommandVerdict::Confirmed {
            let code = receipt.error_code.unwrap_or_default();
            return AssertVerdict::Refused(code);
        }
        let fg = parse_cached_observation(&receipt).foreground_bundle;
        if fg.is_some_and(|app| self.is_protected_app(&app)) {
            return AssertVerdict::Refused("hard_denied_app".to_owned());
        }
        if use_sidecar && !detail_has_attested_surface_metadata(&receipt.detail) {
            return AssertVerdict::Refused("surface_metadata_invalid".to_owned());
        }
        assertion.judge(&receipt.detail)
    }
}
