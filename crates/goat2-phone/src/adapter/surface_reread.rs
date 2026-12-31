//! Never accept an unattested frame. If attestation alone failed during a transition, bound retries
//! and run every check again on each new frame.

use std::time::{Duration, Instant};

use super::live_evidence::{LiveEvidence, curtain_is_unreadable_tree};
use super::*;
use crate::guards::{
    FOREGROUND_MISMATCH_KEY, SensitiveSurfaceLeak, cause_of,
    detect_sensitive_surface_leak_excluding_unattested, malformed_field, security_finding_cause,
};
use crate::wait::{HARD_SECURITY_BANNERS, HARD_SECURITY_SIGNAL_KEYS};

const MAX_REREADS: usize = 3;
/// After prior attestation, bound retries beyond the first to limit slow-driver delays.
const WARM_REREAD_WINDOW: Duration = Duration::from_secs(3);
const FOREGROUND_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);
const BACKGROUND_REREAD_DELAY: Duration = Duration::from_millis(150);
/// Cell time that stays free after another read, so the caller still gets its answer.
const CELL_MARGIN: Duration = Duration::from_secs(2);

/// Whether the cell has time for one more read that takes as long as the last one, and `extra`.
fn has_time_for_reread(last_read: Duration, extra: Duration) -> bool {
    crate::input_budget::time_left().is_none_or(|left| left >= last_read + extra + CELL_MARGIN)
}

pub(super) struct SurfaceRereads {
    started: Instant,
    read_started: Instant,
    count: usize,
    live_foreground: Option<String>,
}

impl SurfaceRereads {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            read_started: now,
            count: 0,
            live_foreground: None,
        }
    }

    /// Marks a frame that names another app than the refresh did, so its refusal can say so.
    pub(super) fn mark_mismatch(&self, receipt: &mut CommandReceipt) {
        let shown = parse_cached_observation(receipt).foreground_bundle;
        if let (Some(live), Some(shown), Some(detail)) =
            (&self.live_foreground, shown, receipt.detail.as_object_mut())
            && !live.eq_ignore_ascii_case(shown.trim())
        {
            detail.insert(FOREGROUND_MISMATCH_KEY.to_owned(), json!(true));
        }
    }
}

pub(super) fn leak_detail(method: &str, leak: &SensitiveSurfaceLeak, detail: &Value) -> Value {
    if leak.code != "surface_metadata_invalid" {
        return json!({ "method": method, "reason": leak.reason });
    }
    let evidence = LiveEvidence::from_payload(detail);
    let security = evidence.locked == Some(true) || evidence.finding.is_some();
    let cause = if security {
        security_finding_cause()
    } else {
        cause_of(detail)
    };
    let mut out = json!({ "method": method, "reason": cause.reason, "surfaceCause": cause.token });
    if security {
        if let Some(gap) = crate::guards::window_gap(detail) {
            out["surfaceGap"] = json!(gap.token);
        }
    } else if let Some(field) = malformed_field(detail) {
        out["surfaceField"] = json!(field);
    }
    out
}

