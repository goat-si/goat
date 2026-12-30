//! The caller side of artifact.pull / artifact.push (lane AT PR 4): keyed pulls and pushes.

use super::*;
use crate::mcp::remote_dispatch::{
    PeerRpcAuth, PeerRpcClientExt, open_capable_peer_rpc, stamp_peer_rpc,
};

/// The peer for `host`, or why there is none (this machine; an outside MCP client).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn remote_target(host: &Host, caller: &Caller, target: &str) -> Result<String, SurfaceResult> {
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some() {
        return Err(err(
            ErrorCode::PermissionDenied,
            "thread_required",
            "artifacts move between GOAT threads; this MCP client has none",
            false,
        ));
    }
    match resolve_target_host(host, Some(target))? {
        Some(peer) => Ok(peer),
        None => Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host names this machine: its files are already here",
            false,
        )),
    }
}

/// A peer stream that serves artifacts, or `remote_outdated` before anything is sent.
async fn artifacts_client(host: &Host, peer_host: &str) -> Result<PeerRpcClient, SurfaceResult> {
    open_capable_peer_rpc(
        host,
        peer_host,
        |c| c.supports_artifacts,
        |name| format!("Update GOAT 2 on {name} to move artifacts with it; nothing was sent"),
    )
    .await
}

async fn check_in_keyed_transfer(
    host: &Host,
    caller: &Caller,
    op: &str,
    target_host: &str,
    client_request_id: Option<&str>,
    fingerprint: String,
) -> Result<(String, Option<SentLaunch>), SurfaceResult> {
    if !client_request_id.is_some_and(valid_id_token) {
        return Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        ));
    }
    let peer_host = remote_target(host, caller, target_host)?;
    let sent = SentLaunch::check_in(host, op, caller, client_request_id, fingerprint)?;
    verify_caller_active(host, caller).await?;
    Ok((peer_host, sent))
}

/// `artifact.pull` on the caller: the file into this thread's `artifacts/` folder.
pub async fn pull(host: &Host, caller: &Caller, args: ArtifactPullArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    let (peer_host, sent) = match check_in_keyed_transfer(
        host,
        caller,
        "pull",
        &args.host,
        args.client_request_id.as_deref(),
        fingerprint,
    )
    .await
    {
        Ok(checked) => checked,
        Err(answer) => return answer,
    };
    let result = pull_inner(host, caller, &peer_host, &args, sent.as_ref()).await;
    if let Some(sent) = &sent {
        sent.record(host, &result);
    }
    result
}

async fn pull_inner(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: &ArtifactPullArgs,
    sent: Option<&SentLaunch>,
) -> SurfaceResult {
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
    // The key is reserved on disk before anything moves (PR 4 review r1): a retry with other
    // arguments is refused, also after a failure or a lost answer.
    if let Some(sent) = sent
        && let Err(refused) = sent.reserve(host)
    {
        client.close_bounded().await;
        return refused;
    }
    protocol::pull_file(host, client, caller, args, |digest| {
        sent.and_then(|sent| sent.pin_digest(host, digest).err())
    })
    .await
}

/// `artifact.push` on the caller: an admitted file of this thread into a remote thread's
/// `artifacts/` folder.
pub async fn push(host: &Host, caller: &Caller, args: ArtifactPushArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    let (peer_host, sent) = match check_in_keyed_transfer(
        host,
        caller,
        "push",
        &args.host,
        args.client_request_id.as_deref(),
        fingerprint,
    )
    .await
    {
        Ok(checked) => checked,
        Err(answer) => return answer,
    };
    let result = push_inner(host, caller, &peer_host, &args, sent.as_ref()).await;
    if let Some(sent) = &sent {
        sent.record(host, &result);
    }
    result
}

async fn push_inner(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    args: &ArtifactPushArgs,
    sent: Option<&SentLaunch>,
) -> SurfaceResult {
    let admitted = match crate::mcp::agent_attachments::admit_in_thread(
        host,
        &caller.thread_id,
        &args.path,
        ARTIFACT_MAX_BYTES,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    if !valid_artifact_name(&admitted.name) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "the file's name cannot be an artifact name (hidden, or with separators); copy it under another name",
            false,
        );
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        );
    };
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
    if let Err(e) = stamp_peer_rpc(host, caller, &mut client, PeerRpcAuth::WriteUnmoded).await {
        return e;
    }
    // Reserved before anything moves, with the bytes this key sends (PR 4 review r1).
    if let Some(sent) = sent {
        if let Err(refused) = sent.reserve(host) {
            client.close_bounded().await;
            return refused;
        }
        if let Err(refused) = sent.pin_digest(host, &admitted.sha256) {
            client.close_bounded().await;
            return refused;
        }
    }
    protocol::push_file(
        host,
        client,
        caller,
        args,
        card.engine.runtime_mode.clone(),
        admitted,
    )
    .await
}
