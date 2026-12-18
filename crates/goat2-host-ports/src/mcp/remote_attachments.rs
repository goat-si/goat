//! A person's attachments for a thread on another machine of the mesh.
//!
//! The composer uploads a remote thread's files to its own host as draft uploads (the thread is
//! not there). When the person sends, that host ([forward]) offers each draft to the thread's
//! machine over the same Pen peer link it sends the message on (`/mesh/rpc`, the stream
//! `ui_thread_control` opened, so bytes go only to the machine that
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
use goat2_contracts::{ChatAttachment, ThreadId};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use crate::api::{ErrorCode, SurfaceResult};
use crate::assets::uploads::{AttachmentUploads, UploadError};
use crate::mcp::remote_dispatch::{
    REMOTE_ATTACHMENT_CHUNK_BYTES, UiAttachmentMeta, UiAttachmentOffered, UiAttachmentStored,
    valid_id_token,
};
use crate::ws::peer::Peer;

mod send;
mod ui_start;
pub use send::{forward, forward_agent_files, forward_start};
pub use ui_start::{
    forward_ui_start_attachments, map_ui_start_remote_error, prepare_ui_start_command,
    ui_start_attachments_denied, ui_start_owned, ui_start_peer_prefix,
    verify_ui_start_peer_attachments,
};

/// Send on the exact peer stream already selected and fenced by the caller.
pub trait AttachmentSender: super::agent_attachments::AttachmentHost {
    type Client: Send;
    fn attachment_timeout(&self) -> Duration;
    fn close(client: &mut Self::Client) -> impl Future<Output = ()> + Send;
    fn round_trip(
        client: &mut Self::Client,
        body: goat2_host_peer::rpc::PeerRpcBody,
        deadline: tokio::time::Instant,
    ) -> impl Future<Output = Result<goat2_host_peer::rpc::PeerRpcResponse, SurfaceResult>> + Send;
}

/// Access to the owner's transfer state stays behind the authenticated dispatch boundary.
pub trait AttachmentOwner: Clone + Send + Sync + 'static {
    fn receiver(&self) -> &Receiver;
    fn uploads(&self) -> &Arc<AttachmentUploads>;
    fn ws_host(&self) -> &dyn crate::api::WsHost;
    fn track(&self, task: &tokio::task::JoinHandle<()>);
}

/// A transfer whose sender sends nothing for this long is dropped (its part file goes, its upload
/// slot is freed); a later offer starts it again.
const IDLE: Duration = Duration::from_secs(60);
/// An upload URL closer than this to its expiry is not started (a 50 MB file needs the time).
const URL_MARGIN_MS: u64 = 5 * 60_000;
/// New keys one offer tries past the ones it found (only a key another request took is skipped).
const KEYS_PER_OFFER: usize = 8;

type Chunk = Result<Vec<u8>, std::io::Error>;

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

/// An agent's grant on the owner (lane AT,
/// [crate::mcp::remote_dispatch::PeerRpcBody::AgentAttachmentPrepare]): good for one operation of
/// one calling thread of one Pen-proved peer, for the files of its manifest only.
#[derive(Debug, Clone)]
pub struct Grant {
    pub peer: String,
    pub caller: ThreadId,
    pub op: goat2_host_peer::rpc::AgentAttachmentOp,
    pub key: String,
    pub manifest: Vec<goat2_host_peer::rpc::AgentAttachmentManifestEntry>,
    /// The thread the uploads are made for; `None`: the draft area (a launch).
    pub target: Option<ThreadId>,
    /// Digest of peer, caller, operation and key: every upload of this grant has a key starting
    /// with `agent-<scope>.`, which is how the operation checks the uploads it names.
    pub scope: String,
    used: std::time::Instant,
}

