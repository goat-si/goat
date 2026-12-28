//! Attachment uploads (C5-36, P5-U2 composer attachments; lane E host slice).
//!
//! The client asks for an upload URL (`create_attachment_upload_url`), PUTs the bytes to it over
//! HTTP, then names the attachment in `send_input`. Bytes never travel over the UI socket.
//!
//! v1 @916b5ccc1b2: apps/server/src/assets/AttachmentUpload.ts (issueAttachmentUploadUrl :79-110,
//! validateAttachmentUploadToken :112-139, storeAttachmentUpload :141-248), apps/server/src/http.ts
//! :651-688 (the upload route), apps/server/src/attachmentStore.ts (ids :86-100, file extension
//! :49-56, the 24 h pending age :26, the 1 h part age :27), apps/server/src/orchestration-v2/
//! AttachmentClaims.ts (send-time checks and claim :30-190) and packages/contracts/src/
//! chatAttachment.ts:13-16,208-225 (per-send limits).
//!
//! GOAT 2 differences (docs/PROVENANCE.md has the full list):
//! - The token is 32 random bytes naming a claim the host keeps, as `/api/assets` tokens are
//!   (assets/mod.rs), where v1 signed the claim into the URL with a host secret. The claim is kept
//!   on disk in the thread's `uploads/uploads.json`, so it outlives a host restart until the
//!   24 h sweep, and the same `clientRequestId` replays the same answer from it (also after the URL
//!   expired), independent of the command cache. The URL names the thread and the attachment id
//!   so the host finds the claim without a host-wide index.
//! - PUT (v1 POST) answers 200 with the [ChatAttachment] to send (v1 204). A declared or streamed
//!   body over `sizeBytes` answers 413 (v1 400).
//! - The bytes land in the thread's own `blobs/` and the asset index (create_asset_url can show
//!   them), never in a shared folder; send_input uses the host's record of the upload, never a
//!   client path, and the id stays the same (v1 copied the pending file to a new thread id).
//! - Image bytes are not checked against the declared type, as in v1.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::attachment_upload::{
    AttachmentImageMimeType, AttachmentUploadRequest, AttachmentUploadUrl,
};
use goat2_contracts::limits::{
    ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX, ATTACHMENT_UPLOAD_URL_TTL_MS, ATTACHMENTS_PER_INPUT_MAX,
    PENDING_ATTACHMENT_MAX_AGE_MS,
};
use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType, ThreadId};
use serde::{Deserialize, Serialize};

use super::{AssetService, GateRefusal, thread_folder, valid_attachment_id};

mod create;
mod forward;
mod send;
mod sweep;
pub use forward::{ForwardSource, KeyedUploads};

/// v1 AttachmentUpload.ts:39.
pub const UPLOAD_ROUTE_PREFIX: &str = "/api/attachments/upload";
/// Uploads streaming at once on this host; more answer 503 with Retry-After.
pub const MAX_CONCURRENT_UPLOADS: usize = 4;
/// A part file left by an upload that never finished is removed after this long (v1
/// attachmentStore.ts:27 PARTIAL_UPLOAD_MAX_AGE_MS).
pub const PARTIAL_UPLOAD_MAX_AGE_MS: u64 = 60 * 60 * 1000;
/// How often the pending upload sweep runs (v1 PendingAttachmentSweep.ts:14 intervalMs).
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(15 * 60);

const UPLOADS_DIR: &str = "uploads";
/// Draft uploads (minted without a thread, C5-36 slice 2) live in \`<dataDir>/attachment-uploads/\`
/// with the same record, part and blob layout as a thread's. Inside this module that area is named
/// by this id, which no thread folder can have (a thread folder never starts with a dot), so the
/// URL token, the record lock and the sweep treat it like one more folder.
const DRAFT: &str = ".draft";
const DRAFTS_DIR: &str = "attachment-uploads";
/// A draft's record outlives its binding or sweep this long, so its key still replays; then it
/// goes, which keeps the host-wide draft record small.
pub const DRAFT_RECORD_KEEP_MS: u64 = 7 * PENDING_ATTACHMENT_MAX_AGE_MS;
const RECORD_FILE: &str = "uploads.json";
const BLOB_DIR: &str = "blobs";
const PART_SUFFIX: &str = ".part";
/// Upload bodies stream into `<data dir>/upload-parts/`, outside every thread folder (review R1
/// P1-2): the bytes are written and synced with no lock held, and only publishing moves them into
/// the thread folder, under the thread store's write gate. A thread deleted or restored while a
/// body streams is never written to.
const PARTS_DIR: &str = "upload-parts";

