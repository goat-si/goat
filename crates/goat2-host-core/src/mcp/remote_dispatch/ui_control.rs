//! UI thread control and asset reads on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;
use goat2_host_ports::mcp::remote_dispatch::thread_frames as frames;

pub(crate) async fn ui_thread_control(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
    from_phone: bool,
    device: Option<Box<goat2_host_peer::rpc::EnvelopeDevice>>,
) -> crate::api::CommandReply {
    let label = if machine.name.trim().is_empty() {
        &machine.node_id
    } else {
        &machine.name
    };
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|error| frames::connection_error(&frame, label, error))?;
    if client.peer_device_id != machine.node_id {
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    use goat2_host_peer::thread_commands::{ThreadCommandKind, clear_thread_command_machine};
    // That machine would take it for the person's own read and clear their phone.
    if let Some(done) =
        goat2_host_peer::thread_commands::skipped_read(&frame, |cap| client.supports(cap))
    {
        return Ok(done);
    }
    let reply = frames::ThreadReply::prepare(&client, label, &mut frame)?;
    // GOAT 1 #3148: read the caller's authority again before the bytes go and before the message goes.
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    // The person's files are this host's draft uploads: the thread's machine gets the bytes first, on
    // this stream, and the message names its own uploads (ui_thread_control.attachments/1).
    let uploads = match &mut frame {
        goat2_contracts::ClientFrame::SendInput {
            thread_id,
            attachments,
            ..
        } => attachments.as_mut().map(|list| (&*thread_id, list)),
        goat2_contracts::ClientFrame::RewindBranch {
            thread_id,
            attachments,
            ..
        } => Some((&*thread_id, attachments)),
        _ => None,
    };
    if let Some((thread_id, list)) = uploads.filter(|(_, list)| !list.is_empty()) {
        if !client.supports_ui_attachments {
            return Err(frames::outdated(&format!(
                "Update {label} to send attachments to its threads. Send the message without them, or update that machine first."
            )));
        }
        *list = Box::pin(crate::mcp::remote_attachments::forward(
            host,
            &mut client,
            machine,
            thread_id,
            std::mem::take(list),
        ))
        .await?;
        // The transfer had its own deadlines; the message gets a full one of its own.
        client.deadline =
            tokio::time::Instant::now() + host.inner.mesh.remote_dispatch().rpc_timeout();
    }
    let from_phone = from_phone
        && matches!(
            goat2_host_peer::thread_commands::thread_command_machine(&frame),
            Some((_, ThreadCommandKind::Workspace))
        );
    // A rewind may fork the provider session (up to 20 s) and restore files before it answers.
    if matches!(frame, goat2_contracts::ClientFrame::RewindBranch { .. }) {
        client.deadline = tokio::time::Instant::now()
            + host.inner.mesh.remote_dispatch().rpc_timeout() * FILE_RESTORE_DEADLINES;
    }
    clear_thread_command_machine(&mut frame);
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let retry_hint = frames::retry_hint(&frame);
    let (response, _, _) = send_peer_rpc(
        client,
        PeerRpcBody::UiThreadControl {
            frame,
            from_phone,
            device,
        },
    )
    .await
    .map_err(|error| frames::send_error(error, retry_hint))?;
    reply.decode(machine, response)
}

/// A person's asset URL (`create_asset_url` / `workspace_asset_url` with `machine`) for a thread on
/// another machine (H3, [goat2_host_peer::peer::MESH_CAP_UI_ASSETS]): that machine mints its own URL
/// with its own checks (`ui_asset_open`), and this host answers a URL of its own that serves the
/// owner's bytes over the direct peer link ([PeerAssetReader]). The owner's token stays here.
pub(crate) async fn ui_asset_url(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> crate::api::CommandReply {
    let label = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.trim().to_owned()
    };
    let client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
        .await
        .map_err(frames::asset_connection_error)?;
    if client.peer_device_id != machine.node_id {
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    frames::prepare_asset(&client, &label, &mut frame)?;
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::UiAssetOpen { frame })
        .await
        .map_err(|_| {
            let mut error = crate::api::command_error(
                crate::api::Reason::NotAvailable,
                format!("{label} did not answer; try again"),
            );
            error.retryable = true;
            error
        })?;
    let owner = frames::decode_asset_url(response)?;
    let url = host
        .inner
        .files
        .assets()
        .mint_remote(&machine.node_id, &owner)
        .map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                "the asset could not be prepared",
            )
        })?;
    Ok(crate::api::CommandValue {
        asset_url: Some(Box::new(url)),
        ..Default::default()
    })
}

