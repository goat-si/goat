//! A person's attachments for a thread on another machine of the mesh.
//!
//! The composer uploads a remote thread's files to its own host as draft uploads (the thread is
//! not there). When the person sends, that host ([forward]) offers each draft to the thread's
//! machine over the same Pen peer link it sends the message on (`/mesh/rpc`, the stream
//! [crate::mcp::remote_dispatch::ui_thread_control] opened, so bytes go only to the machine that
//! owns the thread and never through a third one), streams the bytes in chunks of
//! [REMOTE_ATTACHMENT_CHUNK_BYTES] (one in flight: each waits for the owner's answer), and then
//! sends `send_input` naming the owner's own attachment ids. Nothing is sent when any attachment
//! fails, so a message never arrives without its files.
//!
//! The owner ([Receiver]) checks each offer against its own limits before any byte moves, makes an
//! upload of its thread for it (the same upload record, part file, size check, sweep and TTL as an
//! HTTP upload: the bytes go through [crate::assets::uploads::AttachmentUploads::put]) and keys it
//! by the Pen-proved peer and the sender's draft id and digest, so a resend finds the bytes it
//! already has and the forwarded `send_input` (same clientRequestId, same attachment ids) is
//! deduplicated by the owner's command cache.
//!
//! GOAT 1 sent the upload URL request and the bytes straight to the thread's environment over that
//! environment's own connection (`apps/web/src/lib/attachmentUploadQueue.ts:288-306`,
//! `packages/client-runtime/src/state/attachments.ts:24-27` @ 916b5ccc1b2). A GOAT 2 client talks
//! only to its own host, so the host carries them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use goat2_contracts::attachment_upload::AttachmentUploadRequest;
use goat2_contracts::limits::{ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES};
use goat2_contracts::{ChatAttachment, CommandError, MachineRef, ThreadId};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};

use crate::api::{ErrorCode, SurfaceResult};
use crate::assets::uploads::{ResolveError, UploadError};
use crate::core::Host;
use crate::mcp::remote_dispatch::{
    PeerRpcBody, PeerRpcClient, REMOTE_ATTACHMENT_CHUNK_BYTES, UiAttachmentMeta,
    UiAttachmentOffered, UiAttachmentStored, rpc_round_trip, valid_id_token,
};
use crate::ws::peer::Peer;

/// A transfer whose sender sends nothing for this long is dropped (its part file goes, its upload
/// slot is freed); a later offer starts it again.
const IDLE: Duration = Duration::from_secs(60);
/// An upload URL closer than this to its expiry is not started (a 50 MB file needs the time).
const URL_MARGIN_MS: u64 = 5 * 60_000;
/// New keys one offer tries past the ones it found (only a key another request took is skipped).
const KEYS_PER_OFFER: usize = 8;
/// Times the sender starts one attachment again after the owner lost the transfer or was busy.
const SEND_ATTEMPTS: u32 = 5;

type Chunk = Result<axum::body::Bytes, std::io::Error>;

struct Session {
    thread_id: ThreadId,
    size: u64,
    next: u64,
    sha256: String,
    tx: Option<mpsc::Sender<Chunk>>,
    done: Option<oneshot::Receiver<Result<ChatAttachment, UploadError>>>,
}

/// Pen-proved peer and the owner's attachment id.
type SessionKey = (String, String);

struct Transfer {
    /// The sender's keys for this file (one transfer per peer and file at a time).
    file: String,
    session: Arc<tokio::sync::Mutex<Session>>,
}

/// The owner's side: transfers in progress, by Pen-proved peer and attachment id.
#[derive(Default)]
pub struct Receiver {
    sessions: Mutex<HashMap<SessionKey, Transfer>>,
    /// Tests: a smaller per-file limit than this build's (an owner on another version).
    limit_for_tests: AtomicU64,
}

impl Receiver {
    /// Tests only: take files of at most `bytes` (0: this build's limits).
    #[doc(hidden)]
    pub fn set_size_limit_for_tests(&self, bytes: u64) {
        self.limit_for_tests.store(bytes, Ordering::SeqCst);
    }

