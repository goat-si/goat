//! Answers of the artifact commands and tools that need no host: store refusals, write results and the kind
//! of a promoted file. Moved unchanged from goat2-host-core `core/commands/artifact_ui.rs`.

// Refusals are the MCP answer type (SurfaceResult), returned unboxed as across the MCP handlers.
#![allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type

use goat2_contracts::{ArtifactCapabilities, ArtifactErrorCode, ArtifactKind};
use goat2_host_store::artifacts::{ArtifactStoreError, WriteOutcome};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::artifacts::{ArtifactCreateArgs, ArtifactPromoteArgs};
use crate::api::{ErrorCode, SurfaceResult};

/// A store error as an MCP refusal: the store's stable code is the reason, its value-free detail the
/// message.
pub fn store_refusal(e: ArtifactStoreError) -> SurfaceResult {
    use ArtifactErrorCode as C;
    let (code, retryable) = match &e.code {
        C::InvalidRequest | C::PatchNotFound | C::PatchAmbiguous | C::TooLarge => {
            (ErrorCode::InvalidRequest, false)
        }
        C::NotFound => (ErrorCode::NotFound, false),
        C::VersionConflict | C::IdempotencyConflict => (ErrorCode::Conflict, false),
        C::ArtifactLimitExceeded
        | C::QuotaExceeded
        | C::PinnedVersionLimitExceeded
        | C::DiskSpaceLow => (ErrorCode::ResourceExhausted, false),
        C::Busy => (ErrorCode::Unavailable, true),
        C::Locked => (ErrorCode::Unavailable, false),
        _ => (ErrorCode::Internal, false),
    };
    refusal(code, e.code.as_str(), e.detail, retryable)
}

/// Runs a blocking store call off the async runtime.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SurfaceResult> + Send + 'static,
) -> Result<T, SurfaceResult> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| {
        Err(refusal(
            ErrorCode::Internal,
            "internal",
            "the artifact store call did not finish",
            true,
        ))
    })
}

/// SHA-256 over the promote call's own arguments (the ledger payload of `opKind` `promote`).
/// Non-default capabilities and purpose join the hash only when set, keeping older keys replayable.
pub fn promote_args_sha256(a: &ArtifactPromoteArgs) -> String {
    let mut canonical = json!([
        a.path,
        a.title,
        a.kind.as_ref().map(ArtifactKind::as_str),
        a.project_id,
    ]);
    let caps = a.capabilities.unwrap_or_default();
    if caps != ArtifactCapabilities::default()
        && let Some(list) = canonical.as_array_mut()
    {
        list.push(json!(["capabilities", caps]));
    }
    if let Some(purpose) = &a.purpose
        && let Some(list) = canonical.as_array_mut()
    {
        list.push(json!(["purpose", purpose.as_str()]));
    }
    hex(&Sha256::digest(canonical.to_string().as_bytes()))
}

/// SHA-256 over a path-based `artifact.create` call's own arguments (never the file bytes, so a
/// retry after a lost answer still replays even if the source file changed or was removed).
pub fn create_path_args_sha256(a: &ArtifactCreateArgs, path: &str) -> String {
    let mut canonical = json!([a.title, a.kind.as_str(), path, a.project_id]);
    let caps = a.capabilities.unwrap_or_default();
    if caps != ArtifactCapabilities::default()
        && let Some(list) = canonical.as_array_mut()
    {
        list.push(json!(["capabilities", caps]));
    }
    if let Some(purpose) = &a.purpose
        && let Some(list) = canonical.as_array_mut()
    {
        list.push(json!(["purpose", purpose.as_str()]));
    }
    hex(&Sha256::digest(canonical.to_string().as_bytes()))
}

/// SHA-256 over a path-based `artifact.update` call's own arguments (`artifactId`,
/// `expectedVersion`, `path`).
pub fn update_path_args_sha256(artifact_id: &str, expected_version: u32, path: &str) -> String {
    let canonical = json!([artifact_id, expected_version, path]);
    hex(&Sha256::digest(canonical.to_string().as_bytes()))
}

pub fn unreadable() -> SurfaceResult {
    refusal(
        ErrorCode::FailedPrecondition,
        "attachment_unreadable",
        "the file could not be read (or changed while it was read)",
        false,
    )
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn refusal(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

pub fn invalid(message: impl Into<String>) -> SurfaceResult {
    refusal(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub fn written(outcome: WriteOutcome) -> SurfaceResult {
    SurfaceResult::ok(json!({
        "artifact": outcome.artifact,
        "version": outcome.version,
        "replayed": outcome.replayed,
    }))
}

/// The kind a promoted file gets when the caller names none.
pub fn kind_for_file(name: &str) -> ArtifactKind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => ArtifactKind::Html,
        "md" | "markdown" => ArtifactKind::Markdown,
        "svg" => ArtifactKind::Svg,
        "mmd" | "mermaid" => ArtifactKind::Mermaid,
        _ => ArtifactKind::Code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_extension() {
        assert_eq!(kind_for_file("a.HTML"), ArtifactKind::Html);
        assert_eq!(kind_for_file("notes.md"), ArtifactKind::Markdown);
        assert_eq!(kind_for_file("d.mmd"), ArtifactKind::Mermaid);
        assert_eq!(kind_for_file("x.svg"), ArtifactKind::Svg);
        assert_eq!(kind_for_file("main.rs"), ArtifactKind::Code);
        assert_eq!(kind_for_file("Makefile"), ArtifactKind::Code);
    }
}