/// Refusals hide elements and raise a curtain except for a missing developer image alone.
pub(super) fn curtained_leak_detail(leak: &SensitiveSurfaceLeak, detail: &Value) -> Value {
    let mut out = leak_detail("phone.observe", leak, detail);
    out["privacyCurtainActive"] = json!(leak.code != crate::ios_diagnostics::DDI_NOT_MOUNTED_CODE);
    out["elements"] = json!([]);
    out
}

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
    pub(super) fn note_surface_attested(&self, device_id: &str) {
        self.attested_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), self.sidecar.daemon_generation());
    }

    fn was_attested(&self, device_id: &str) -> bool {
        self.attested_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            == Some(&self.sidecar.daemon_generation())
    }

    // The simulator hides the entire tree while locating a moving window. Only an interactive
    // read may discard this empty reply and ask for one new frame. Input preflights still refuse.
    fn hidden_window_transition(&self, device_id: &str, detail: &Value) -> bool {
        let Some([gap]) = detail["surfaceGaps"].as_array().map(Vec::as_slice) else {
            return false;
        };
        let Some(banners) = detail["banners"].as_array() else {
            return false;
        };
        matches!(
            gap.as_str(),
            Some("window_position_unproven" | "window_size_unknown")
        ) && detail["platform"] == "ios_simulator"
            && self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(device_id)
                .is_some_and(|seen| {
                    seen.platform == Some(Platform::IosSimulator)
                        && seen.surface_screened
                        && seen.locked == Some(false)
                        && !seen.secure_screen_detected
                        && seen
                            .foreground_bundle
                            .as_deref()
                            .is_some_and(|app| detail["foregroundBundle"] == app)
                })
            && detail["surfaceAttested"] == false
            && detail["secureScreenDetected"] == true
            && detail["privacyCurtainActive"] == true
            && detail["curtainTrigger"] == "secure_screen"
            && detail["curtainSignals"]["platform"]["unidentifiedRootRemaining"] == true
            && detail["locked"] == false
            && detail["hasPasswordField"] == false
            && detail["imageIncluded"] == false
            && detail["control"]["paused"] != true
            && detail["securityMetadataUnavailable"] != true
            && detail.get("screenshotBase64").is_none()
            && detail["elements"].as_array().is_some_and(Vec::is_empty)
            && detail["maskedRegions"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && banners.iter().any(|b| b == "unidentified_pane_fail_closed")
            && banners.iter().all(|b| {
                matches!(
                    b.as_str(),
                    Some(
                        "unidentified_pane_fail_closed"
                            | "privacy_curtain_active"
                            | "secure_screen_detected"
                            | "wait_auth_recommended"
                    )
                )
            })
            && !raises_hard_signal(detail)
            && detect_sensitive_surface_leak_excluding_unattested(&self.sensitive_denylist, detail)
                .is_none()
    }

    pub(super) async fn takes_reread(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
        rereads: &mut SurfaceRereads,
    ) -> bool {
        let last_read = rereads.read_started.elapsed();
        let warm = self.was_attested(device_id);
        if warm
            && rereads.count == 0
            && receipt.verdict == CommandVerdict::Confirmed
            && has_time_for_reread(last_read, BACKGROUND_REREAD_DELAY)
            && self.hidden_window_transition(device_id, &receipt.detail)
        {
            let bundles = LiveEvidence::from_payload(&receipt.detail).bundles;
            if self
                .remember_denied_bundle(device_id, "phone.observe", &bundles)
                .await
                .is_some()
            {
                return false;
            }
            self.distrust_last_observation(device_id);
            rereads.count = MAX_REREADS;
            return true;
        }
        let refresh = if warm && rereads.count == 0 {
            FOREGROUND_REFRESH_TIMEOUT
        } else {
            Duration::ZERO
        };
        if rereads.count >= MAX_REREADS
            || !has_time_for_reread(last_read, refresh)
            || !self.is_rereadable_frame(device_id, receipt).await
        {
            return false;
        }
        if warm {
            let allowed = if rereads.count == 0 {
                self.refresh_foreground(device_id, rereads).await
            } else {
                rereads.started.elapsed() <= WARM_REREAD_WINDOW
            };
            if !allowed {
                return false;
            }
        }
        rereads.count += 1;
        rereads.read_started = Instant::now();
        true
    }

    /// A foreground probe can veto a retry but never authorize input.
    async fn refresh_foreground(&self, device_id: &str, rereads: &mut SurfaceRereads) -> bool {
        if !self.sidecar_capabilities().await.probe_foreground {
            return true;
        }
        let probe = self.sidecar.probe_foreground_with_identity(device_id);
        let raw = match tokio::time::timeout(FOREGROUND_REFRESH_TIMEOUT, probe).await {
            Ok(Ok((_, raw, _))) => raw,
            Ok(Err(err)) if super::lock_gate::error_names_lock(&err) => {
                self.note_error_lock(device_id, &err);
                return false;
            }
            _ => return true,
        };
        self.note_lock_evidence(device_id, &raw);
        let evidence = LiveEvidence::from_payload(&raw);
        let denied = self
            .remember_denied_bundle(device_id, "phone.observe", &evidence.bundles)
            .await
            .is_some();
        if denied
            || evidence.locked == Some(true)
            || evidence.finding.is_some()
            || detect_sensitive_surface_leak_excluding_unattested(&self.sensitive_denylist, &raw)
                .is_some()
        {
            return false;
        }
        rereads.live_foreground = ["foregroundBundle", "foreground_bundle"]
            .iter()
            .find_map(|key| raw.get(*key)?.as_str())
            .map(|bundle| bundle.trim().to_owned())
            .filter(|bundle| !bundle.is_empty());
        true
    }

    /// One background look, and a second one when the first was only not attested.
    pub(super) async fn background_look(
        &self,
        target: &CommandTarget,
    ) -> Result<(CommandReceipt, UdsPeerIdentity), PhoneError> {
        let started = Instant::now();
        let first = self
            .sidecar
            .observe_background_with_identity(target)
            .await?;
        if !self.is_rereadable_frame(&target.device_id, &first.0).await
            || self.privacy_curtain.is_active(&target.device_id)
            || !crate::input_budget::has_input_budget()
            || !has_time_for_reread(started.elapsed(), BACKGROUND_REREAD_DELAY)
        {
            return Ok(first);
        }
        tokio::time::sleep(BACKGROUND_REREAD_DELAY).await;
        // A second look that fails says less than the first one did.
        Ok(self
            .sidecar
            .observe_background_with_identity(target)
            .await
            .unwrap_or(first))
    }

    /// Retry only missing attestation with an allowed or unnamed app and clear security flags,
    /// except a curtain solely for an unreadable tree. Never accept this frame.
    pub(super) async fn is_rereadable_frame(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
    ) -> bool {
        let detail = &receipt.detail;
        if receipt.verdict != CommandVerdict::Confirmed
            || crate::guards::detect_sensitive_surface_leak(&self.sensitive_denylist, detail)
                .is_none_or(|leak| leak.code != "surface_metadata_invalid")
            || detect_sensitive_surface_leak_excluding_unattested(&self.sensitive_denylist, detail)
                .is_some()
            || !is_false(detail, "secureScreenDetected")
            || detail
                .get("hasPasswordField")
                .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)))
        {
            return false;
        }
        let all_clear = is_false(detail, "locked")
            && is_false(detail, "privacyCurtainActive")
            && !raises_hard_signal(detail);
        if !all_clear {
            let evidence = LiveEvidence::from_payload(detail);
            if !curtain_is_unreadable_tree(detail)
                || evidence.locked == Some(true)
                || evidence.finding.is_some()
            {
                return false;
            }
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
