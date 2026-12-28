//! Reading the screen again after a frame that the sidecar could not attest.
//!
//! Such a frame is never accepted. When nothing else is wrong with it, the next read may well be
//! attested: an app was starting, a system dialog just closed, or the keyboard was opening. So the
//! host refreshes what it knows of the app in front and reads again, a few times at most. Every new
//! frame passes all checks from the start.

use std::time::{Duration, Instant};

use super::live_evidence::{LiveEvidence, curtain_is_unreadable_tree};
use super::*;
use crate::guards::{
    FOREGROUND_MISMATCH_KEY, SensitiveSurfaceLeak, cause_of,
    detect_sensitive_surface_leak_excluding_unattested, malformed_field, security_finding_cause,
};
use crate::wait::{HARD_SECURITY_BANNERS, HARD_SECURITY_SIGNAL_KEYS};

/// Most extra reads of one observation.
const MAX_REREADS: usize = 3;
/// A device that was attested before gets one extra read, and more only while this lasts: a slow
/// driver would otherwise multiply its own delay.
const WARM_REREAD_WINDOW: Duration = Duration::from_secs(3);
const FOREGROUND_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);
/// Pause before the one extra read of a background look.
const BACKGROUND_REREAD_DELAY: Duration = Duration::from_millis(150);
/// Cell time that stays free after another read, so the caller still gets its answer.
const CELL_MARGIN: Duration = Duration::from_secs(2);

/// Whether the cell has time for one more read that takes as long as the last one, and `extra`.
fn has_time_for_reread(last_read: Duration, extra: Duration) -> bool {
    crate::input_budget::time_left().is_none_or(|left| left >= last_read + extra + CELL_MARGIN)
}

/// The extra reads of one observation so far.
pub(super) struct SurfaceRereads {
    started: Instant,
    read_started: Instant,
    count: usize,
    /// The app the foreground refresh named.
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

/// What a refusal for `leak` says about its cause. `detail` is the refused frame.
pub(super) fn leak_detail(method: &str, leak: &SensitiveSurfaceLeak, detail: &Value) -> Value {
    if leak.code != "surface_metadata_invalid" {
        return json!({ "method": method, "reason": leak.reason });
    }
    let evidence = LiveEvidence::from_payload(detail);
    if evidence.locked == Some(true) || evidence.finding.is_some() {
        let cause = security_finding_cause();
        return json!({ "method": method, "reason": cause.reason, "surfaceCause": cause.token });
    }
    let cause = cause_of(detail);
    let mut out = json!({ "method": method, "reason": cause.reason, "surfaceCause": cause.token });
    if let Some(field) = malformed_field(detail) {
        out["surfaceField"] = json!(field);
    }
    out
}

/// [leak_detail] of a refused observation: it shows no elements, and a curtain unless the leak is
/// only a missing developer image.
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
    /// Records that the running daemon attested `device_id`'s surface.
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

    /// Decides whether an observation reads again after `receipt`, and counts that read.
    pub(super) async fn takes_reread(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
        rereads: &mut SurfaceRereads,
    ) -> bool {
        let last_read = rereads.read_started.elapsed();
        let warm = self.was_attested(device_id);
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

    /// Asks the sidecar which app is in front now. It sends nothing to the phone and allows nothing.
    /// False when the answer itself speaks against the screen: then there is no second read.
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

    /// Whether the only thing wrong with `receipt` is that the sidecar could not attest the surface
    /// in this one frame. Every security flag is explicitly clear, or the only curtain is the one the
    /// sidecar raises itself when it cannot read the app's elements. An allowed app is in front, or
    /// none is named. Such a frame is never accepted, but another read may be attested.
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
