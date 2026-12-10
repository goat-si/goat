//! The caller side of artifact.pull / artifact.push (lane AT PR 4): keyed pulls and pushes.

use super::*;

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
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await?;
    if !client.supports_artifacts {
        let name = client.peer_name.clone();
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!("Update GOAT 2 on {name} to move artifacts with it; nothing was sent"),
            false,
        ));
    }
    Ok(client)
}

/// One request on `client` with a fresh deadline; the owner's refusal as this call's answer.
async fn call(
    host: &Host,
    client: &mut PeerRpcClient,
    body: PeerRpcBody,
) -> Result<Value, SurfaceResult> {
    let deadline = tokio::time::Instant::now() + host.inner.mesh.remote_dispatch().rpc_timeout();
    let resp = rpc_round_trip(client, body, deadline).await?;
    if !resp.ok {
        return Err(resp.into_surface());
    }
    Ok(resp.value.unwrap_or(Value::Null))
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, SurfaceResult> {
    serde_json::from_value(value).map_err(|_| {
        err(
            ErrorCode::Internal,
            "internal",
            "the other machine answered something else",
            false,
        )
    })
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn require_key(key: Option<&str>) -> Result<(), SurfaceResult> {
    if key.is_some_and(valid_id_token) {
        Ok(())
    } else {
        Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required",
            false,
        ))
    }
}