/// A grant unused this long is dropped (its uploads stay until the upload sweep).
const GRANT_IDLE: Duration = Duration::from_secs(10 * 60);
/// Grants one peer may hold at once.
const GRANTS_PER_PEER: usize = 4;
/// A grant no offer, chunk or operation used for this long is abandoned: a peer at its limit may
/// give it up for a new one. A grant in use (every chunk touches it) is never taken away.
const GRANT_ABANDONED: Duration = Duration::from_secs(2 * 60);

impl Grant {
    pub fn new(
        peer: String,
        caller: ThreadId,
        op: goat2_host_peer::rpc::AgentAttachmentOp,
        key: String,
        manifest: Vec<goat2_host_peer::rpc::AgentAttachmentManifestEntry>,
        target: Option<ThreadId>,
    ) -> Self {
        // The operation's identity without a launch's correlation id (each attempt has its own):
        // a retry of the same launch key gets the same scope, so it finds what it staged.
        let op_id = match &op {
            goat2_host_peer::rpc::AgentAttachmentOp::Send { thread_id } => {
                format!("send:{thread_id}")
            }
            goat2_host_peer::rpc::AgentAttachmentOp::Launch { .. } => "launch".to_owned(),
            goat2_host_peer::rpc::AgentAttachmentOp::Report {
                correlation_id,
                remote_thread_id,
            } => format!("report:{correlation_id}:{remote_thread_id}"),
        };
        let scope = hex(&Sha256::digest(
            format!("{peer}\n{caller}\n{op_id}\n{key}").as_bytes(),
        ))[..32]
            .to_owned();
        Self {
            peer,
            caller,
            op,
            key,
            manifest,
            target,
            scope,
            used: std::time::Instant::now(),
        }
    }

    /// The key prefix of this grant's uploads.
    fn key_prefix(&self) -> String {
        format!("agent-{}.", self.scope)
    }
}

/// The owner's side: transfers in progress, by Pen-proved peer and attachment id.
#[derive(Default)]
pub struct Receiver {
    grants: Mutex<HashMap<String, Grant>>,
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

    /// Issues a grant (its id), or `None` when the peer already holds as many as it may.
    pub fn issue(&self, grant: Grant) -> Option<String> {
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        grants.retain(|_, g| g.used.elapsed() < GRANT_IDLE);
        // The same operation asked again (a retry, a lost answer): its grant, with this attempt's
        // manifest and operation (a changed file is refused at its offer, by its stored bytes).
        if let Some((id, existing)) = grants
            .iter_mut()
            .find(|(_, g)| g.peer == grant.peer && g.scope == grant.scope)
        {
            existing.manifest = grant.manifest;
            existing.op = grant.op;
            existing.used = std::time::Instant::now();
            return Some(id.clone());
        }
        // A peer at its limit gives up its least recently used abandoned grant (its uploads stay
        // until the upload sweep), so abandoned transfers never lock it out; with every grant in
        // use it waits (`None`: busy, retryable) and no transfer in progress is broken.
        let held: Vec<(String, std::time::Instant)> = grants
            .iter()
            .filter(|(_, g)| g.peer == grant.peer)
            .map(|(id, g)| (id.clone(), g.used))
            .collect();
        if held.len() >= GRANTS_PER_PEER {
            let oldest = held
                .iter()
                .filter(|(_, used)| used.elapsed() >= GRANT_ABANDONED)
                .min_by_key(|(_, used)| *used)?;
            grants.remove(&oldest.0);
        }
        let id = crate::util::new_id("grant");
        grants.insert(id.clone(), grant);
        Some(id)
    }

    /// Tests only: the peer's grants were last used `ago` (an abandoned transfer, without waiting).
    #[doc(hidden)]
    pub fn age_grants_for_tests(&self, ago: Duration) {
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        for grant in grants.values_mut() {
            if let Some(then) = std::time::Instant::now().checked_sub(ago) {
                grant.used = then;
            }
        }
    }