    /// Transfers in progress.
    pub fn transfers(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    fn limit(&self, image: bool) -> u64 {
        let own = if image {
            ATTACHMENT_IMAGE_MAX_BYTES
        } else {
            ATTACHMENT_FILE_MAX_BYTES
        };
        match self.limit_for_tests.load(Ordering::SeqCst) {
            0 => own,
            test => own.min(test),
        }
    }

    fn session(&self, key: &SessionKey) -> Option<Arc<tokio::sync::Mutex<Session>>> {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .map(|t| t.session.clone())
    }

    /// A new transfer; the peer's earlier one of the same file ends (its sender gave it up: its PUT
    /// ends short once the last holder lets the session go, which frees its upload slot).
    fn begin(&self, key: SessionKey, file: String, session: Arc<tokio::sync::Mutex<Session>>) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let earlier: Vec<SessionKey> = sessions
            .iter()
            .filter(|(k, t)| k.0 == key.0 && t.file == file)
            .map(|(k, _)| k.clone())
            .collect();
        let dropped: Vec<Transfer> = earlier.iter().filter_map(|k| sessions.remove(k)).collect();
        sessions.insert(key, Transfer { file, session });
        drop(sessions);
        drop(dropped);
    }

    fn end(&self, key: &SessionKey, session: *const tokio::sync::Mutex<Session>) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if sessions
            .get(key)
            .is_some_and(|t| std::ptr::eq(Arc::as_ptr(&t.session), session))
        {
            let ended = sessions.remove(key);
            drop(sessions);
            drop(ended);
        }
    }
}

