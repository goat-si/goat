//! Peer file transfer after caller validation and authorization. The caller retains the
//! authenticated stream, key reservations and brain stamp. The owner supplies its sessions
//! and receipt store, so a chunk never reopens a path or looks up a different peer.

use super::*;
use crate::api::{ArtifactPullArgs, ArtifactPushArgs, Caller};
use crate::assets::agent_files::AdmittedFile;
use crate::mcp::remote_attachments::AttachmentSender;
use crate::mcp::remote_dispatch::valid_id_token;
use base64::Engine as _;
use goat2_contracts::RuntimeMode;
use goat2_host_peer::rpc::{
    ARTIFACT_CHUNK_BYTES, ArtifactBytes, ArtifactOpened, ArtifactPutProgress, ArtifactPutStarted,
    PeerRpcBody,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Seek, SeekFrom, Write};

/// One request on `client` with a fresh deadline; the owner's refusal as this call's answer.
async fn call<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    body: PeerRpcBody,
) -> Result<Value, SurfaceResult> {
    let deadline = tokio::time::Instant::now() + host.attachment_timeout();
    let resp = H::round_trip(client, body, deadline).await?;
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

/// Pull on the already authorized stream. Pin the digest before resuming a local part.
pub async fn pull_file<H: AttachmentSender>(
    host: &H,
    mut client: H::Client,
    caller: &Caller,
    args: &ArtifactPullArgs,
    pin_refusal: impl FnOnce(&str) -> Option<SurfaceResult>,
) -> SurfaceResult {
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
    if let Some(refused) = pin_refusal(&opened.sha256) {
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
    let data_dir = host.attachment_data_dir().to_owned();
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
    H::close(&mut client).await;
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

/// Push the admitted handle on the peer stream stamped by the caller.
pub async fn push_file<H: AttachmentSender>(
    host: &H,
    mut client: H::Client,
    caller: &Caller,
    args: &ArtifactPushArgs,
    caller_runtime_mode: RuntimeMode,
    admitted: AdmittedFile,
) -> SurfaceResult {
    let started: ArtifactPutStarted = match call(
        host,
        &mut client,
        PeerRpcBody::ArtifactPutBegin {
            caller_thread_id: caller.thread_id.clone(),
            caller_runtime_mode,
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
            H::close(&mut client).await;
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
    H::close(&mut client).await;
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

/// What a published push left on the owner, kept for its key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutReceipt {
    pub sha256: String,
    pub path: String,
}

/// A push already admitted for this peer and target thread.
pub struct IncomingPut {
    pub thread: ThreadId,
    pub caller_thread_id: ThreadId,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub key: String,
}

impl Sessions {
    /// Read the pinned handle belonging to this peer.
    pub async fn read_chunk(
        &self,
        peer: &str,
        session: String,
        offset: u64,
        len: u32,
    ) -> SurfaceResult {
        let Some((file, size)) = self.read_handle(peer, &session) else {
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
                    self.end_read(&session);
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

    /// Replay a published receipt or reserve a fresh part for an authorized upload.
    pub async fn begin_put(
        &self,
        peer: &str,
        data_dir: &Path,
        request: IncomingPut,
        receipt: impl FnOnce(&str) -> Option<PutReceipt>,
        ensure_reaper: impl FnOnce(),
    ) -> SurfaceResult {
        let IncomingPut {
            thread,
            caller_thread_id,
            name,
            size_bytes,
            sha256,
            key,
        } = request;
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
        let receipt_key = format!("{peer}:{caller_thread_id}:{key}");
        let published = receipt(&receipt_key);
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
        let data_dir = data_dir.to_owned();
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
        match self.open_put(peer, session) {
            Some(session) => {
                ensure_reaper();
                ok(ArtifactPutStarted {
                    session: Some(session),
                    path: None,
                })
            }
            None => busy(),
        }
    }

    /// Publish from the checked handle and record its receipt while the session is locked.
    pub async fn put_chunk(
        &self,
        peer: &str,
        id: String,
        offset: u64,
        data: String,
        last: bool,
        record_put: impl FnOnce(&str, &str, &str),
    ) -> SurfaceResult {
        let Some(session) = self.put(peer, &id) else {
            return session_gone();
        };
        let mut s = session.lock().await;
        let refuse = |answer: SurfaceResult| {
            self.end_put(&id);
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
                record_put(&s.receipt_key, &s.sha256, &path);
                let answer = ArtifactPutProgress {
                    received: s.received,
                    path: Some(path),
                    sha256: Some(s.sha256.clone()),
                };
                drop(s);
                self.end_put(&id);
                ok(answer)
            }
            Ok(None) => refuse(changed()),
            Err(e) => refuse(storage(e)),
        }
    }
}
