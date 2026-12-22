//! The delta half of a host download: with the archive of the running version still cached
//! ([super::delta_base]) and a signed `delta-manifest-<os>-<arch>.json` beside SHA256SUMS, the new
//! archive is rebuilt from a small patch. It must have the digest the signed SHA256SUMS lists, and it
//! then goes through the same private stage as a full download.
//!
//! [DeltaError::should_fallback_to_full] decides what a problem means: a missing or damaged piece
//! leaves the full download, anything that looks like tampering stops the update.
use super::*;
use goat2_host_kit::delta_ota::{
    ApplyOptions, DeltaError, DeltaLimits, SignedDeltaManifest, apply_delta_file,
};

/// `1` or `true` turns delta updates off, like `--no-delta`.
pub const DISABLE_DELTA_ENV: &str = "GOAT2_UPDATE_DISABLE_DELTA";
/// The largest delta manifest a host reads.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// Whether [DISABLE_DELTA_ENV] turns delta updates off.
#[must_use]
pub fn delta_disabled_by_env() -> bool {
    std::env::var(DISABLE_DELTA_ENV).is_ok_and(|value| disables_delta(&value))
}

/// Whether `value` of [DISABLE_DELTA_ENV] means off (Desktop: deltasDisabled in deltaOta.ts).
pub(super) fn disables_delta(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true")
}

/// Whether a patch from `current` to `target` can exist: a release only patches forward from earlier
/// releases of its own channel. Builds without a channel (local ones) are not ruled out here.
fn may_have_delta(current: &str, target: &str) -> bool {
    let both_tagged = release_source::channel_of(current).is_some()
        && release_source::channel_of(target).is_some();
    current != target && (!both_tagged || release_source::can_replace_running_host(current, target))
}

/// What [rebuild_archive] needs to know about the release, whose SHA256SUMS already verified.
pub(super) struct DeltaRequest<'a> {
    pub prefix: &'a Path,
    /// The delta manifest beside SHA256SUMS.
    pub manifest_url: &'a url::Url,
    /// The running version, and the one being installed.
    pub current: &'a str,
    pub version: &'a str,
    /// `<os>-<arch>` and this machine's archive name.
    pub platform: &'a str,
    pub asset: &'a str,
    /// The archive digest the signed SHA256SUMS lists.
    pub signed_sha256: &'a str,
    pub keys: &'a [Vec<u8>],
    pub trust: &'a pq::Trust,
    pub min_serial: Option<u64>,
    pub policy: release_source::TargetPolicy,
}

fn failed(what: String) -> DeltaError {
    DeltaError::Io(io::Error::other(what))
}

/// Writes the release archive to `archive` (in a private folder) from the cached base and a signed
/// patch. False when the full archive has to be downloaded; an error stops the update.
pub(super) fn rebuild_archive(request: &DeltaRequest<'_>, archive: &Path) -> Result<bool, String> {
    if !may_have_delta(request.current, request.version) {
        return Ok(false);
    }
    let refuse = |why: String| {
        format!(
            "refusing the delta update: {why}. To update with the full signed archive instead, set {DISABLE_DELTA_ENV}=1 (goat2-host update also takes --no-delta)"
        )
    };
    let fall_back = |error: &DeltaError| {
        tracing::warn!(
            event = "update.delta_fallback",
            version = request.version,
            reason = %error,
            "update: the delta could not be used; downloading the full archive"
        );
    };
    let base = match delta_base::lookup(request.prefix, request.current, request.asset) {
        Ok(Some(base)) => base,
        Ok(None) => return Ok(false),
        Err(e) if e.should_fallback_to_full() => {
            fall_back(&e);
            return Ok(false);
        }
        Err(e) => return Err(refuse(e.to_string())),
    };
    let manifest_path = archive.with_file_name("delta-manifest.json");
    if !fetch_optional_small(
        request.manifest_url,
        &manifest_path,
        MAX_MANIFEST_BYTES,
        "delta manifest",
    )
    .map_err(|e| refuse(format!("the delta manifest could not be read ({e})")))?
    {
        tracing::info!(
            version = request.version,
            "update: this release publishes no delta manifest; downloading the full archive"
        );
        return Ok(false);
    }
    match apply_from_manifest(request, &base, &manifest_path, archive) {
        Ok(true) => Ok(true),
        Ok(false) => Ok(false),
        Err(e) if e.should_fallback_to_full() => {
            fall_back(&e);
            Ok(false)
        }
        Err(e) => Err(refuse(e.to_string())),
    }
}

fn apply_from_manifest(
    request: &DeltaRequest<'_>,
    base: &delta_base::DeltaBase,
    manifest_path: &Path,
    archive: &Path,
) -> Result<bool, DeltaError> {
    let bytes = read_regular_bounded(manifest_path, MAX_MANIFEST_BYTES, "delta manifest")
        .map_err(failed)?;
    let manifest: SignedDeltaManifest = serde_json::from_slice(&bytes).map_err(|e| {
        DeltaError::InvalidDescriptor(format!("the delta manifest is not valid: {e}"))
    })?;
    let plan = delta_manifest::evaluate_delta_update_plan(
        &manifest,
        request.keys,
        request.trust,
        &delta_manifest::DeltaPlanRequest {
            origin_url: request.manifest_url,
            current_version: request.current,
            installed_base_sha256: &base.sha256,
            expected_to_version: Some(request.version),
            expected_platform: Some(request.platform),
            min_serial: request.min_serial,
            now_unix_millis: None,
            target_policy: request.policy,
        },
    )?;
    let descriptor = match plan {
        delta_manifest::DeltaUpdatePlan::ApplyDelta { descriptor, .. } => descriptor,
        delta_manifest::DeltaUpdatePlan::FallbackToFull { reason } => {
            tracing::info!(reason, "update: downloading the full archive");
            return Ok(false);
        }
    };
    if descriptor.target_sha256 != request.signed_sha256 {
        return Err(DeltaError::TargetMismatch {
            expected_size: descriptor.target_size,
            actual_size: descriptor.target_size,
            expected_sha256: request.signed_sha256.to_owned(),
            actual_sha256: descriptor.target_sha256,
        });
    }
    let limits = DeltaLimits::default();
    if descriptor.patch_size > limits.max_patch_bytes
        || descriptor.target_size > limits.max_output_bytes
    {
        return Err(DeltaError::LimitExceeded(
            "the patch or its target is larger than a host accepts".into(),
        ));
    }
    let options = ApplyOptions::from_descriptor(&descriptor, limits)?;
    let url = validate_release_base_url(&descriptor.url).map_err(DeltaError::DisallowedUrl)?;
    let patch = archive.with_file_name("update.g2dt");
    let rebuilt = archive.with_file_name(format!("reconstructed-{}", request.asset));
    let result = fetch_hops(&url, &patch, descriptor.patch_size, true)
        .map_err(|e| match e {
            FetchError::Disallowed(why) => DeltaError::DisallowedUrl(why),
            FetchError::Failed(why) => failed(why),
        })
        .and_then(|_| apply_delta_file(&base.path, &patch, &rebuilt, &options))
        .and_then(|outcome| {
            fs::rename(&rebuilt, archive)?;
            Ok(outcome)
        });
    let _ = fs::remove_file(&patch);
    let outcome = result?;
    tracing::info!(
        event = "update.delta_applied",
        version = request.version,
        patch_bytes = outcome.patch_size,
        archive_bytes = outcome.target_size,
        "update: rebuilt the release archive from a delta"
    );
    Ok(true)
}