fn err(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

fn lost() -> SurfaceResult {
    err(
        ErrorCode::Unavailable,
        "transfer_lost",
        "The attachment transfer was interrupted; offer it again",
        true,
    )
}

fn ok(value: impl serde::Serialize) -> SurfaceResult {
    match serde_json::to_value(value) {
        Ok(value) => SurfaceResult::ok(value),
        Err(_) => err(ErrorCode::Internal, "internal", "invalid answer", false),
    }
}

fn mb(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

fn machine_name(host: &Host) -> String {
    crate::api::WsHost::this_machine(host)
        .map(|m| m.name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "this machine".into())
}

fn clamp_name(name: &str) -> String {
    goat2_contracts::text::clamp_chars(name.trim(), 120)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The owner's upload request for an offer, or why it is refused (before any byte moves).
#[allow(clippy::result_large_err)]
fn admit(host: &Host, meta: &UiAttachmentMeta) -> Result<AttachmentUploadRequest, SurfaceResult> {
    let receiver = host.inner.remote_dispatch.attachment_receiver();
    let image = match meta.kind.as_str() {
        "image" => true,
        "file" => false,
        _ => {
            return Err(err(
                ErrorCode::InvalidRequest,
                "unsupported_type",
                format!(
                    "{} does not take this kind of attachment",
                    machine_name(host)
                ),
                false,
            ));
        }
    };
    let limit = receiver.limit(image);
    if meta.size_bytes > limit {
        return Err(err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            format!(
                "'{}' is larger than {} takes for {} ({})",
                clamp_name(&meta.name),
                machine_name(host),
                if image { "an image" } else { "a file" },
                mb(limit)
            ),
            false,
        ));
    }
    serde_json::from_value(json!({
        "type": meta.kind,
        "name": meta.name,
        "mimeType": meta.mime_type,
        "sizeBytes": meta.size_bytes,
    }))
    .map_err(|_| {
        if image {
            err(
                ErrorCode::InvalidRequest,
                "unsupported_type",
                format!(
                    "'{}' is not an image type {} takes (GIF, JPEG, PNG or WebP)",
                    clamp_name(&meta.name),
                    machine_name(host)
                ),
                false,
            )
        } else {
            err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                format!("'{}' cannot be attached", clamp_name(&meta.name)),
                false,
            )
        }
    })
}

/// `ui_attachment_offer` on the owner: the upload for these bytes (made now, or the one a
/// previous offer made), and its stored attachment when the bytes are already here.
pub(crate) async fn offer(
    host: &Host,
    peer: &Peer,
    thread_id: ThreadId,
    source_id: String,
    meta: UiAttachmentMeta,
    sha256: String,
) -> SurfaceResult {
    use crate::assets::uploads::CreateError;
    if !valid_id_token(&source_id) || !valid_sha256(&sha256) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid attachment offer",
            false,
        );
    }
    let not_found = || {
        err(
            ErrorCode::NotFound,
            "thread_not_found",
            "thread not found",
            false,
        )
    };
    if host.inner.store.card(&thread_id).is_none() {
        return not_found();
    }
    let request = match admit(host, &meta) {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    let uploads = host.inner.uploads.clone();
    let base = hex(&Sha256::digest(
        format!("{}\n{source_id}\n{sha256}", peer.node_id).as_bytes(),
    ))[..40]
        .to_owned();
    // The sender's keys for this file: `mesh-<digest of peer, draft and bytes>.<n>`. A finished upload
    // under any of them answers at once; an unfinished one whose URL is still good takes the bytes;
    // otherwise the next number (a key whose URL expired unused is never used again).
    let prefix = format!("mesh-{base}.");
    let scan = {
        let uploads = uploads.clone();
        let thread_id = thread_id.clone();
        let prefix = prefix.clone();
        let sha256 = sha256.clone();
        tokio::task::spawn_blocking(move || {
            let open_after = uploads.now_ms().saturating_add(URL_MARGIN_MS);
            (
                uploads.keyed_uploads(&thread_id, &prefix, &sha256, open_after),
                open_after,
            )
        })
        .await
    };
    let Ok((scan, open_after)) = scan else {
        return err(
            ErrorCode::Internal,
            "internal",
            "the attachment could not be prepared",
            true,
        );
    };
    if let Some((attachment_id, attachment)) = scan.stored {
        return ok(UiAttachmentOffered {
            attachment_id,
            stored: Some(attachment),
        });
    }
    let keys = scan
        .open_key
        .into_iter()
        .chain((scan.taken..scan.taken + KEYS_PER_OFFER).map(|n| format!("{prefix}{n}")));
    for key in keys {
        let made = {
            let uploads = uploads.clone();
            let thread_id = thread_id.clone();
            let request = request.clone();
            tokio::task::spawn_blocking(move || {
                let url = uploads.create(Some(&thread_id), &key, request)?;
                let stored = uploads.stored_upload(&thread_id, &url.attachment_id);
                Ok::<_, CreateError>((url, stored))
            })
            .await
        };
        let (url, stored) = match made {
            Ok(Ok(made)) => made,
            Ok(Err(CreateError::ThreadNotFound)) => return not_found(),
            // Another request under this key: the next one.
            Ok(Err(CreateError::Conflict)) => continue,
            Ok(Err(CreateError::Storage)) | Err(_) => {
                return err(
                    ErrorCode::Internal,
                    "internal",
                    "the attachment could not be prepared",
                    true,
                );
            }
        };
        match stored {
            // A concurrent offer of the same file finished it.
            Some((attachment, digest)) if digest == sha256 => {
                return ok(UiAttachmentOffered {
                    attachment_id: url.attachment_id,
                    stored: Some(attachment),
                });
            }
            Some(_) => continue,
            None if url.expires_at <= open_after => continue,
            None => {}
        }
        let Some(token) = url
            .relative_url
            .strip_prefix(crate::assets::uploads::UPLOAD_ROUTE_PREFIX)
            .and_then(|t| t.strip_prefix('/'))
        else {
            return err(
                ErrorCode::Internal,
                "internal",
                "the attachment could not be prepared",
                true,
            );
        };
        start(
            host,
            (peer.node_id.clone(), url.attachment_id.clone()),
            prefix,
            thread_id,
            token.to_owned(),
            meta.size_bytes,
            sha256,
        );
        return ok(UiAttachmentOffered {
            attachment_id: url.attachment_id,
            stored: None,
        });
    }
    err(
        ErrorCode::Unavailable,
        "not_available",
        "the attachment could not be prepared; try again later",
        true,
    )
}

