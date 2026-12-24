//! Bounded retry of the first reads after a sidecar starts, before it can attest the surface.
//!
//! An unattested frame is never accepted. A device whose surface this daemon has not attested yet
//! only gets a few more reads before the observation is refused.

use super::*;
use crate::wait::{HARD_SECURITY_BANNERS, HARD_SECURITY_SIGNAL_KEYS};

/// Extra reads a cold device gets.
pub(super) const COLD_START_MAX_RETRIES: usize = 3;

fn is_false(detail: &Value, key: &str) -> bool {
    detail.get(key) == Some(&Value::Bool(false))
}

/// True when any security signal is raised, or cannot be read as a flag.
fn raises_hard_signal(detail: &Value) -> bool {
    let banner = match detail.get("banners") {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => items.iter().any(|item| {
            item.as_str().is_none_or(|banner| {
                HARD_SECURITY_BANNERS
                    .iter()
                    .any(|hard| banner.eq_ignore_ascii_case(hard))
            })
        }),
        Some(_) => true,
    };
    let raised = |signals: Option<&Value>| match signals {
        None | Some(Value::Null) => false,
        Some(Value::Object(map)) => HARD_SECURITY_SIGNAL_KEYS
            .iter()
            .filter_map(|key| map.get(*key))
            .any(|v| !matches!(v, Value::Null | Value::Bool(false))),
        Some(_) => true,
    };
    let signals = detail.get("curtainSignals");
    banner || raised(signals) || raised(signals.and_then(|s| s.get("platform")))
}

impl Goat2PhoneAdapter {
    /// Records that the running daemon attested `device_id`'s surface.
    pub(super) fn note_surface_attested(&self, device_id: &str) {
        self.attested_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), self.sidecar.daemon_generation());
    }

    /// Whether `receipt` is a plain unattested frame of a device this daemon never attested, with
    /// every security flag explicitly clear and an allowed app in front.
    pub(super) async fn is_cold_unattested_frame(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
    ) -> bool {
        let attested = self
            .attested_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            == Some(&self.sidecar.daemon_generation());
        !attested && self.is_plain_unattested_frame(device_id, receipt).await
    }

    /// Whether the only thing wrong with `receipt` is that the sidecar could not attest the surface
    /// in this one frame: every security flag is explicitly clear and an allowed app is in front.
    /// Such a frame is never accepted, but another read may be attested.
    pub(super) async fn is_plain_unattested_frame(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
    ) -> bool {
        let detail = &receipt.detail;
        if receipt.verdict != CommandVerdict::Confirmed
            || crate::guards::detect_sensitive_surface_leak(&self.sensitive_denylist, detail)
                .is_none_or(|leak| leak.code != "surface_metadata_invalid")
            || crate::guards::detect_sensitive_surface_leak_excluding_unattested(
                &self.sensitive_denylist,
                detail,
            )
            .is_some()
            || !["locked", "secureScreenDetected", "privacyCurtainActive"]
                .iter()
                .all(|key| is_false(detail, key))
            || detail
                .get("hasPasswordField")
                .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)))
            || raises_hard_signal(detail)
        {
            return false;
        }
        let platform = self.resolve_device_platform(device_id).await;
        !matches!(
            self.policy_guard.evaluate(&PolicyContext {
                device_id: device_id.to_owned(),
                platform,
                foreground_bundle: parse_cached_observation(receipt).foreground_bundle,
                allow_control: false,
                method: "phone.observe".to_owned(),
                is_mutating: false,
                secret_handle: None,
            }),
            PolicyDecision::Deny { .. }
        )
    }
}