fn draft_id() -> ThreadId {
    ThreadId::from(DRAFT)
}

/// The draft area's id, as [AttachmentUploads::stored_upload] and [AttachmentUploads::keyed_uploads]
/// take it for draft uploads (an upload made with no thread).
pub fn draft_thread_id() -> ThreadId {
    draft_id()
}

fn is_draft(id: &ThreadId) -> bool {
    id.as_str() == DRAFT
}

/// Milliseconds since the Unix epoch; tests inject their own.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    })
}

/// One upload a thread was given a URL for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Upload {
    client_request_id: String,
    #[serde(rename = "madeBy", default, skip_serializing_if = "Option::is_none")]
    made_by: Option<ThreadId>,
    /// Pen-authenticated peer node_id that staged this upload via `/mesh/rpc`; never set by HTTP/WS clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peer_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    discarded_at: Option<u64>,
    /// What the client asked for (trimmed by the contract), to tell a replay from a conflict.
    request: AttachmentUploadRequest,
    /// The attachment as it will be sent (v1's svg name rule, lower-case MIME type).
    #[serde(rename = "type")]
    kind: String,
    name: String,
    mime_type: String,
    size_bytes: u64,
    /// The URL's secret part (32 random bytes, hex).
    token: String,
    created_at: u64,
    expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<BlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uploaded_at: Option<u64>,
    /// Set before the first input naming it is written, so the sweep never removes a blob a log
    /// line references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent_at: Option<u64>,
    /// The input (its clientRequestId) whose send set `sent_at` (cleared once shared by another input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent_by_request: Option<String>,
    /// Swept unsent after [PENDING_ATTACHMENT_MAX_AGE_MS]: bytes gone, key and answer retained for replay/conflict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    swept_at: Option<u64>,
    /// A draft upload: the thread it is bound to for good, once the input that bound it is in
    /// that thread's log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bound_to: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bound_at: Option<u64>,
    /// A draft upload an input is binding: final once that input's line is in the thread's log,
    /// undone when it is not ([AttachmentUploads::settle_binding]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<Binding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
}

/// A tentative binding: the thread and the input (its clientRequestId) that names the draft.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Binding {
    thread: ThreadId,
    key: String,
    at: u64,
    /// This binding attempt (unique per process run, [AttachmentUploads::next_attempt]): a settle
    /// acts only on its own attempt, so a refused input's late settle never undoes a same-key
    /// retry that took the binding over (lane E check of 3c5853abc6..c9a4fefa1c).
    #[serde(default)]
    attempt: u64,
}

/// Where a binding can stop (tests: [AttachmentUploads::fail_binding_for_tests]).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindStep {
    AfterMark,
    AfterLink,
    AfterIndex,
    AfterRecord,
    BeforeFinalize,
}

enum BindFailed {
    /// Stop as a crash would: nothing undone.
    Crashed,
    /// A storage error: undo now.
    Undo,
}

impl Upload {
    fn answer(&self, thread_id: &ThreadId, attachment_id: &str) -> AttachmentUploadUrl {
        AttachmentUploadUrl {
            attachment_id: attachment_id.to_string(),
            relative_url: format!(
                "{UPLOAD_ROUTE_PREFIX}/{}.{attachment_id}.{}",
                thread_id.as_str(),
                self.token
            ),
            expires_at: if self.discarded_at.is_some() {
                0
            } else {
                self.expires_at
            },
        }
    }

    fn kind(&self) -> ChatAttachmentType {
        if self.kind == "image" {
            ChatAttachmentType::Image
        } else {
            ChatAttachmentType::File
        }
    }

    fn attachment(&self, attachment_id: &str) -> Option<ChatAttachment> {
        if self.swept_at.is_some() || self.discarded_at.is_some() {
            return None;
        }
        Some(ChatAttachment {
            kind: self.kind(),
            id: attachment_id.to_string(),
            name: self.name.clone(),
            mime_type: self.mime_type.clone(),
            size_bytes: self.size_bytes,
            blob: Some(self.blob.clone()?),
            duration_ms: self.duration_ms,
            width: self.width,
            height: self.height,
        })
    }