/// A new transfer into the upload behind `token`: its bytes stream into the same PUT an HTTP
/// upload uses. A transfer this peer had open for the same attachment is dropped (its PUT ends
/// short and keeps nothing).
fn start(
    host: &Host,
    key: SessionKey,
    file: String,
    thread_id: ThreadId,
    token: String,
    size: u64,
    sha256: String,
) {
    let (tx, rx) = mpsc::channel::<Chunk>(2);
    let (done_tx, done) = oneshot::channel();
    let session = Arc::new(tokio::sync::Mutex::new(Session {
        thread_id,
        size,
        next: 0,
        sha256,
        tx: Some(tx),
        done: Some(done),
    }));
    // The PUT task keeps only a weak handle: the map (and a chunk being answered) own the session,
    // so ending it drops the body's sender and the PUT stops.
    let weak = Arc::downgrade(&session);
    host.inner
        .remote_dispatch
        .attachment_receiver()
        .begin(key.clone(), file, session);
    // A sender that goes quiet ends the body early: the PUT refuses a short body and removes its part.
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        match tokio::time::timeout(IDLE, rx.recv()).await {
            Ok(Some(chunk)) => Some((chunk, rx)),
            Ok(None) => None,
            Err(_) => Some((
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the sender went quiet",
                )),
                rx,
            )),
        }
    });
    let uploads = host.inner.uploads.clone();
    let owned = host.clone();
    let task = tokio::spawn(async move {
        let stored = uploads
            .put(token, Some(size), axum::body::Body::from_stream(body))
            .await;
        let _ = done_tx.send(stored);
        // With its PUT over the transfer is too, whether or not a chunk handler is still there to
        // answer (one aborted by a closed stream never comes back to end it). Only this transfer's
        // entry goes: a newer offer for the same attachment keeps its own.
        owned
            .inner
            .remote_dispatch
            .attachment_receiver()
            .end(&key, weak.as_ptr());
    });
    host.track(&task);
}

fn upload_refusal(error: UploadError) -> SurfaceResult {
    match error {
        UploadError::NotFound | UploadError::WrongSize => lost(),
        UploadError::TooLarge => err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "the attachment is larger than it was offered as",
            false,
        ),
        UploadError::Conflict => err(
            ErrorCode::FailedPrecondition,
            "conflict",
            "other bytes were stored for this attachment",
            false,
        ),
        UploadError::Busy => err(
            ErrorCode::ResourceExhausted,
            "busy",
            "too many uploads are running; try again in a moment",
            true,
        ),
        UploadError::Storage => err(
            ErrorCode::Internal,
            "internal",
            "the attachment could not be stored",
            true,
        ),
    }
}