/// The owner side of `ui_asset_open`: this host's own URL for one of its threads' files, with the
/// checks a local request gets (the thread must be here; a workspace file must resolve inside that
/// thread's workspace).
pub(super) async fn ui_asset_open(
    host: &Host,
    frame: goat2_contracts::ClientFrame,
) -> Result<goat2_contracts::mcp_app::AssetUrl, goat2_contracts::CommandError> {
    match frame {
        goat2_contracts::ClientFrame::CreateAssetUrl { .. } => WsHost::command(host, frame)
            .await?
            .asset_url
            .map(|url| *url)
            .ok_or_else(|| crate::api::command_error(crate::api::Reason::Internal, "no asset URL")),
        goat2_contracts::ClientFrame::WorkspaceAssetUrl {
            thread_id: Some(thread_id),
            cwd,
            relative_path,
            ..
        } => {
            crate::ws::remote_panel::mint_peer_workspace_asset(
                host,
                &thread_id,
                cwd.as_str(),
                relative_path,
            )
            .await
        }
        _ => Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "unsupported asset URL request",
        )),
    }
}

/// The owner side of `ui_asset_read`: at most [goat2_host_peer::rpc::REMOTE_ASSET_CHUNK_BYTES] of
/// one of this host's own asset URLs.
pub(super) async fn ui_asset_read(
    host: &Host,
    req_id: String,
    token: String,
    offset: u64,
    len: u32,
) -> PeerRpcResponse {
    use base64::Engine as _;
    let assets = host.inner.files.assets().clone();
    let read = tokio::task::spawn_blocking(move || assets.read_chunk(&token, offset, len)).await;
    match read {
        Ok(Ok(chunk)) => {
            let value = goat2_host_peer::rpc::UiAssetChunk {
                data: base64::engine::general_purpose::STANDARD.encode(&chunk.bytes),
                total: chunk.total,
                content_type: chunk.content_type,
                etag: chunk.etag,
            };
            PeerRpcResponse::ok(req_id, serde_json::to_value(value).unwrap_or_default())
        }
        Ok(Err(crate::assets::AssetError::Busy)) => PeerRpcResponse::err(
            req_id,
            ErrorCode::ResourceExhausted,
            "busy",
            "Too many file reads at once; try again",
            true,
        ),
        Ok(Err(crate::assets::AssetError::TooLarge)) => PeerRpcResponse::err(
            req_id,
            ErrorCode::FailedPrecondition,
            "too_large",
            "This file is too large to preview",
            false,
        ),
        Ok(Err(crate::assets::AssetError::Unsatisfiable(_))) => PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "range_not_satisfiable",
            "The range is past the end of the file",
            false,
        ),
        _ => PeerRpcResponse::err(
            req_id,
            ErrorCode::NotFound,
            "asset_not_found",
            "This file is no longer available",
            false,
        ),
    }
}

/// Reads the bytes of an asset another machine minted ([ui_asset_url]) over one direct peer stream
/// per response (the asset service's [crate::assets::remote::RemoteAssetReader]).
pub(crate) struct PeerAssetReader {
    pub(crate) svc: Arc<RemoteDispatchService>,
}

pub(super) struct PeerAssetSession {
    client: PeerRpcClient,
    svc: Arc<RemoteDispatchService>,
}

impl crate::assets::remote::RemoteAssetReader for PeerAssetReader {
    fn open(
        &self,
        node_id: String,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<Box<dyn crate::assets::remote::RemoteAssetSession>, crate::assets::AssetError>,
    > {
        let svc = self.svc.clone();
        Box::pin(async move {
            let client = open_and_handshake_peer_rpc(&svc, &node_id)
                .await
                .map_err(|_| crate::assets::AssetError::Remote)?;
            if client.peer_device_id != node_id || !client.supports_ui_assets {
                return Err(crate::assets::AssetError::Remote);
            }
            Ok(Box::new(PeerAssetSession { client, svc })
                as Box<dyn crate::assets::remote::RemoteAssetSession>)
        })
    }
}

impl crate::assets::remote::RemoteAssetSession for PeerAssetSession {
    fn read(
        &mut self,
        owner_token: String,
        offset: u64,
        len: u32,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<crate::assets::remote::RemoteAssetChunk, crate::assets::AssetError>,
    > {
        Box::pin(async move {
            use crate::assets::AssetError;
            use base64::Engine as _;
            let deadline = tokio::time::Instant::now() + self.svc.rpc_timeout();
            let body = PeerRpcBody::UiAssetRead {
                token: owner_token,
                offset,
                len,
            };
            let response = rpc_round_trip(&mut self.client, body, deadline)
                .await
                .map_err(|_| AssetError::Remote)?;
            if !response.ok {
                return Err(match response.error.as_ref().map(|e| e.reason.as_str()) {
                    Some("asset_not_found") => AssetError::NotFound,
                    Some("too_large") => AssetError::TooLarge,
                    Some("busy") => AssetError::Busy,
                    _ => AssetError::Remote,
                });
            }
            let chunk: goat2_host_peer::rpc::UiAssetChunk =
                serde_json::from_value(response.value.unwrap_or(Value::Null))
                    .map_err(|_| AssetError::Remote)?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(chunk.data)
                .map_err(|_| AssetError::Remote)?;
            if bytes.len() > len as usize {
                return Err(AssetError::Remote);
            }
            Ok(crate::assets::remote::RemoteAssetChunk {
                bytes,
                total: chunk.total,
                content_type: chunk.content_type,
                etag: chunk.etag,
            })
        })
    }
}