    /// The age the sweep counts from: when the bytes arrived, else when the URL was made.
    fn since(&self) -> u64 {
        self.uploaded_at.unwrap_or(self.created_at)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    v: u32,
    #[serde(default)]
    uploads: BTreeMap<String, Upload>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CreateError {
    #[error("thread not found")]
    ThreadNotFound,
    #[error("clientRequestId was already used with different arguments")]
    Conflict,
    #[error("the upload could not be prepared")]
    Storage,
}

/// A caller's unsent upload, without its upload secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpload {
    pub attachment_id: String,
    pub metadata: AttachmentUploadRequest,
    pub expires_at: u64,
    pub uploaded: bool,
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DiscardError {
    #[error("upload not found")]
    NotFound,
    #[error("upload belongs to another caller")]
    NotOwner,
    #[error("upload was sent")]
    Sent,
    #[error("upload was swept")]
    Swept,
    #[error("upload was discarded")]
    Discarded,
    #[error("upload could not be discarded")]
    Storage,
}

/// Why a PUT failed, with its HTTP status ([UploadError::status]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UploadError {
    /// A token that names no upload, a forged or expired one (404, as v1).
    #[error("not found")]
    NotFound,
    /// The body is not exactly `sizeBytes` (400).
    #[error("the body is not the size the upload was made for")]
    WrongSize,
    /// The body is past `sizeBytes` (413); reading stopped there.
    #[error("the body is larger than the upload")]
    TooLarge,
    /// Other bytes were uploaded under this attachment already (409).
    #[error("attachment already uploaded")]
    Conflict,
    /// [MAX_CONCURRENT_UPLOADS] uploads are streaming (503).
    #[error("busy")]
    Busy,
    #[error("the upload could not be stored")]
    Storage,
}

impl UploadError {
    pub fn status(self) -> u16 {
        match self {
            Self::NotFound => 404,
            Self::WrongSize => 400,
            Self::TooLarge => 413,
            Self::Conflict => 409,
            Self::Busy => 503,
            Self::Storage => 500,
        }
    }
}

/// Why `send_input` cannot send its attachments. Messages are fixed and never echo input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// v1 chatAttachment.ts:212.
    #[error("You can attach up to 100 files per message or question response.")]
    TooMany,
    /// v1 chatAttachment.ts:223.
    #[error(
        "Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once."
    )]
    ImagesTooLarge,
    /// v1 AttachmentClaims.ts:83.
    #[error("Duplicate attachment ids are not allowed.")]
    Duplicate,
    /// A blob or any other field other than the host's record of that thread's upload.
    #[error("an attachment does not match its upload")]
    Mismatch,
    /// A draft upload another thread's input bound already (C5-36: any other thread is refused).
    #[error("an attachment belongs to another thread")]
    OtherThread,
    /// No finished upload of that id on that thread.
    #[error("an attachment was not uploaded to this thread")]
    NotUploaded,
    #[error("the attachments could not be read")]
    Storage,
}

/// An input's attachments as the host recorded them, and the drafts this resolve bound to the
/// thread (to settle once the input is accepted or refused: [AttachmentUploads::settle_binding]).
#[derive(Debug, Default)]
pub struct Resolved {
    pub attachments: Vec<ChatAttachment>,
    pub bound: Vec<String>,
    /// The binding attempt of `bound` (0 when nothing was bound).
    pub attempt: u64,
    /// The thread's own uploads this resolve newly marked sent (none was sent before), for the
    /// input's key, at `marked_at`: undone with [AttachmentUploads::undo_sent] when the input is
    /// refused before its line is written.
    pub marked: Vec<String>,
    pub marked_at: u64,
}

/// What one sweep removed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SweepReport {
    pub uploads: usize,
    pub parts: usize,
}