/// `ui_attachment_chunk` on the owner: the next bytes, in order; the last one answers with the
/// stored attachment once the bytes are published and their digest is the offered one.
pub(crate) async fn chunk(
    host: &Host,
    peer: &Peer,
    thread_id: ThreadId,
    attachment_id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    let receiver = host.inner.remote_dispatch.attachment_receiver();
    let key = (peer.node_id.clone(), attachment_id);
    let Some(session) = receiver.session(&key) else {
        return lost();
    };
    let mut guard = session.lock().await;
    if guard.thread_id != thread_id {
        return lost();
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) else {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid attachment chunk",
            false,
        );
    };
    let received = guard.next.saturating_add(bytes.len() as u64);
    if bytes.len() > REMOTE_ATTACHMENT_CHUNK_BYTES
        || offset != guard.next
        || received > guard.size
        || (last && received != guard.size)
        || (!last && bytes.is_empty())
    {
        // Out of order or past the size: this transfer is over; the sender offers again.
        guard.tx = None;
        drop(guard);
        receiver.end(&key, Arc::as_ptr(&session));
        return lost();
    }
    if !bytes.is_empty() {
        let Some(tx) = guard.tx.as_ref() else {
            return lost();
        };
        let sent = tokio::time::timeout(IDLE, tx.send(Ok(axum::body::Bytes::from(bytes)))).await;
        if !matches!(sent, Ok(Ok(()))) {
            // The PUT ended (busy, gone, or this sender was too slow): say why.
            guard.tx = None;
            let done = guard.done.take();
            drop(guard);
            receiver.end(&key, Arc::as_ptr(&session));
            return match done {
                Some(done) => match tokio::time::timeout(IDLE, done).await {
                    Ok(Ok(Err(error))) => upload_refusal(error),
                    _ => lost(),
                },
                None => lost(),
            };
        }
    }
    guard.next = received;
    if !last {
        return ok(UiAttachmentStored {
            received,
            stored: None,
        });
    }
    guard.tx = None;
    let done = guard.done.take();
    let expected = guard.sha256.clone();
    drop(guard);
    let stored = match done {
        Some(done) => tokio::time::timeout(IDLE, done).await,
        None => return lost(),
    };
    receiver.end(&key, Arc::as_ptr(&session));
    let attachment = match stored {
        Ok(Ok(Ok(attachment))) => attachment,
        Ok(Ok(Err(error))) => return upload_refusal(error),
        _ => return lost(),
    };
    let uploads = host.inner.uploads.clone();
    let id = attachment.id.clone();
    let digest = tokio::task::spawn_blocking(move || uploads.stored_upload(&thread_id, &id))
        .await
        .ok()
        .flatten()
        .map(|(_, digest)| digest);
    if digest.as_deref() != Some(expected.as_str()) {
        return err(
            ErrorCode::Internal,
            "transfer_corrupted",
            "the attachment arrived with other bytes than were offered",
            true,
        );
    }
    ok(UiAttachmentStored {
        received,
        stored: Some(attachment),
    })
}

// ------------------------------------------------------------------ the sending host

fn command_error(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> CommandError {
    CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable,
        details: None,
    }
}

fn draft_refusal(error: ResolveError) -> CommandError {
    match error {
        ResolveError::NotUploaded => command_error(
            ErrorCode::NotFound,
            "attachment_not_uploaded",
            error.to_string(),
            false,
        ),
        ResolveError::Storage => {
            command_error(ErrorCode::Internal, "internal", error.to_string(), true)
        }
        ResolveError::TooMany
        | ResolveError::ImagesTooLarge
        | ResolveError::Duplicate
        | ResolveError::Mismatch
        | ResolveError::OtherThread => command_error(
            ErrorCode::InvalidRequest,
            "invalid_request",
            error.to_string(),
            false,
        ),
    }
}

/// The person's attachments (this host's draft uploads) carried to `machine` for its thread
/// `thread_id` on the open peer stream `client`; answers the owner's attachments in the same
/// order, for the `send_input` that follows on the same stream. Any failure refuses the whole send
/// (nothing was sent); the owner may keep unsent uploads, which its sweep removes.
pub(crate) async fn forward(
    host: &Host,
    client: &mut PeerRpcClient,
    machine: &MachineRef,
    thread_id: &ThreadId,
    attachments: Vec<ChatAttachment>,
) -> Result<Vec<ChatAttachment>, CommandError> {
    let uploads = host.inner.uploads.clone();
    let sources = tokio::task::spawn_blocking(move || uploads.forward_sources(&attachments))
        .await
        .map_err(|_| {
            command_error(
                ErrorCode::Internal,
                "internal",
                "the attachments could not be read",
                true,
            )
        })?
        .map_err(draft_refusal)?;
    let name = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.clone()
    };
    let mut out = Vec::with_capacity(sources.len());
    for source in sources {
        let mut attempt = 0;
        let stored = loop {
            match send_one(host, client, &name, thread_id, &source).await {
                Ok(stored) => break stored,
                Err(Retry::Again(error)) if attempt + 1 < SEND_ATTEMPTS => {
                    attempt += 1;
                    tracing::info!(reason = %error.reason, attempt, "attachment transfer starts again");
                    tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
                }
                Err(Retry::Again(error) | Retry::Stop(error)) => return Err(error),
            }
        };
        out.push(stored);
    }
    Ok(out)
}

enum Retry {
    Again(CommandError),
    Stop(CommandError),
}

