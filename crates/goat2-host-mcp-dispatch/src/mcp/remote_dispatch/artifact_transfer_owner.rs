//! The owner side of artifact.pull / artifact.push (lane AT PR 4): read and put sessions.

use super::protocol::PutReceipt;
use super::*;

/// `ArtifactOpen`: `path` admitted inside `thread_id`'s boundary for a caller that may read that
/// thread (its launcher, or any caller of a full peer), hashed from the opened handle, which the
/// session keeps.
pub(crate) async fn owner_open(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    thread_id: ThreadId,
    path: String,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let card = match authorize_peer_thread(host, peer, &caller_thread_id, &thread_id) {
        Ok(card) => card,
        Err(e) => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
                return *e;
            }
            match host.store().card(&thread_id) {
                Some(card) => card,
                None => {
                    return err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "remote thread not found",
                        false,
                    );
                }
            }
        }
    };
    let admitted = match crate::mcp::agent_attachments::admit_in_thread(
        host,
        &card.id,
        &path,
        ARTIFACT_MAX_BYTES,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let sessions = host.mesh_state().remote_dispatch().artifact_sessions();
    match sessions.open_read(&peer.node_id, admitted.file, admitted.size_bytes) {
        Some(session) => ok(ArtifactOpened {
            session,
            name: admitted.name,
            size_bytes: admitted.size_bytes,
            sha256: admitted.sha256,
        }),
        None => busy(),
    }
}

/// `ArtifactRead`: bytes from the session's pinned handle (never the path again).
pub(crate) async fn owner_read(
    host: &Host,
    peer: &Peer,
    session: String,
    offset: u64,
    len: u32,
) -> SurfaceResult {
    host.mesh_state()
        .remote_dispatch()
        .artifact_sessions()
        .read_chunk(&peer.node_id, session, offset, len)
        .await
}

/// `ArtifactPutBegin`: a part file in `thread_id`'s `artifacts/` folder for a caller that may
/// write that thread (as `SendThread` authorizes).
#[allow(clippy::too_many_arguments)] // reason: one wire op's fields, as the other peer handlers
pub(crate) async fn owner_put_begin(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    thread_id: ThreadId,
    name: String,
    size_bytes: u64,
    sha256: String,
    key: String,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let (card, _, _) = match remote_write_target(
        host,
        peer,
        &caller_thread_id,
        Some(caller_runtime_mode),
        &thread_id,
        access,
    ) {
        Ok(target) => target,
        Err(e) => return *e,
    };
    let dispatch = host.mesh_state().remote_dispatch();
    let request = protocol::IncomingPut {
        thread: card.id.clone(),
        caller_thread_id,
        name,
        size_bytes,
        sha256,
        key,
    };
    dispatch
        .artifact_sessions()
        .begin_put(
            &peer.node_id,
            &host.options().data_dir,
            request,
            |receipt_key| {
                dispatch
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .persisted
                    .artifact_puts
                    .get(receipt_key)
                    .cloned()
            },
            || ensure_put_reaper(host),
        )
        .await
}

/// Records a published push for its key (a write failure is logged: the file is published, and a
/// retry without the record finds the same bytes under the name).
fn record_put(host: &Host, key: &str, sha256: &str, path: &str) {
    let mut state = host
        .mesh_state()
        .remote_dispatch()
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    state.persisted.artifact_puts.insert(
        key.to_owned(),
        PutReceipt {
            sha256: sha256.to_owned(),
            path: path.to_owned(),
        },
    );
    if let Err(error) = host
        .mesh_state()
        .remote_dispatch()
        .persist_checked(&state.persisted)
    {
        tracing::warn!(%error, "artifact push receipt not recorded");
    }
}

/// Starts the task that ends idle put sessions, unless it runs: an abandoned push's part never
/// outlives its idle time while the host runs (PR 4 review r1). It holds the host weakly.
fn ensure_put_reaper(host: &Host) {
    use std::sync::atomic::Ordering::SeqCst;
    if host
        .mesh_state()
        .remote_dispatch()
        .artifact_sessions()
        .reaper
        .swap(true, SeqCst)
    {
        return;
    }
    let weak = host.downgrade();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(PUT_IDLE / 2).await;
            let Some(host) = weak.upgrade() else {
                return;
            };
            let sessions = host.mesh_state().remote_dispatch().artifact_sessions();
            if sessions.reap_puts() > 0 {
                continue;
            }
            sessions.reaper.store(false, SeqCst);
            // A put opened since: keep reaping unless another task took over.
            let open = sessions.has_open_puts();
            if !open || sessions.reaper.swap(true, SeqCst) {
                return;
            }
        }
    });
}

/// `ArtifactPutChunk`: the next bytes, in order, never past the declared size; the last one checks
/// the digest and publishes. Any refusal ends the session (its part is removed).
pub(crate) async fn owner_put_chunk(
    host: &Host,
    peer: &Peer,
    id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    let sessions = host.mesh_state().remote_dispatch().artifact_sessions();
    sessions
        .put_chunk(
            &peer.node_id,
            id,
            offset,
            data,
            last,
            |key, sha256, path| {
                record_put(host, key, sha256, path);
            },
        )
        .await
}