/// The host's attachment uploads: records, the PUT and send-time resolution.
pub struct AttachmentUploads {
    threads_dir: PathBuf,
    drafts_dir: PathBuf,
    /// Where upload bodies stream ([PARTS_DIR]).
    parts_dir: PathBuf,
    assets: Arc<AssetService>,
    clock: Clock,
    /// One lock per thread for its record (never held while bytes stream).
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    slots: Arc<tokio::sync::Semaphore>,
    #[cfg(test)]
    publish_hold: Mutex<Option<SettleHold>>,
    /// Part files being written now: the sweep never removes one, however long it pauses (v1
    /// AttachmentFileLeases).
    active_parts: Arc<Mutex<HashSet<PathBuf>>>,
    /// One publish at a time per thread (review r2 P1 on 063401871b): the copy fallback's
    /// "nothing there yet, then move in" and its undo must not interleave with another upload's
    /// publish. Held only for the publish step, never while bytes stream. In-process only, which
    /// is enough because one host serves a data folder (the second-host refusal, core/mod.rs); an
    /// entry goes when its last publish ends.
    publish_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Drafts an input in this process is binding now, by draft id, with that input's key: a
    /// settle from the log (startup, sweep) leaves them alone.
    in_flight: Mutex<HashMap<String, u64>>,
    /// The next binding attempt id; starts at this run's clock in microseconds so ids do not repeat
    /// across restarts. A clock stepped back across a restart could in theory repeat one; startup
    /// settles every tentative binding before this run binds anything, so a repeat could only
    /// meet a binding that settle already handled (lane E check P3).
    next_attempt: std::sync::atomic::AtomicU64,
    /// Tests: refused settles wait here ([Self::hold_settles_for_tests]).
    settle_hold: Mutex<[Option<SettleHold>; 2]>,
    /// Tests: refuse the next input once its drafts are bound ([Self::refuse_next_bound_input_for_tests]).
    refuse_next: std::sync::atomic::AtomicBool,
    /// Tests: runs once after the next send marked uploads sent, before its input goes to the
    /// thread ([Self::after_next_mark_for_tests]).
    after_mark: Mutex<Option<AfterMark>>,
    /// Tests: where a binding stops ([Self::fail_binding_for_tests]).
    bind_failpoint: Mutex<Option<(BindStep, bool)>>,
    /// Tests: publish by copy as on a file system without hard links.
    force_copy: std::sync::atomic::AtomicBool,
    /// Tests: copies about to be moved in wait (at most a second) for a second one there.
    copy_rendezvous: Mutex<Option<Arc<Rendezvous>>>,
}

/// Tests: how many copies reached the move, and a wake for the ones waiting there.
type Rendezvous = (Mutex<usize>, std::sync::Condvar);
type AfterMark = Box<dyn FnOnce() + Send>;

/// Tests: a gate refused settles wait at ([AttachmentUploads::hold_settles_for_tests]).
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct SettleHold(Arc<(Mutex<HoldState>, std::sync::Condvar)>);

/// (released, waiting, finished).
type HoldState = (bool, usize, usize);

impl SettleHold {
    /// Settles waiting at the gate now.
    pub fn waiting(&self) -> usize {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .1
    }

    /// Settles that passed the gate and finished.
    pub fn done(&self) -> usize {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .2
    }

    pub fn release(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = true;
        self.0.1.notify_all();
    }

    fn wait(&self) {
        let mut state = self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.1 += 1;
        while !state.0 {
            state = self
                .0
                .1
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        state.1 -= 1;
    }

    fn finished(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .2 += 1;
    }
}

/// A part file being written, removed (file and entry) when dropped, published or not.
struct PartFile(PathBuf, Arc<Mutex<HashSet<PathBuf>>>);
impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        self.1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

fn image_mime(mime: AttachmentImageMimeType) -> &'static str {
    match mime {
        AttachmentImageMimeType::Gif => "image/gif",
        AttachmentImageMimeType::Jpeg => "image/jpeg",
        AttachmentImageMimeType::Png => "image/png",
        AttachmentImageMimeType::Webp => "image/webp",
    }
}

/// v1 packages/shared/src/image.ts GENERIC_MIME_TYPES and isSvgAttachment (:21-29).
fn is_svg(name: &str, mime: &str) -> bool {
    const GENERIC: [&str; 5] = [
        "application/octet-stream",
        "binary/octet-stream",
        "application/unknown",
        "video/mp2t",
        "video/vnd.dlna.mpeg-tts",
    ];
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    base == "image/svg+xml"
        || ((base.is_empty() || GENERIC.contains(&base.as_str()))
            && name.to_ascii_lowercase().ends_with(".svg"))
}

/// v1 attachmentStore.ts:49-56 attachmentFileExtension: the name's lower-case extension when it
/// is 1-10 letters or digits and not `.part`, else `.bin`.
fn file_extension(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let ext = match base.rfind('.') {
        Some(i) if i > 0 => base[i..].to_ascii_lowercase(),
        _ => String::new(),
    };
    let plain = ext.len() >= 2
        && ext.len() <= 11
        && ext[1..]
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if plain && ext != PART_SUFFIX {
        ext
    } else {
        ".bin".to_string()
    }
}

