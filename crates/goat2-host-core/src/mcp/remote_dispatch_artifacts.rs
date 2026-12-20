//! Durable artifacts another machine owns (GOAT Artifacts P1-C slice C3,
//! `docs/design/artifacts-p1c.md` section 5), on the direct peer link of [super::ui_asset_url]: the
//! owner answers `ui_artifact_read` chunks of one version with its SHA-256, and this host serves a
//! frame only after the whole text matched it. Pen 2 carries the stream end to end encrypted
//! (Noise IK to the owner's pinned static key; a relay sees ciphertext only), the hello must name
//! the machine asked for, and the owner answers only peers it allows to control its threads. Any
//! failure refuses the render: there is no cached copy and no other path.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_contracts::{ArtifactId, ArtifactRenderShell, MachineRef};
use goat2_host_assets::artifact_render::remote::{
    ArtifactChunkSource, FetchError, RemoteArtifactChunk, fetch_verified,
};
use goat2_host_assets::artifact_render::{ArtifactRenderService, OwnerSession, shell_ancestor};
use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcResponse, REMOTE_ASSET_CHUNK_BYTES};
use serde_json::Value;

use super::{ErrorCode, PeerRpcClient, RemoteDispatchService, open_and_handshake_peer_rpc};
use crate::core::Host;

fn command_error(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> goat2_contracts::CommandError {
    goat2_contracts::CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable,
        details: None,
    }
}

/// `artifact_render_open` with `machine`: read, verify, then mint a frame of this host's own.
pub(crate) async fn artifact_render_remote(
    host: &Host,
    svc: &Arc<ArtifactRenderService>,
    owner: OwnerSession,
    machine: &MachineRef,
    artifact_id: ArtifactId,
    version: Option<u32>,
    shell: ArtifactRenderShell,
) -> crate::api::CommandReply {
    // The shell is checked before anything is dialed.
    shell_ancestor(&shell, svc.allow_dev_origins()).map_err(crate::artifacts::render_error)?;
    let label = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.trim().to_owned()
    };
    let unreachable = || {
        command_error(
            ErrorCode::Unavailable,
            "not_available",
            format!("{label} could not be reached over Pen 2; try again"),
            true,
        )
    };
    let client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
        .await
        .map_err(|_| unreachable())?;
    if client.peer_device_id != machine.node_id {
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !client.supports_ui_artifacts {
        return Err(command_error(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!("Update GOAT 2 on {label} to show its artifacts here"),
            false,
        ));
    }
    let mut source = PeerArtifactSource {
        client,
        svc: host.inner.mesh.remote_dispatch().clone(),
    };
    let verified = fetch_verified(&mut source, &artifact_id, version)
        .await
        .map_err(|error| match error {
            FetchError::Unavailable => unreachable(),
            FetchError::Refused => command_error(
                ErrorCode::PermissionDenied,
                "not_allowed",
                format!("{label} does not share its artifacts with this machine"),
                false,
            ),
            FetchError::NotFound => command_error(
                ErrorCode::NotFound,
                "artifact_not_found",
                "This artifact or version is no longer available",
                false,
            ),
            FetchError::Integrity => command_error(
                ErrorCode::FailedPrecondition,
                "integrity_failed",
                format!("The artifact from {label} failed its integrity check"),
                false,
            ),
        })?;
    let render = svc
        .open_verified(owner, &shell, verified)
        .map_err(crate::artifacts::render_error)?;
    Ok(goat2_contracts::CommandValue {
        artifact_render: Some(Box::new(render)),
        ..Default::default()
    })
}

/// Chunks over one open peer stream to the owner.
struct PeerArtifactSource {
    client: PeerRpcClient,
    svc: Arc<RemoteDispatchService>,
}

impl ArtifactChunkSource for PeerArtifactSource {
    fn read(
        &mut self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
        offset: u64,
        len: u32,
    ) -> BoxFuture<'_, Result<RemoteArtifactChunk, FetchError>> {
        let artifact_id = artifact_id.clone();
        Box::pin(async move {
            use base64::Engine as _;
            let deadline = tokio::time::Instant::now() + self.svc.rpc_timeout();
            let body = PeerRpcBody::UiArtifactRead {
                artifact_id,
                version,
                offset,
                len,
            };
            let response = super::rpc_round_trip(&mut self.client, body, deadline)
                .await
                .map_err(|_| FetchError::Unavailable)?;
            if !response.ok {
                return Err(match response.error.as_ref() {
                    Some(e) if e.reason == "artifact_not_found" => FetchError::NotFound,
                    // The owner's access check or its peer router refused this machine, or the
                    // owner keeps no artifacts.
                    Some(e)
                        if e.code == ErrorCode::PermissionDenied
                            || e.reason == "artifacts_disabled" =>
                    {
                        FetchError::Refused
                    }
                    _ => FetchError::Unavailable,
                });
            }
            let chunk: goat2_host_peer::rpc::UiArtifactChunk =
                serde_json::from_value(response.value.unwrap_or(Value::Null))
                    .map_err(|_| FetchError::Integrity)?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(chunk.data)
                .map_err(|_| FetchError::Integrity)?;
            if bytes.len() > len as usize {
                return Err(FetchError::Integrity);
            }
            Ok(RemoteArtifactChunk {
                bytes,
                total: chunk.total,
                version: chunk.version,
                version_id: chunk.version_id,
                content_sha256: chunk.content_sha256,
                kind: chunk.kind,
            })
        })
    }
}

/// The owner side of `ui_artifact_read`: at most [REMOTE_ASSET_CHUNK_BYTES] of one version of this
/// host's own store, with what the whole version is.
pub(super) async fn ui_artifact_read(
    host: &Host,
    req_id: String,
    artifact_id: ArtifactId,
    version: Option<u32>,
    offset: u64,
    len: u32,
) -> PeerRpcResponse {
    use base64::Engine as _;
    let Some(store) = host.artifact_store().cloned() else {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::Unavailable,
            "artifacts_disabled",
            "Artifacts are not turned on on this machine",
            false,
        );
    };
    let read = tokio::task::spawn_blocking(move || store.read(&artifact_id, version)).await;
    let content = match read {
        Ok(Ok(content)) => content,
        Ok(Err(e)) if e.code == goat2_contracts::ArtifactErrorCode::NotFound => {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::NotFound,
                "artifact_not_found",
                "This artifact or version is no longer available",
                false,
            );
        }
        Ok(Err(e)) if e.code == goat2_contracts::ArtifactErrorCode::Busy => {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::ResourceExhausted,
                "busy",
                "Too many artifact reads at once; try again",
                true,
            );
        }
        _ => {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::Internal,
                "internal",
                "The artifact could not be read",
                false,
            );
        }
    };
    let bytes = content.text.as_bytes();
    let total = bytes.len() as u64;
    if offset > total {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "range_not_satisfiable",
            "The range is past the end of the artifact",
            false,
        );
    }
    let start = offset as usize;
    let end = start
        .saturating_add(len.min(REMOTE_ASSET_CHUNK_BYTES) as usize)
        .min(bytes.len());
    let value = goat2_host_peer::rpc::UiArtifactChunk {
        data: base64::engine::general_purpose::STANDARD.encode(&bytes[start..end]),
        total,
        version: content.version.version,
        version_id: content.version.version_id,
        content_sha256: content.version.content_sha256,
        kind: content.artifact.kind,
    };
    PeerRpcResponse::ok(req_id, serde_json::to_value(value).unwrap_or_default())
}
