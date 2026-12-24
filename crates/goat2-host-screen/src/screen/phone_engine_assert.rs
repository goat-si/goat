//! `phone.assert`: one background read judged against conditions the caller names.

use goat2_phone::{AssertVerdict, ScreenAssertion};
use serde_json::{Value, json};

use super::*;

const DEFAULT_READ_MS: u64 = 30_000;

pub(super) fn parse_assertion(args: &Value) -> Result<ScreenAssertion, PhoneError> {
    ScreenAssertion::parse(args).map_err(invalid_arg)
}

fn failed(condition: &'static str) -> PhoneError {
    let message = match condition {
        "text" => "phone.assert failed: the expected text is not on the screen.",
        "gone" => "phone.assert failed: the text that should be gone is still on the screen.",
        "label" => "phone.assert failed: no element has that label.",
        "role" => "phone.assert failed: no element with that label has the expected role.",
        "value" => "phone.assert failed: the element does not have the expected value.",
        "enabled" => "phone.assert failed: the element is not in the expected enabled state.",
        _ => "phone.assert failed: another app is in front.",
    };
    PhoneError::new("assertion_failed", message, Effect::NotSent)
        .with_next_step("Call phone.observe() to see the current screen before acting.")
        .with_raw_code(SafeRefusalCode::parse_or_unknown("assertion_failed"))
        .with_detail(SafeRefusalCode::parse_or_unknown(condition))
}

impl Goat2PhoneEngine {
    pub(super) async fn handle_assert(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        assertion: &ScreenAssertion,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let (_, hard_stop) = super::waits::clamp_to_cell(ctx, DEFAULT_READ_MS)?;
        let judged = self
            .adapter
            .assert_screen(Self::command_target(binding), assertion);
        match tokio::time::timeout_at(hard_stop, judged)
            .await
            .map_err(|_| refusal("deadline_exceeded"))?
        {
            AssertVerdict::Passed => Ok(PhoneReply {
                value: json!({ "method": "phone.assert", "passed": true }),
                effect: Effect::NotSent,
                image: None,
            }),
            AssertVerdict::Failed(condition) => Err(failed(condition)),
            AssertVerdict::Refused(code) if code == "secure_element_blocked" => {
                Err(PhoneError::new(
                    "secure_element_blocked",
                    "phone.assert answers nothing about the text of a screen with a password field; nothing was sent.",
                    Effect::NotSent,
                )
                .with_next_step(
                    "Assert only foregroundBundle here, or continue once the password screen is gone.",
                )
                .with_raw_code(SafeRefusalCode::parse_or_unknown("secure_element_blocked")))
            }
            AssertVerdict::Refused(code) => Err(refusal(&code)),
        }
    }
}