/// v1 imageMime.ts IMAGE_EXTENSION_BY_MIME_TYPE for the four types an upload may declare.
fn image_extension(mime: &str) -> &'static str {
    match mime {
        "image/gif" => ".gif",
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        _ => ".webp",
    }
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// `<threadId>.<attachmentId>.<64 hex>`; the thread id may hold dots, the other two never do.
fn parse_token(token: &str) -> Option<(ThreadId, String, String)> {
    let (rest, secret) = token.rsplit_once('.')?;
    let (thread, attachment) = rest.rsplit_once('.')?;
    let hex = secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && valid_attachment_id(attachment) && !thread.is_empty()).then(|| {
        (
            ThreadId::from(thread),
            attachment.to_string(),
            secret.to_string(),
        )
    })
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> std::io::Result<(u64, String)> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((size, hex(&hasher.finalize())))
}

impl AttachmentUploads {
    pub fn new(threads_dir: PathBuf, assets: Arc<AssetService>, clock: Clock) -> Self {
        let drafts_dir = threads_dir
            .parent()
            .map_or_else(|| PathBuf::from(DRAFTS_DIR), |d| d.join(DRAFTS_DIR));
        let parts_dir = threads_dir
            .parent()
            .map_or_else(|| PathBuf::from(PARTS_DIR), |d| d.join(PARTS_DIR));
        if assets.write_refusal().is_none() {
            Self::tighten_existing_storage(&threads_dir, &drafts_dir, &parts_dir);
        }
        Self {
            threads_dir,
            drafts_dir,
            parts_dir,
            assets,
            clock,
            locks: Mutex::new(HashMap::new()),
            slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_UPLOADS)),
            #[cfg(test)]
            publish_hold: Mutex::new(None),
            active_parts: Arc::default(),
            publish_locks: Mutex::new(HashMap::new()),
            force_copy: std::sync::atomic::AtomicBool::new(false),
            in_flight: Mutex::new(HashMap::new()),
            next_attempt: std::sync::atomic::AtomicU64::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(1, |d| d.as_micros() as u64),
            ),
            settle_hold: Mutex::new([None, None]),
            refuse_next: std::sync::atomic::AtomicBool::new(false),
            after_mark: Mutex::new(None),
            bind_failpoint: Mutex::new(None),
            copy_rendezvous: Mutex::new(None),
        }
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Tests only: publish by copy, as where hard links are not available.
    #[doc(hidden)]
    pub fn publish_by_copy_for_tests(&self) {
        self.force_copy
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Tests only: a copy about to be moved in waits, at most a second, until a second copy is
    /// there too, so two publishes that are not kept apart meet at that point every time.
    #[doc(hidden)]
    pub fn rendezvous_copy_publishes_for_tests(&self) {
        *self
            .copy_rendezvous
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::default());
    }

    fn copy_rendezvous(&self) {
        let Some(meet) = self
            .copy_rendezvous
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let (count, arrived) = &*meet;
        let mut n = count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target = (*n / 2 + 1) * 2;
        *n += 1;
        arrived.notify_all();
        let _ = arrived
            .wait_timeout_while(n, Duration::from_secs(1), |n| *n < target)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }

    /// Uploads streaming right now.
    pub fn uploads_in_progress(&self) -> usize {
        MAX_CONCURRENT_UPLOADS - self.slots.available_permits()
    }

    fn thread_lock(&self, thread_id: &ThreadId) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(thread_id.as_str().to_string())
            .or_default()
            .clone()
    }

    /// The thread folder, only when it is a plain existing folder.
    fn thread_dir(&self, thread_id: &ThreadId) -> Option<PathBuf> {
        let dir = if is_draft(thread_id) {
            self.drafts_dir.clone()
        } else {
            thread_folder(&self.threads_dir, thread_id)?
        };
        std::fs::symlink_metadata(&dir)
            .is_ok_and(|m| m.is_dir())
            .then_some(dir)
    }

    fn tighten_dir_regular_files(dir: &Path, suffix: Option<&str>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Some(ext) = suffix
                    && !entry.file_name().to_str().is_some_and(|n| n.ends_with(ext))
                {
                    continue;
                }
                super::tighten_existing_file(&entry.path());
            }
        }
    }

    fn tighten_thread_area(area_dir: &Path) {
        let uploads_dir = area_dir.join(UPLOADS_DIR);
        super::tighten_existing_dir(&uploads_dir);
        super::tighten_existing_file(&uploads_dir.join(RECORD_FILE));
        let blobs_dir = area_dir.join(BLOB_DIR);
        super::tighten_existing_dir(&blobs_dir);
        Self::tighten_dir_regular_files(&blobs_dir, None);
    }

    /// Tighten pre-existing upload/blob/parts directories and files created by older builds
    /// (which inherited umask `0755`/`0644`) to owner-only `0700`/`0600` on Unix.
    fn tighten_existing_storage(threads_dir: &Path, drafts_dir: &Path, parts_dir: &Path) {
        super::tighten_existing_dir(drafts_dir);
        Self::tighten_thread_area(drafts_dir);
        super::tighten_existing_dir(parts_dir);
        Self::tighten_dir_regular_files(parts_dir, Some(PART_SUFFIX));
        if let Ok(entries) = std::fs::read_dir(threads_dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with('.'))
                {
                    continue;
                }
                let path = entry.path();
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                    Self::tighten_thread_area(&path);
                }
            }
        }
    }

    fn read_record(thread_dir: &Path) -> Result<Record, ()> {
        let uploads_dir = thread_dir.join(UPLOADS_DIR);
        let path = uploads_dir.join(RECORD_FILE);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Record {
                    v: 1,
                    ..Record::default()
                });
            }
            Err(_) => return Err(()),
            Ok(m) if !m.is_file() => return Err(()),
            Ok(_) => {
                // Tighten legacy 0755/0644 uploads dir & record on load (matching phones.rs).
                super::tighten_existing_dir(&uploads_dir);
                super::tighten_existing_file(&path);
            }
        }
        let bytes = std::fs::read(&path).map_err(|_| ())?;
        let record: Record = serde_json::from_slice(&bytes).map_err(|_| ())?;
        // A record from a newer host is never rewritten by this one.
        if record.v != 1 {
            return Err(());
        }
        Ok(record)
    }

    /// The thread's uploads folder, made when missing (never the thread folder itself).
    fn uploads_dir(thread_dir: &Path) -> std::io::Result<PathBuf> {
        let dir = thread_dir.join(UPLOADS_DIR);
        if super::create_owner_only_dir(&dir)? {
            sync_dir(thread_dir)?;
        }
        Ok(dir)
    }

    /// Written whole (temp + rename) and synced, so a restart finds this or the previous record.
    fn write_record(thread_dir: &Path, record: &Record) -> Result<(), ()> {
        let dir = Self::uploads_dir(thread_dir).map_err(|_| ())?;
        let path = dir.join(RECORD_FILE);
        let tmp = dir.join(format!("{RECORD_FILE}.tmp-{:08x}", rand::random::<u32>()));
        let bytes = serde_json::to_vec(record).map_err(|_| ())?;
        let written = (|| {
            use std::io::Write;
            let mut f = super::create_owner_only_file(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &path)?;
            sync_dir(&dir)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(());
        }
        Ok(())
    }
}