    /// The grant `id` of `peer` (touched), if it is still good.
    pub fn grant(&self, peer: &str, id: &str) -> Option<Grant> {
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        grants.retain(|_, g| g.used.elapsed() < GRANT_IDLE);
        let grant = grants.get_mut(id).filter(|g| g.peer == peer)?;
        grant.used = std::time::Instant::now();
        Some(grant.clone())
    }

    /// The operation of grant `id` went through: the grant ends.
    pub fn finish(&self, id: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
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

fn machine_name(host: &impl AttachmentOwner) -> String {
    host.ws_host()
        .this_machine()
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
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the peer RPC refusal type
fn admit(
    host: &impl AttachmentOwner,
    meta: &UiAttachmentMeta,
) -> Result<AttachmentUploadRequest, SurfaceResult> {
    let receiver = host.receiver();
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

/// `ui_attachment_offer` on the owner: stages into `thread_id` (existing thread) or the draft area (`None`, new remote start).
pub async fn offer(
    host: &impl AttachmentOwner,
    peer: &Peer,
    thread_id: Option<ThreadId>,
    source_id: String,
    meta: UiAttachmentMeta,
    sha256: String,
) -> SurfaceResult {
    if !valid_id_token(&source_id) || !valid_sha256(&sha256) {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid attachment offer",
            false,
        );
    }
    let digest = hex(&Sha256::digest(
        format!("{}\n{source_id}\n{sha256}", peer.node_id).as_bytes(),
    ));
    let prefix = match &thread_id {
        Some(_) => format!("mesh-{}.", &digest[..40]),
        None => format!("{}{}.", ui_start_peer_prefix(&peer.node_id), &digest[..32]),
    };
    offer_into(host, peer, thread_id, prefix, meta, sha256, false).await
}

/// An offer into `target` (`None`: the draft area, bound by the first input of a thread made
/// later) under the sender's keys `<prefix><n>`: a finished upload under any of them answers at
/// once; an unfinished one whose URL is still good takes the bytes; otherwise the next number (a
/// key whose URL expired unused is never used again).
async fn offer_into(
    host: &impl AttachmentOwner,
    peer: &Peer,
    target: Option<ThreadId>,
    prefix: String,
    meta: UiAttachmentMeta,
    sha256: String,
    strict: bool,
) -> SurfaceResult {
    use crate::assets::uploads::CreateError;
    if !valid_sha256(&sha256) {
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
    if let Some(thread_id) = &target
        && host.ws_host().store().card(thread_id).is_none()
    {
        return not_found();
    }
    // Where the uploads' record lives: the thread, or the draft area.
    let record = target
        .clone()
        .unwrap_or_else(crate::assets::uploads::draft_thread_id);
    let request = match admit(host, &meta) {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    let uploads = host.uploads().clone();
    let scan = {
        let uploads = uploads.clone();
        let record = record.clone();
        let prefix = prefix.clone();
        let sha256 = sha256.clone();
        let peer_id = peer.node_id.clone();
        tokio::task::spawn_blocking(move || {
            let open_after = uploads.now_ms().saturating_add(URL_MARGIN_MS);
            (
                uploads.keyed_uploads(&record, Some(&peer_id), &prefix, &sha256, open_after),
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
    // An agent's file under keys that already hold other bytes: a changed retry (lane AT).
    if strict && scan.stored.is_none() && scan.stored_other {
        return err(
            ErrorCode::Conflict,
            "idempotency_conflict",
            "this call already sent other bytes for this file; use a new clientRequestId",
            false,
        );
    }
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
            let target = target.clone();
            let record = record.clone();
            let request = request.clone();
            let peer_id = peer.node_id.clone();
            tokio::task::spawn_blocking(move || {
                let url = uploads.create_for_peer(target.as_ref(), &peer_id, &key, request)?;
                let stored = uploads.stored_upload(&record, &url.attachment_id);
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
            record,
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

fn not_granted() -> SurfaceResult {
    err(
        ErrorCode::PermissionDenied,
        "attachment_not_granted",
        "this transfer has no grant here (it expired or was for another call); prepare it again",
        false,
    )
}

/// `agent_attachment_offer` on the owner: file `index` of the grant's manifest, offered into the
/// grant's thread (or the draft area) under the grant's keys.
pub async fn agent_offer(
    host: &impl AttachmentOwner,
    peer: &Peer,
    grant_id: String,
    index: u32,
    source_id: String,
    meta: UiAttachmentMeta,
    sha256: String,
) -> SurfaceResult {
    let Some(grant) = host.receiver().grant(&peer.node_id, &grant_id) else {
        return not_granted();
    };
    let matches = grant.manifest.get(index as usize).is_some_and(|entry| {
        entry.name == meta.name && entry.size_bytes == meta.size_bytes && entry.sha256 == sha256
    });
    if !valid_id_token(&source_id) || !matches {
        return err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "the offered file is not the one the grant was prepared for",
            false,
        );
    }
    let prefix = format!("{}{index}.", grant.key_prefix());
    offer_into(host, peer, grant.target, prefix, meta, sha256, true).await
}

/// `agent_attachment_chunk` on the owner: the next bytes of a granted file.
pub async fn agent_chunk(
    host: &impl AttachmentOwner,
    peer: &Peer,
    grant_id: String,
    attachment_id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    let Some(grant) = host.receiver().grant(&peer.node_id, &grant_id) else {
        return not_granted();
    };
    let record = grant
        .target
        .unwrap_or_else(crate::assets::uploads::draft_thread_id);
    chunk(host, peer, Some(record), attachment_id, offset, data, last).await
}

/// Whether every attachment an operation names is an upload made under `grant` (in its thread, or
/// the draft area for a launch).
pub fn granted(host: &impl AttachmentOwner, grant: &Grant, attachments: &[ChatAttachment]) -> bool {
    let record = grant
        .target
        .clone()
        .unwrap_or_else(crate::assets::uploads::draft_thread_id);
    let prefix = grant.key_prefix();
    // One upload per manifest entry, in order: each made under its own index's keys, holding the
    // entry's name, size and bytes.
    attachments.len() == grant.manifest.len()
        && attachments
            .iter()
            .zip(&grant.manifest)
            .enumerate()
            .all(|(index, (a, entry))| {
                let uploads = host.uploads();
                uploads
                    .upload_key(&record, &a.id)
                    .is_some_and(|key| key.starts_with(&format!("{prefix}{index}.")))
                    && uploads
                        .stored_upload(&record, &a.id)
                        .is_some_and(|(stored, digest)| {
                            stored.name == entry.name
                                && stored.size_bytes == entry.size_bytes
                                && digest == entry.sha256
                        })
            })
}

/// A new transfer into the upload behind `token`: its bytes stream into the same PUT an HTTP
/// upload uses. A transfer this peer had open for the same attachment is dropped (its PUT ends
/// short and keeps nothing).
fn start(
    host: &impl AttachmentOwner,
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
    host.receiver().begin(key.clone(), file, session);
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
    let uploads = host.uploads().clone();
    let owned = host.clone();
    let task = tokio::spawn(async move {
        let stored = uploads.put_stream(token, size, body).await;
        let _ = done_tx.send(stored);
        // With its PUT over the transfer is too, whether or not a chunk handler is still there to
        // answer (one aborted by a closed stream never comes back to end it). Only this transfer's
        // entry goes: a newer offer for the same attachment keeps its own.
        owned.receiver().end(&key, weak.as_ptr());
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
pub async fn chunk(
    host: &impl AttachmentOwner,
    peer: &Peer,
    thread_id: Option<ThreadId>,
    attachment_id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    let thread_id = thread_id.unwrap_or_else(crate::assets::uploads::draft_thread_id);
    let receiver = host.receiver();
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
        let sent = tokio::time::timeout(IDLE, tx.send(Ok(bytes))).await;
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
    let uploads = host.uploads().clone();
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
