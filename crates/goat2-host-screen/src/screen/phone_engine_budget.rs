//! Input sends only when the cell can still see its outcome (#6352).
//!
//! On a physical iPhone with a busy app one input takes several seconds (the host's foreground
//! check plus the device round trip). An input started just before the cell's deadline was cut off
//! in flight and came back `unknown_outcome` even when it never landed. An input now needs
//! [`PHYSICAL_INPUT_BUDGET`] (physical phones) or [`VIRTUAL_INPUT_BUDGET`] (simulators, emulators and
//! phones the host has not identified yet) left in the cell, or it refuses `deadline_exceeded` with
//! nothing sent. Control calls (claim, release, emergency stop, HID release) never need budget.

use std::time::Duration;

use goat2_phone::Platform;

use super::*;

/// Cell time an input needs on a physical phone before it is sent.
pub(super) const PHYSICAL_INPUT_BUDGET: Duration = Duration::from_secs(10);
/// Cell time an input needs on a simulator, an emulator or an unidentified phone.
pub(super) const VIRTUAL_INPUT_BUDGET: Duration = Duration::from_secs(2);

/// Methods that send input to the phone.
pub(super) fn sends_input(method: PhoneMethod) -> bool {
    matches!(
        method,
        PhoneMethod::PhoneTap
            | PhoneMethod::PhoneType
            | PhoneMethod::PhoneSwipe
            | PhoneMethod::PhonePress
            | PhoneMethod::PhoneOpenApp
            | PhoneMethod::PhoneOpenUrl
            | PhoneMethod::PhoneClipboard
            | PhoneMethod::PhoneFillSecret
            | PhoneMethod::PhoneFillLogin
            | PhoneMethod::PhonePressKey
            | PhoneMethod::PhoneScrollUntilVisible
            | PhoneMethod::PhonePinch
            | PhoneMethod::PhoneRotate
    )
}

impl Goat2PhoneEngine {
    /// The cell time one input on `device_id` needs before it is sent.
    pub(super) fn input_budget(&self, device_id: &str) -> Duration {
        match self.adapter.cached_device_platform(device_id) {
            Some(Platform::PhysicalIos | Platform::PhysicalAndroid) => PHYSICAL_INPUT_BUDGET,
            _ => VIRTUAL_INPUT_BUDGET,
        }
    }

    /// Refuses `deadline_exceeded`, nothing sent, when the cell has less than the input budget left.
    pub(super) fn require_input_budget(
        &self,
        ctx: &PhoneCallCtx,
        device_id: &str,
    ) -> Result<(), PhoneError> {
        let left = ctx
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        if left < self.input_budget(device_id) {
            return Err(refusal("deadline_exceeded"));
        }
        Ok(())
    }

    /// Scopes the active cell input budget around an adapter write so the adapter re-checks the
    /// remaining deadline margin immediately before sending on the wire (after any slow
    /// accessibility/foreground probes).
    pub(super) async fn with_input_budget<F: std::future::Future>(
        &self,
        ctx: &PhoneCallCtx,
        device_id: &str,
        fut: F,
    ) -> F::Output {
        let budget = goat2_phone::InputBudget {
            deadline: ctx.deadline,
            min_remaining: self.input_budget(device_id),
        };
        goat2_phone::scope_input_budget(budget, fut).await
    }
}
