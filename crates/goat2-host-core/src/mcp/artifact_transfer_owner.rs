//! The owner side of artifact.pull / artifact.push (lane AT PR 4): read and put sessions.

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
            match host.inner.store.card(&thread_id) {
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
    let sessions = &host.inner.mesh.remote_dispatch().artifacts;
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
    let Some((file, size)) = host
        .inner
        .mesh
        .remote_dispatch()
        .artifacts
        .read_handle(&peer.node_id, &session)
    else {
        return session_gone();
    };
    if offset > size || len == 0 {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "offset or length out of range",
            false,
        );
    }
    let len = u64::from(len.min(ARTIFACT_CHUNK_BYTES)).min(size - offset) as usize;
    match tokio::task::spawn_blocking(move || read_at(&file, offset, len)).await {
        Ok(Ok(bytes)) => {
            // The last bytes went out: the session ends so a peer's next pulls never wait on it.
            if offset + bytes.len() as u64 >= size {
                host.inner
                    .mesh
                    .remote_dispatch()
                    .artifacts
                    .end_read(&session);
            }
            ok(ArtifactBytes {
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
        }
        _ => err(
            ErrorCode::Unavailable,
            "unreadable",
            "the file could not be read",
            true,
        ),
    }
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
    if !valid_artifact_name(&name) || !valid_sha(&sha256) || !valid_id_token(&key) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid artifact name, digest or key",
            false,
        );
    }
    if size_bytes == 0 || size_bytes > ARTIFACT_MAX_BYTES {
        return err(
            ErrorCode::InvalidRequest,
            "artifact_too_large",
            "an artifact holds 1 byte to 1 GiB",
            false,
        );
    }
    // A key that already published here answers that file again; other bytes under it are refused
    // (PR 4 review r2: the owner's own record, never a guess from the names in the folder).
    let receipt_key = format!("{}:{}:{key}", peer.node_id, caller_thread_id);
    let published = host
        .inner
        .mesh
        .remote_dispatch()
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .persisted
        .artifact_puts
        .get(&receipt_key)
        .cloned();
    if let Some(receipt) = published {
        if receipt.sha256 != sha256 {
            return err(
                ErrorCode::Conflict,
                "idempotency_conflict",
                "this clientRequestId already pushed other bytes here; use a new clientRequestId",
                false,
            );
        }
        return ok(ArtifactPutStarted {
            session: None,
            path: Some(receipt.path),
        });
    }
    let data_dir = host.inner.opts.data_dir.clone();
    let thread = card.id.clone();
    let made = tokio::task::spawn_blocking(move || {
        let folder = Folder::artifacts(&data_dir, &thread)?;
        folder.sweep(PUT_PART_PREFIX, "", PUT_PART_MAX_AGE);
        if !room_for(&folder.path, size_bytes) {
            return Ok(None);
        }
        let part = format!("{PUT_PART_PREFIX}{}", new_id("p"));
        let file = folder.create_new(&part)?;
        Ok::<_, io::Error>(Some((folder, part, file)))
    })
    .await;
    let (folder, part, file) = match made {
        Ok(Ok(Some(made))) => made,
        Ok(Ok(None)) => return disk_full(),
        Ok(Err(e)) => return storage(e),
        Err(e) => return storage(e),
    };
    let session = PutSession {
        folder,
        part,
        file,
        name,
        size: size_bytes,
        sha256,
        received: 0,
        published: false,
        receipt_key,
    };
    match host
        .inner
        .mesh
        .remote_dispatch()
        .artifacts
        .open_put(&peer.node_id, session)
    {
        Some(session) => {
            ensure_put_reaper(host);
            ok(ArtifactPutStarted {
                session: Some(session),
                path: None,
            })
        }
        None => busy(),
    }
}

/// What a published push left on the owner, kept for its key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PutReceipt {
    pub sha256: String,
    pub path: String,
}

/// Records a published push for its key (a write failure is logged: the file is published, and a
/// retry without the record finds the same bytes under the name).
fn record_put(host: &Host, key: &str, sha256: &str, path: &str) {
    let mut state = host
        .inner
        .mesh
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
        .inner
        .mesh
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
        .inner
        .mesh
        .remote_dispatch()
        .artifacts
        .reaper
        .swap(true, SeqCst)
    {
        return;
    }
    let weak = Arc::downgrade(&host.inner);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(PUT_IDLE / 2).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let sessions = &inner.mesh.remote_dispatch().artifacts;
            if sessions.reap_puts() > 0 {
                continue;
            }
            sessions.reaper.store(false, SeqCst);
            // A put opened since: keep reaping unless another task took over.
            let open = !sessions
                .puts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty();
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
    let sessions = &host.inner.mesh.remote_dispatch().artifacts;
    let Some(session) = sessions.put(&peer.node_id, &id) else {
        return session_gone();
    };
    let mut s = session.lock().await;
    let refuse = |answer: SurfaceResult| {
        sessions.end_put(&id);
        answer
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) else {
        return refuse(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid chunk data",
            false,
        ));
    };
    if offset != s.received
        || bytes.len() > ARTIFACT_CHUNK_BYTES as usize
        || s.received + bytes.len() as u64 > s.size
    {
        return refuse(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "chunk out of order or past the size",
            false,
        ));
    }
    if let Err(e) = s.file.write_all(&bytes) {
        return refuse(storage(e));
    }
    s.received += bytes.len() as u64;
    if !last {
        return ok(ArtifactPutProgress {
            received: s.received,
            path: None,
            sha256: None,
        });
    }
    if s.received != s.size {
        return refuse(changed());
    }
    // The digest is of the part itself, read through this session's own handle, and the file
    // published is that same file (PR 4 review r1).
    let (file, folder) = match (s.file.try_clone(), s.folder.try_clone()) {
        (Ok(file), Ok(folder)) => (file, folder),
        (Err(e), _) | (_, Err(e)) => return refuse(storage(e)),
    };
    let (part, name, sha256, size) = (s.part.clone(), s.name.clone(), s.sha256.clone(), s.size);
    let published = tokio::task::spawn_blocking(move || {
        file.sync_all()?;
        if handle_digest(&file, size)?.as_deref() != Some(sha256.as_str()) {
            return Ok(None);
        }
        folder.publish(&file, &part, &name, &sha256).map(Some)
    })
    .await
    .unwrap_or_else(|e| Err(io::Error::other(e.to_string())));
    match published {
        Ok(Some(name)) => {
            s.published = true;
            let path = s.folder.display(&name);
            record_put(host, &s.receipt_key, &s.sha256, &path);
            let answer = ArtifactPutProgress {
                received: s.received,
                path: Some(path),
                sha256: Some(s.sha256.clone()),
            };
            drop(s);
            sessions.end_put(&id);
            ok(answer)
        }
        Ok(None) => refuse(changed()),
        Err(e) => refuse(storage(e)),
    }
}