/// `artifact.pull` on the caller: the file into this thread's `artifacts/` folder.
pub(crate) async fn pull(host: &Host, caller: &Caller, args: ArtifactPullArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    if let Err(e) = require_key(args.client_request_id.as_deref()) {
        return e;
    }
    let peer_host = match remote_target(host, caller, &args.host) {
        Ok(peer) => peer,
        Err(e) => return e,
    };
    let sent = match SentLaunch::check_in(
        host,
        "pull",
        caller,
        args.client_request_id.as_deref(),
        fingerprint,
    ) {
        Ok(sent) => sent,
        Err(answer) => return answer,
    };
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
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
        return refused;
    }
    let opened: ArtifactOpened = match call(
        host,
        &mut client,
        PeerRpcBody::ArtifactOpen {
            caller_thread_id: caller.thread_id.clone(),
            thread_id: args.thread_id.clone(),
            path: args.path.clone(),
        },
    )
    .await
    .and_then(decode)
    {
        Ok(opened) => opened,
        Err(e) => return e,
    };
    if !valid_sha(&opened.sha256)
        || opened.size_bytes == 0
        || opened.size_bytes > ARTIFACT_MAX_BYTES
    {
        return err(
            ErrorCode::Internal,
            "internal",
            "the other machine answered an invalid artifact",
            false,
        );
    }
    let name = if valid_artifact_name(&opened.name) {
        opened.name.clone()
    } else {
        "artifact".to_owned()
    };
    // The key's bytes: a retry of it whose file there now holds other bytes is refused.
    if let Some(sent) = sent
        && let Err(refused) = sent.pin_digest(host, &opened.sha256)
    {
        return refused;
    }
    // One pull writes a digest's part at a time.
    let _part_guard = match crate::mcp::agent_attachments::guard(
        host,
        &format!("pull-part:{}:{}", caller.thread_id, opened.sha256),
    ) {
        Ok(guard) => guard,
        Err(busy) => return busy,
    };
    // The caller's folder and its part: resumed when an earlier pull of these bytes stopped.
    let data_dir = host.inner.opts.data_dir.clone();
    let thread = caller.thread_id.clone();
    let part = format!(".{}.part", opened.sha256);
    let size = opened.size_bytes;
    let prepared = {
        let part = part.clone();
        tokio::task::spawn_blocking(move || {
            let folder = Folder::artifacts(&data_dir, &thread)?;
            folder.sweep(".", ".part", PULL_PART_MAX_AGE);
            let (mut file, have) = match folder.open_rw(&part) {
                Ok(file) => {
                    let have = file.metadata()?.len();
                    (file, have)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (folder.create_new(&part)?, 0),
                Err(e) => return Err(e),
            };
            let have = if have > size {
                file.set_len(0)?;
                0
            } else {
                have
            };
            if !room_for(&folder.path, size - have) {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(have))?;
            Ok::<_, io::Error>(Some((folder, file, have)))
        })
        .await
    };
    let (folder, mut file, mut offset) = match prepared {
        Ok(Ok(Some(prepared))) => prepared,
        Ok(Ok(None)) => return disk_full(),
        Ok(Err(e)) => return storage(e),
        Err(e) => return storage(e),
    };
    // A part already whole reads its last byte, so the owner ends the session it opened for this
    // pull (PR 4 review r2); the digest check below decides.
    if offset == size
        && let Err(e) = call(
            host,
            &mut client,
            PeerRpcBody::ArtifactRead {
                session: opened.session.clone(),
                offset: size - 1,
                len: 1,
            },
        )
        .await
    {
        return e;
    }
    while offset < size {
        let len = u64::from(ARTIFACT_CHUNK_BYTES).min(size - offset) as u32;
        let bytes: ArtifactBytes = match call(
            host,
            &mut client,
            PeerRpcBody::ArtifactRead {
                session: opened.session.clone(),
                offset,
                len,
            },
        )
        .await
        .and_then(decode)
        {
            Ok(bytes) => bytes,
            Err(e) => return e,
        };
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(bytes.data.as_bytes())
        else {
            return err(
                ErrorCode::Internal,
                "internal",
                "the other machine sent invalid bytes",
                true,
            );
        };
        if data.is_empty() || data.len() > len as usize {
            return changed();
        }
        if let Err(e) = file.write_all(&data) {
            return storage(e);
        }
        offset += data.len() as u64;
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    let sha = opened.sha256.clone();
    let published = tokio::task::spawn_blocking(move || {
        // Hashed through this pull's own handle, and that very file is what is published.
        file.sync_all()?;
        if handle_digest(&file, size)?.as_deref() != Some(sha.as_str()) {
            folder.remove(&part);
            return Ok(None);
        }
        let name = folder.publish(&file, &part, &name, &sha)?;
        Ok::<_, io::Error>(Some((folder.display(&name), name)))
    })
    .await;
    match published {
        Ok(Ok(Some((path, name)))) => SurfaceResult::ok(json!({
            "path": path,
            "name": name,
            "sizeBytes": size,
            "sha256": opened.sha256,
            "host": args.host,
            "threadId": args.thread_id,
        })),
        Ok(Ok(None)) => changed(),
        Ok(Err(e)) => storage(e),
        Err(e) => storage(e),
    }
}

/// `artifact.push` on the caller: an admitted file of this thread into a remote thread's
/// `artifacts/` folder.
pub(crate) async fn push(host: &Host, caller: &Caller, args: ArtifactPushArgs) -> SurfaceResult {
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        args_fingerprint(&unkeyed)
    };
    if let Err(e) = require_key(args.client_request_id.as_deref()) {
        return e;
    }
    let peer_host = match remote_target(host, caller, &args.host) {
        Ok(peer) => peer,
        Err(e) => return e,
    };
    let sent = match SentLaunch::check_in(
        host,
        "push",
        caller,
        args.client_request_id.as_deref(),
        fingerprint,
    ) {
        Ok(sent) => sent,
        Err(answer) => return answer,
    };
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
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
    let Some(card) = host.inner.store.card(&caller.thread_id) else {
        return err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        );
    };
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return e,
    };
    let mut client = match artifacts_client(host, peer_host).await {
        Ok(client) => client,
        Err(e) => return e,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    // Reserved before anything moves, with the bytes this key sends (PR 4 review r1).
    if let Some(sent) = sent {
        if let Err(refused) = sent.reserve(host) {
            return refused;
        }
        if let Err(refused) = sent.pin_digest(host, &admitted.sha256) {
            return refused;
        }
    }
    let started: ArtifactPutStarted = match call(
        host,
        &mut client,
        PeerRpcBody::ArtifactPutBegin {
            caller_thread_id: caller.thread_id.clone(),
            caller_runtime_mode: card.engine.runtime_mode.clone(),
            thread_id: args.thread_id.clone(),
            name: admitted.name.clone(),
            size_bytes: admitted.size_bytes,
            sha256: admitted.sha256.clone(),
            key: args.client_request_id.clone().unwrap_or_default(),
        },
    )
    .await
    .and_then(decode)
    {
        Ok(started) => started,
        Err(e) => return e,
    };
    let size = admitted.size_bytes;
    let session = match (started.session, started.path) {
        // The owner published these bytes for this key already (a retry after a lost answer).
        (_, Some(path)) => {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return pushed(args, &admitted.name, &admitted.sha256, size, path);
        }
        (Some(session), None) => session,
        (None, None) => {
            return err(
                ErrorCode::Internal,
                "internal",
                "the other machine answered something else",
                false,
            );
        }
    };
    let file = Arc::new(admitted.file);
    let mut offset = 0u64;
    let mut done: Option<ArtifactPutProgress> = None;
    while offset < size {
        let len = u64::from(ARTIFACT_CHUNK_BYTES).min(size - offset) as usize;
        let handle = file.clone();
        let bytes = match tokio::task::spawn_blocking(move || read_at(&handle, offset, len)).await {
            Ok(Ok(bytes)) if bytes.len() == len => bytes,
            Ok(Ok(_)) => return changed(),
            _ => {
                return err(
                    ErrorCode::Unavailable,
                    "unreadable",
                    "the file could not be read",
                    true,
                );
            }
        };
        let last = offset + len as u64 == size;
        let progress: ArtifactPutProgress = match call(
            host,
            &mut client,
            PeerRpcBody::ArtifactPutChunk {
                session: session.clone(),
                offset,
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                last,
            },
        )
        .await
        .and_then(decode)
        {
            Ok(progress) => progress,
            Err(e) => return e,
        };
        offset += len as u64;
        if last {
            done = Some(progress);
        }
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    let Some(ArtifactPutProgress {
        path: Some(path), ..
    }) = done
    else {
        return err(
            ErrorCode::Internal,
            "internal",
            "the other machine did not keep the file",
            true,
        );
    };
    pushed(args, &admitted.name, &admitted.sha256, size, path)
}

/// The answer of a push whose file is at `path` on the other machine.
fn pushed(
    args: &ArtifactPushArgs,
    local_name: &str,
    sha256: &str,
    size: u64,
    path: String,
) -> SurfaceResult {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(local_name)
        .to_owned();
    SurfaceResult::ok(json!({
        "path": path,
        "name": name,
        "sizeBytes": size,
        "sha256": sha256,
        "host": args.host,
        "threadId": args.thread_id,
    }))
}