async fn call(
    host: &Host,
    client: &mut PeerRpcClient,
    name: &str,
    body: PeerRpcBody,
) -> Result<serde_json::Value, Retry> {
    let deadline = tokio::time::Instant::now() + host.inner.remote_dispatch.rpc_timeout();
    let response = rpc_round_trip(client, body, deadline).await.map_err(|_| {
        // The stream is gone, or the owner stopped answering: nothing was sent.
        Retry::Stop(command_error(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!(
                "{name} stopped answering while it received the attachments. The message was not sent; try again."
            ),
            true,
        ))
    })?;
    if response.ok {
        return Ok(response.value.unwrap_or_default());
    }
    let Some(error) = response.error else {
        return Err(invalid_answer(name));
    };
    let again = matches!(
        error.reason.as_str(),
        "transfer_lost" | "busy" | "transfer_corrupted"
    );
    let error = command_error(
        error.code,
        &error.reason,
        format!(
            "{name} did not take the attachments: {}. The message was not sent.",
            error.message
        ),
        error.retryable,
    );
    Err(if again {
        Retry::Again(error)
    } else {
        Retry::Stop(error)
    })
}

fn invalid_answer(name: &str) -> Retry {
    Retry::Stop(command_error(
        ErrorCode::Internal,
        "remote_error",
        format!(
            "{name} answered the attachment transfer in a way this machine does not understand"
        ),
        false,
    ))
}

fn offer_meta(request: &AttachmentUploadRequest) -> UiAttachmentMeta {
    match request {
        AttachmentUploadRequest::Image {
            name,
            mime_type,
            size_bytes,
        } => UiAttachmentMeta {
            kind: "image".into(),
            name: name.clone(),
            mime_type: serde_json::to_value(mime_type)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            size_bytes: *size_bytes,
        },
        AttachmentUploadRequest::File {
            name,
            mime_type,
            size_bytes,
        } => UiAttachmentMeta {
            kind: "file".into(),
            name: name.clone(),
            mime_type: mime_type.clone(),
            size_bytes: *size_bytes,
        },
    }
}

async fn send_one(
    host: &Host,
    client: &mut PeerRpcClient,
    name: &str,
    thread_id: &ThreadId,
    source: &crate::assets::uploads::ForwardSource,
) -> Result<ChatAttachment, Retry> {
    let meta = offer_meta(&source.request);
    let size = meta.size_bytes;
    let offered = call(
        host,
        client,
        name,
        PeerRpcBody::UiAttachmentOffer {
            thread_id: thread_id.clone(),
            source_id: source.attachment.id.clone(),
            attachment: meta,
            sha256: source.sha256.clone(),
        },
    )
    .await?;
    let offered: UiAttachmentOffered =
        serde_json::from_value(offered).map_err(|_| invalid_answer(name))?;
    if let Some(stored) = offered.stored {
        return Ok(stored);
    }
    let unreadable = || {
        Retry::Stop(command_error(
            ErrorCode::Internal,
            "internal",
            "an attachment could not be read on this machine",
            true,
        ))
    };
    let mut file = tokio::fs::File::open(&source.path)
        .await
        .map_err(|_| unreadable())?;
    let mut offset = 0u64;
    let mut buf = vec![0u8; REMOTE_ATTACHMENT_CHUNK_BYTES];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = file
                .read(&mut buf[filled..])
                .await
                .map_err(|_| unreadable())?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        let end = offset + filled as u64;
        // The blob is the recorded size: shorter or longer means it changed under us.
        if end > size || (filled < buf.len() && end != size) {
            return Err(unreadable());
        }
        let last = end == size;
        let answer = call(
            host,
            client,
            name,
            PeerRpcBody::UiAttachmentChunk {
                thread_id: thread_id.clone(),
                attachment_id: offered.attachment_id.clone(),
                offset,
                data: base64::engine::general_purpose::STANDARD.encode(&buf[..filled]),
                last,
            },
        )
        .await?;
        let answer: UiAttachmentStored =
            serde_json::from_value(answer).map_err(|_| invalid_answer(name))?;
        offset = end;
        if last {
            return answer.stored.ok_or_else(|| invalid_answer(name));
        }
    }
}