/// A blob file name this module publishes (`<attachmentId><ext>`).
fn valid_blob_file(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// An unpublished copy's name in the blobs folder: a leading dot, so no blob path names it.
pub(super) const COPY_PREFIX: &str = ".upload-";

/// A copy where hard links are not available (v1 :203-224): written whole and synced under a
/// temporary name, then moved in only when nothing is there yet, so a crash never leaves part of
/// a file under the published name. True when this call made the file; false when one was there.
fn copy_exclusive(
    from: &Path,
    blobs: &Path,
    to: &Path,
    before_move: &dyn Fn(),
) -> Result<bool, UploadError> {
    let tmp = blobs.join(format!("{COPY_PREFIX}{:016x}.tmp", rand::random::<u64>()));
    let copied = (|| {
        let mut out = super::create_owner_only_file(&tmp)?;
        std::io::copy(&mut std::fs::File::open(from)?, &mut out)?;
        out.sync_all()
    })();
    let moved = copied.and_then(|()| {
        if std::fs::symlink_metadata(to).is_ok() {
            return Ok(false);
        }
        before_move();
        std::fs::rename(&tmp, to).map(|()| true)
    });
    let _ = std::fs::remove_file(&tmp);
    moved.map_err(|_| UploadError::Storage)
}

#[cfg(test)]
mod tests;
