//! Dual-signature (Ed25519 + ML-DSA-65) delta manifest verification and update planning bridge
//! compatible with GOAT 2's host update trust, channel, expiry, serial, and anti-downgrade rules.

use super::{pq, release_source, validate_release_base_url};
use goat2_host_kit::delta_ota::manifest::current_unix_millis;
use goat2_host_kit::delta_ota::{
    DeltaDescriptor, DeltaError, SignedDeltaManifest, select_delta_for_installed_base,
    verify_ed25519_any,
};
use url::Url;

/// FIPS 204 ML-DSA-65 context string binding signatures to GOAT 2 signed delta manifests.
pub const DELTA_MANIFEST_MLDSA65_CONTEXT: &[u8] = b"goat2-release-delta-manifest-v1";

/// Result of evaluating a verified [`SignedDeltaManifest`] against an installed host artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeltaUpdatePlan {
    /// A signed, policy-compliant delta descriptor matched the installed base artifact.
    ApplyDelta {
        descriptor: DeltaDescriptor,
        pq_outcome: pq::Outcome,
    },
    /// The manifest was valid and policy-compliant, but no compatible delta matched the installed
    /// base artifact; caller should download the full signed installer instead.
    FallbackToFull { reason: String },
}

/// Cryptographically verifies a [`SignedDeltaManifest`] over its canonical payload using GOAT 2's
/// Ed25519 key ring and ML-DSA-65 [`pq::Trust`], and validates every descriptor URL against
/// `origin_url` (blocking SSRF / loopback redirects from remote origins).
///
/// Always fails closed with a non-fallback [`DeltaError`] on signature, post-quantum policy,
/// schema, or URL violations.
pub fn verify_signed_delta_manifest(
    manifest: &SignedDeltaManifest,
    ed25519_keys: &[Vec<u8>],
    pq_trust: &pq::Trust,
    origin_url: &Url,
) -> Result<pq::Outcome, DeltaError> {
    let payload = manifest.canonical_signing_payload()?;

    verify_ed25519_any(
        &payload,
        manifest.ed25519_signature.as_bytes(),
        ed25519_keys,
    )?;

    let pq_outcome = pq::check_with_context(
        pq_trust,
        &payload,
        DELTA_MANIFEST_MLDSA65_CONTEXT,
        manifest.mldsa65_signature.as_deref().map(str::as_bytes),
        "delta manifest ML-DSA-65 signature",
    )
    .map_err(DeltaError::PqPolicyViolation)?;

    for desc in &manifest.deltas {
        let parsed = validate_release_base_url(&desc.url).map_err(DeltaError::DisallowedUrl)?;
        if !release_source::target_allowed(origin_url, &parsed) {
            return Err(DeltaError::DisallowedUrl(format!(
                "delta URL {} is not allowed from release origin {}",
                desc.url, origin_url
            )));
        }
    }

    Ok(pq_outcome)
}

/// Parameters for [`evaluate_delta_update_plan`].
#[derive(Debug, Clone, Copy)]
pub struct DeltaPlanRequest<'a> {
    pub origin_url: &'a Url,
    pub current_version: &'a str,
    pub installed_base_sha256: &'a str,
    pub expected_to_version: Option<&'a str>,
    pub expected_platform: Option<&'a str>,
    /// Optional monotonic serial floor: when set, manifests with missing or lower serials fail closed.
    pub min_serial: Option<u64>,
    /// Optional UTC wall-clock time in Unix milliseconds for `expires_at` checks (defaults to now).
    pub now_unix_millis: Option<i64>,
    pub target_policy: release_source::TargetPolicy,
}

/// Verifies `manifest` (Ed25519 + ML-DSA-65 + origin URL checks), enforces expiry, platform,
/// serial floor, and GOAT 2 channel/anti-downgrade policy (`release_source::check_update_target`),
/// and selects either a matching delta descriptor or an explicit full-installer fallback.
///
/// Cryptographic, PQ-policy, SSRF, expiry, serial, platform, channel, and downgrade failures
/// return `Err(...)` (hard reject, `err.should_fallback_to_full() == false`). Only a valid,
/// policy-compliant manifest with no matching base returns `Ok(DeltaUpdatePlan::FallbackToFull { .. })`.
pub fn evaluate_delta_update_plan(
    manifest: &SignedDeltaManifest,
    ed25519_keys: &[Vec<u8>],
    pq_trust: &pq::Trust,
    request: &DeltaPlanRequest<'_>,
) -> Result<DeltaUpdatePlan, DeltaError> {
    let pq_outcome =
        verify_signed_delta_manifest(manifest, ed25519_keys, pq_trust, request.origin_url)?;

    let now_ms = request.now_unix_millis.unwrap_or_else(current_unix_millis);
    manifest.check_not_expired_at_unix_millis(now_ms)?;

    if let Some(expected_to) = request.expected_to_version
        && manifest.to_version != expected_to
    {
        return Err(DeltaError::TargetPolicyRejected(format!(
            "delta manifest targets {}, expected {expected_to}",
            manifest.to_version
        )));
    }

    if let Some(expected_platform) = request.expected_platform
        && manifest.platform.as_deref() != Some(expected_platform)
    {
        return Err(DeltaError::TargetPolicyRejected(format!(
            "delta manifest platform {:?} does not match expected {expected_platform}",
            manifest.platform
        )));
    }

    if let Some(floor) = request.min_serial {
        match manifest.serial {
            Some(serial) if serial >= floor => {}
            Some(serial) => {
                return Err(DeltaError::TargetPolicyRejected(format!(
                    "delta manifest serial {serial} is below monotonic floor {floor}"
                )));
            }
            None => {
                return Err(DeltaError::TargetPolicyRejected(format!(
                    "delta manifest omits serial while monotonic floor {floor} is active"
                )));
            }
        }
    }

    if let Some(tag_channel) = release_source::channel_of(&manifest.to_version)
        && let Some(ref declared) = manifest.channel
        && declared != tag_channel.name()
    {
        return Err(DeltaError::TargetPolicyRejected(format!(
            "delta manifest declares channel {declared}, but tag {} is {}",
            manifest.to_version,
            tag_channel.name()
        )));
    }

    release_source::check_update_target(
        &manifest.to_version,
        request.current_version,
        request.target_policy,
    )
    .map_err(DeltaError::TargetPolicyRejected)?;

    match select_delta_for_installed_base(
        &manifest.deltas,
        request.current_version,
        request.installed_base_sha256,
        &manifest.to_version,
    ) {
        Some(descriptor) => Ok(DeltaUpdatePlan::ApplyDelta {
            descriptor: descriptor.clone(),
            pq_outcome,
        }),
        None => Ok(DeltaUpdatePlan::FallbackToFull {
            reason: format!(
                "no delta descriptor matches installed base {} ({})",
                request.current_version, request.installed_base_sha256
            ),
        }),
    }
}

#[cfg(test)]
#[path = "delta_manifest_tests.rs"]
mod tests;
