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

mod forward;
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
    /// The input (its clientRequestId) whose send set `sent_at`, while that mark is still only
    /// that input's: a send refused before its line was written undoes its own marks with it
    /// ([AttachmentUploads::undo_sent]). Cleared when another input names the upload too, so the
    /// mark then stays for good (never cleared under a line that may name it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent_by_request: Option<String>,
    /// Swept unsent after [PENDING_ATTACHMENT_MAX_AGE_MS]: the bytes are gone, the key and its
    /// answer stay, so a resend still replays (an expired URL) or conflicts.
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
        self.0.0.lock().expect("hold").1
    }

    /// Settles that passed the gate and finished.
    pub fn done(&self) -> usize {
        self.0.0.lock().expect("hold").2
    }

    pub fn release(&self) {
        self.0.0.lock().expect("hold").0 = true;
        self.0.1.notify_all();
    }

    fn wait(&self) {
        let mut state = self.0.0.lock().expect("hold");
        state.1 += 1;
        while !state.0 {
            state = self.0.1.wait(state).expect("hold");
        }
        state.1 -= 1;
    }

    fn finished(&self) {
        self.0.0.lock().expect("hold").2 += 1;
    }
}

/// A part file being written, removed (file and entry) when dropped, published or not.
struct PartFile(PathBuf, Arc<Mutex<HashSet<PathBuf>>>);
impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        self.1.lock().expect("active parts").remove(&self.0);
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
        *self.copy_rendezvous.lock().expect("rendezvous") = Some(Arc::default());
    }

    fn copy_rendezvous(&self) {
        let Some(meet) = self.copy_rendezvous.lock().expect("rendezvous").clone() else {
            return;
        };
        let (count, arrived) = &*meet;
        let mut n = count.lock().expect("rendezvous");
        let target = (*n / 2 + 1) * 2;
        *n += 1;
        arrived.notify_all();
        let _ = arrived
            .wait_timeout_while(n, Duration::from_secs(1), |n| *n < target)
            .expect("rendezvous");
    }

    /// Uploads streaming right now.
    pub fn uploads_in_progress(&self) -> usize {
        MAX_CONCURRENT_UPLOADS - self.slots.available_permits()
    }

    fn thread_lock(&self, thread_id: &ThreadId) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .expect("upload locks")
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

    /// `create_attachment_upload_url`: a new upload, or the same answer again for a
    /// `clientRequestId` this thread already made one for (also after the URL expired).
    /// Without a thread, a draft upload in the host's draft area, bound later by the first input
    /// that names it.
    pub fn create(
        &self,
        thread_id: Option<&ThreadId>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        self.create_inner(thread_id, None, client_request_id, request)
    }

    pub fn create_for_caller(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        self.create_inner(Some(thread_id), Some(caller), client_request_id, request)
    }

    /// Every write into a thread's folder below runs under the store's write gate
    /// ([AssetService::gated]), taken first, before the uploads' own locks and the asset index
    /// lock, so the lock order stays fixed. The draft area is not a thread folder: no gate.
    fn create_inner(
        &self,
        thread_id: Option<&ThreadId>,
        caller: Option<&ThreadId>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        if let Some(id) = thread_id.filter(|id| !is_draft(id)) {
            return self
                .assets
                .gated(id, || {
                    self.create_unlocked(thread_id, caller, client_request_id, request)
                })
                .map_err(|refusal| match refusal {
                    GateRefusal::Missing => CreateError::ThreadNotFound,
                    GateRefusal::Refused => CreateError::Storage,
                })?;
        }
        // The draft area, by `None` or by the explicit sentinel id: the data folder's refusal
        // (review R2 delta P2).
        if self.assets.write_refusal().is_some() {
            return Err(CreateError::Storage);
        }
        self.create_unlocked(thread_id, caller, client_request_id, request)
    }

    fn create_unlocked(
        &self,
        thread_id: Option<&ThreadId>,
        caller: Option<&ThreadId>,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        let draft = draft_id();
        let thread_id = match thread_id {
            Some(id) => id,
            None => {
                // The draft area is in the data folder: nothing is made there when the thread
                // store refuses writes (review R2 P1-1).
                if self.assets.write_refusal().is_some() {
                    return Err(CreateError::Storage);
                }
                super::create_owner_only_dir(&self.drafts_dir).map_err(|_| CreateError::Storage)?;
                &draft
            }
        };
        let thread_dir = self.thread_dir(thread_id).ok_or(if is_draft(thread_id) {
            CreateError::Storage
        } else {
            CreateError::ThreadNotFound
        })?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let mut record = Self::read_record(&thread_dir).map_err(|_| CreateError::Storage)?;
        if let Some((id, upload)) = record
            .uploads
            .iter()
            .find(|(_, u)| u.client_request_id == client_request_id)
        {
            return if upload.request == request && upload.made_by.as_ref() == caller {
                Ok(upload.answer(thread_id, id))
            } else {
                Err(CreateError::Conflict)
            };
        }
        let (kind, name, mime_type, size_bytes) = match &request {
            AttachmentUploadRequest::Image {
                name,
                mime_type,
                size_bytes,
            } => ("image", name.clone(), image_mime(*mime_type), *size_bytes),
            AttachmentUploadRequest::File {
                name,
                mime_type,
                size_bytes,
            } => {
                // v1 AttachmentUpload.ts:88-91: an SVG file keeps an .svg name.
                let name =
                    if is_svg(name, mime_type) && !name.to_ascii_lowercase().ends_with(".svg") {
                        format!("{name}.svg")
                    } else {
                        name.clone()
                    };
                ("file", name, mime_type.as_str(), *size_bytes)
            }
        };
        let now = self.now();
        let attachment_id = crate::util::new_id("att");
        let upload = Upload {
            client_request_id: client_request_id.to_string(),
            made_by: caller.cloned(),
            discarded_at: None,
            request: request.clone(),
            kind: kind.to_string(),
            name,
            // v1 AttachmentClaims.ts:150: the MIME type is sent lower-case.
            mime_type: mime_type.to_ascii_lowercase(),
            size_bytes,
            token: crate::util::new_token(),
            created_at: now,
            expires_at: now + ATTACHMENT_UPLOAD_URL_TTL_MS,
            blob: None,
            sha256: None,
            uploaded_at: None,
            sent_at: None,
            sent_by_request: None,
            swept_at: None,
            bound_to: None,
            bound_at: None,
            binding: None,
        };
        let answer = upload.answer(thread_id, &attachment_id);
        record.v = 1;
        record.uploads.insert(attachment_id, upload);
        Self::write_record(&thread_dir, &record).map_err(|_| CreateError::Storage)?;
        Ok(answer)
    }

    /// List this caller's live, unsent claims.
    pub fn pending(&self, thread_id: &ThreadId, caller: &ThreadId) -> Vec<PendingUpload> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let Some(record) = self
            .thread_dir(thread_id)
            .and_then(|dir| Self::read_record(&dir).ok())
        else {
            return Vec::new();
        };
        record
            .uploads
            .into_iter()
            .filter_map(|(id, u)| {
                (u.made_by.as_ref() == Some(caller)
                    && u.sent_at.is_none()
                    && u.swept_at.is_none()
                    && u.discarded_at.is_none())
                .then_some(PendingUpload {
                    attachment_id: id,
                    metadata: u.request,
                    expires_at: u.expires_at,
                    uploaded: u.blob.is_some(),
                })
            })
            .collect()
    }

    /// Remove a caller's unsent upload while retaining its idempotency key.
    pub fn discard(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        attachment_id: &str,
    ) -> Result<(), DiscardError> {
        if is_draft(thread_id) {
            if self.assets.write_refusal().is_some() {
                return Err(DiscardError::Storage);
            }
            return self.discard_unlocked(thread_id, caller, attachment_id);
        }
        self.assets
            .gated(thread_id, || {
                self.discard_unlocked(thread_id, caller, attachment_id)
            })
            .map_err(|refusal| match refusal {
                GateRefusal::Missing => DiscardError::NotFound,
                GateRefusal::Refused => DiscardError::Storage,
            })?
    }

    fn discard_unlocked(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        attachment_id: &str,
    ) -> Result<(), DiscardError> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let dir = self.thread_dir(thread_id).ok_or(DiscardError::NotFound)?;
        let mut record = Self::read_record(&dir).map_err(|_| DiscardError::Storage)?;
        let u = record
            .uploads
            .get_mut(attachment_id)
            .ok_or(DiscardError::NotFound)?;
        if u.made_by.as_ref() != Some(caller) {
            return Err(DiscardError::NotOwner);
        }
        if u.sent_at.is_some() {
            return Err(DiscardError::Sent);
        }
        if u.swept_at.is_some() {
            return Err(DiscardError::Swept);
        }
        if u.discarded_at.is_some() {
            return Err(DiscardError::Discarded);
        }
        let name = Self::blob_name(attachment_id, u);
        if !valid_blob_file(&name) {
            return Err(DiscardError::Storage);
        }
        let blob = BlobRef {
            path: format!("{BLOB_DIR}/{name}"),
            size_bytes: u.size_bytes,
        };
        let blobs = dir.join(BLOB_DIR);
        match std::fs::symlink_metadata(&blobs) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(DiscardError::Storage),
        }
        match std::fs::remove_file(dir.join(&blob.path)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(DiscardError::Storage),
        }
        let path = self
            .assets
            .index_path(thread_id)
            .map_err(|_| DiscardError::Storage)?;
        let _index_guard = self.assets.index_lock.lock().expect("asset index");
        let mut index = AssetService::read_index(&path).map_err(|_| DiscardError::Storage)?;
        if index
            .attachments
            .get(attachment_id)
            .is_some_and(|entry| entry.blob == blob)
        {
            index.attachments.remove(attachment_id);
            AssetService::write_index(&path, &index).map_err(|_| DiscardError::Storage)?;
        }
        u.discarded_at = Some(self.now());
        u.blob = None;
        u.sha256 = None;
        Self::write_record(&dir, &record).map_err(|_| DiscardError::Storage)
    }

    /// The upload a token names, when the token is this upload's and has not expired.
    fn claim(&self, token: &str) -> Result<(ThreadId, String, Upload), UploadError> {
        let (thread_id, attachment_id, secret) = parse_token(token).ok_or(UploadError::NotFound)?;
        let thread_dir = self.thread_dir(&thread_id).ok_or(UploadError::NotFound)?;
        let lock = self.thread_lock(&thread_id);
        let _guard = lock.lock().expect("upload record");
        let record = Self::read_record(&thread_dir).map_err(|_| UploadError::Storage)?;
        let upload = record
            .uploads
            .get(&attachment_id)
            .filter(|u| {
                same_secret(&u.token, &secret)
                    && u.swept_at.is_none()
                    && u.discarded_at.is_none()
                    && u.bound_to.is_none()
                    && u.binding.is_none()
            })
            .ok_or(UploadError::NotFound)?;
        if upload.expires_at <= self.now() {
            return Err(UploadError::NotFound);
        }
        Ok((thread_id, attachment_id, upload.clone()))
    }

    /// `PUT /api/attachments/upload/{token}`: stream the body to a part file (no record or host
    /// lock held), stop as soon as it passes `sizeBytes`, then publish it into the thread's blobs
    /// without replacing anything (v1 AttachmentUpload.ts:141-248).
    pub async fn put(
        self: Arc<Self>,
        token: String,
        content_length: Option<u64>,
        body: axum::body::Body,
    ) -> Result<ChatAttachment, UploadError> {
        use futures_util::StreamExt;
        use sha2::Digest;
        use tokio::io::AsyncWriteExt;
        let this = self.clone();
        let (thread_id, attachment_id, upload) =
            tokio::task::spawn_blocking(move || this.claim(&token))
                .await
                .map_err(|_| UploadError::Storage)??;
        let size = upload.size_bytes;
        // v1 http.ts:671-680 checks a declared length first (v1 answers 400 for both sides).
        match content_length {
            Some(n) if n > size => return Err(UploadError::TooLarge),
            Some(n) if n < size => return Err(UploadError::WrongSize),
            _ => {}
        }
        let _slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| UploadError::Busy)?;
        if self.thread_dir(&thread_id).is_none() {
            return Err(UploadError::NotFound);
        }
        // Nothing is staged unless the write it is for would be accepted now (review R2 P1-2):
        // a thread upload passes that thread's own write gate (volume and hot-log identity, the
        // check publishing repeats under the gate); a draft, the data folder's refusal.
        {
            let this = self.clone();
            let thread_id = thread_id.clone();
            tokio::task::spawn_blocking(move || -> Result<(), UploadError> {
                if is_draft(&thread_id) {
                    return match this.assets.write_refusal() {
                        Some(_) => Err(UploadError::Storage),
                        None => Ok(()),
                    };
                }
                this.assets
                    .gated(&thread_id, || ())
                    .map_err(|refusal| match refusal {
                        GateRefusal::Missing => UploadError::NotFound,
                        GateRefusal::Refused => UploadError::Storage,
                    })
            })
            .await
            .map_err(|_| UploadError::Storage)??;
        }
        // The body streams into a part file outside every thread folder, with no lock held;
        // publishing moves it into the thread under the thread store's write gate.
        let (path, file) = {
            let parts_dir = self.parts_dir.clone();
            let attachment_id = attachment_id.clone();
            tokio::task::spawn_blocking(move || -> std::io::Result<(PathBuf, std::fs::File)> {
                super::create_owner_only_dir(&parts_dir)?;
                let path = parts_dir.join(format!(
                    "{attachment_id}.{:016x}{PART_SUFFIX}",
                    rand::random::<u64>()
                ));
                let file = super::create_owner_only_file(&path)?;
                Ok((path, file))
            })
            .await
            .map_err(|_| UploadError::Storage)?
            .map_err(|_| UploadError::Storage)?
        };
        self.active_parts
            .lock()
            .expect("active parts")
            .insert(path.clone());
        let part = PartFile(path, self.active_parts.clone());
        let mut file = tokio::fs::File::from_std(file);
        let mut hasher = sha2::Sha256::new();
        let mut received = 0u64;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| UploadError::WrongSize)?;
            received += chunk.len() as u64;
            if received > size {
                return Err(UploadError::TooLarge);
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|_| UploadError::Storage)?;
        }
        if received != size {
            return Err(UploadError::WrongSize);
        }
        file.sync_all().await.map_err(|_| UploadError::Storage)?;
        drop(file);
        let digest = hex(&hasher.finalize());
        tokio::task::spawn_blocking(move || {
            self.publish(&thread_id, &attachment_id, &upload, &part, &digest)
        })
        .await
        .map_err(|_| UploadError::Storage)?
    }

    /// The blob file an upload is published as: `<attachmentId><ext>` (v1's extension rules), the
    /// same name every time, so the sweep finds it even when a crash kept the record from naming it.
    fn blob_name(attachment_id: &str, upload: &Upload) -> String {
        let ext = if upload.kind == "image" {
            image_extension(&upload.mime_type).to_string()
        } else {
            file_extension(&upload.name)
        };
        format!("{attachment_id}{ext}")
    }

    /// The asset index type: safe media types (raster images, video, audio) are preserved for
    /// inline preview and playback (falling back to filename extension and magic-byte sniffing
    /// when the declared type is empty or generic `application/octet-stream`). Active documents
    /// (`text/html`, `image/svg+xml`) and other non-media uploads stay `application/octet-stream`
    /// so they download instead of opening as pages (P3-R review on a452dc8c367).
    fn index_mime(mime: &str, name: &str, path: &Path) -> &'static str {
        let detected = super::detect_safe_media_mime(mime, Some(name), None);
        if detected != "application/octet-stream" {
            return detected;
        }
        let base = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            base.as_str(),
            "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
        ) {
            return "application/octet-stream";
        }
        let mut header = [0u8; 64];
        let read = std::fs::File::open(path)
            .and_then(|mut f| f.read(&mut header))
            .unwrap_or(0);
        super::detect_safe_media_mime(mime, Some(name), Some(&header[..read]))
    }

    /// Publish the part file into the thread's blobs, then the asset index, then the record, so a
    /// record that names a blob always has its bytes and its index entry (a crash between steps
    /// leaves a blob the 24 h sweep finds by name, [Self::blob_name]).
    fn publish(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        upload: &Upload,
        part: &PartFile,
        digest: &str,
    ) -> Result<ChatAttachment, UploadError> {
        let key = thread_id.as_str().to_string();
        let publishing = self
            .publish_locks
            .lock()
            .expect("publish locks")
            .entry(key.clone())
            .or_default()
            .clone();
        let published = {
            let _publishing = publishing.lock().expect("publish");
            if is_draft(thread_id) {
                // Rechecked at publication: the draft area takes no write when the store refuses.
                if self.assets.write_refusal().is_some() {
                    Err(UploadError::Storage)
                } else {
                    self.publish_one(thread_id, attachment_id, upload, part, digest)
                }
            } else {
                self.assets
                    .gated(thread_id, || {
                        self.publish_one(thread_id, attachment_id, upload, part, digest)
                    })
                    .map_err(|refusal| match refusal {
                        GateRefusal::Missing => UploadError::NotFound,
                        GateRefusal::Refused => UploadError::Storage,
                    })
                    .and_then(|published| published)
            }
        };
        // The map keeps no entry for a thread nothing publishes to (review r2 check P3).
        let mut locks = self.publish_locks.lock().expect("publish locks");
        if Arc::strong_count(&publishing) == 2 {
            locks.remove(&key);
        }
        published
    }

    fn publish_one(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        upload: &Upload,
        part: &PartFile,
        digest: &str,
    ) -> Result<ChatAttachment, UploadError> {
        let thread_dir = self.thread_dir(thread_id).ok_or(UploadError::NotFound)?;
        let name = Self::blob_name(attachment_id, upload);
        let blobs = thread_dir.join(BLOB_DIR);
        if super::create_owner_only_dir(&blobs).map_err(|_| UploadError::Storage)? {
            sync_dir(&thread_dir).map_err(|_| UploadError::Storage)?;
        }
        let final_path = blobs.join(&name);
        // Publishing without replacement keeps an upload immutable (v1 :196-233): a hard link,
        // else an exclusive copy; a file already there must hold these very bytes.
        let linked = if self.force_copy.load(std::sync::atomic::Ordering::SeqCst) {
            Err(std::io::Error::other("publishing by copy"))
        } else {
            std::fs::hard_link(&part.0, &final_path)
        };
        let created = match linked {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => copy_exclusive(&part.0, &blobs, &final_path, &|| self.copy_rendezvous())?,
        };
        if !created {
            let same = std::fs::symlink_metadata(&final_path).is_ok_and(|m| m.is_file())
                && file_sha256(&final_path)
                    .is_ok_and(|(n, d)| n == upload.size_bytes && d == digest);
            if !same {
                return Err(UploadError::Conflict);
            }
            super::tighten_existing_file(&final_path);
        }
        sync_dir(&blobs).map_err(|_| UploadError::Storage)?;
        let blob = BlobRef {
            path: format!("{BLOB_DIR}/{name}"),
            size_bytes: upload.size_bytes,
        };
        let undo = |e: UploadError| {
            if created {
                let _ = std::fs::remove_file(&final_path);
            }
            e
        };
        // A draft has no asset index until a thread binds it.
        let indexed = !is_draft(thread_id);
        if indexed {
            let index_mime = Self::index_mime(&upload.mime_type, &upload.name, &final_path);
            self.assets
                .adopt_thread_blob(thread_id, attachment_id, index_mime, &blob, digest)
                .map_err(|e| {
                    undo(match e {
                        super::AssetError::Conflict => UploadError::Conflict,
                        super::AssetError::NotFound => UploadError::NotFound,
                        _ => UploadError::Storage,
                    })
                })?;
        }
        #[cfg(test)]
        if let Some(hold) = self.publish_hold.lock().expect("hold").clone() {
            hold.wait();
        }
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let forget = |e: UploadError| {
            if created && indexed {
                self.assets
                    .forget_thread_blob(thread_id, attachment_id, &blob);
            }
            undo(e)
        };
        let mut record =
            Self::read_record(&thread_dir).map_err(|_| forget(UploadError::Storage))?;
        // Swept, discarded, bound or binding while the bytes streamed: nothing to publish into.
        // Remove only what this PUT itself created (`created`): a file an earlier PUT of this
        // claim published belongs to that claim, which may be binding right now and whose only
        // copy it can be (lane E P1 on 29494311995). A tombstone needs nothing more: discard
        // already removed the earlier file and entry under the thread lock. The index entry goes
        // first (a file with no entry is never served), then the file. Both are best effort; a
        // failure is logged (attachment id and error kind only) and the sweep's tombstone repair
        // (its `swept_at || discarded_at` branch) retries both within one sweep interval.
        let Some(kept) = record.uploads.get_mut(attachment_id).filter(|u| {
            u.token == upload.token
                && u.swept_at.is_none()
                && u.discarded_at.is_none()
                && u.bound_to.is_none()
                && u.binding.is_none()
        }) else {
            if created {
                if indexed
                    && let Err(kind) =
                        self.assets
                            .try_forget_thread_blob(thread_id, attachment_id, &blob)
                {
                    tracing::warn!(
                        attachment_id,
                        error = kind,
                        "late upload cleanup could not drop the index entry; the sweep retries"
                    );
                }
                match std::fs::remove_file(&final_path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => tracing::warn!(
                        attachment_id,
                        error = ?e.kind(),
                        "late upload cleanup could not remove the file; the sweep retries"
                    ),
                }
            }
            return Err(UploadError::NotFound);
        };
        match &kept.sha256 {
            Some(kept_digest) if kept_digest != digest => Err(UploadError::Conflict),
            Some(_) => kept.attachment(attachment_id).ok_or(UploadError::Storage),
            None => {
                kept.blob = Some(blob.clone());
                kept.sha256 = Some(digest.to_string());
                kept.uploaded_at = Some(self.now());
                let attachment = kept.attachment(attachment_id);
                Self::write_record(&thread_dir, &record)
                    .map_err(|_| forget(UploadError::Storage))?;
                attachment.ok_or(UploadError::Storage)
            }
        }
    }

    /// `send_input`'s and `start_thread`'s attachments as the host recorded them. Each must be a
    /// finished upload of this thread, or a draft upload no other thread holds (finally or
    /// tentatively), named as its PUT answered it (the `blob` may be left out), with its bytes
    /// still there. Without a thread (a `start_thread` checked before its thread exists) only free
    /// drafts qualify, and nothing is marked. With `mark` (and the input's `key`, its
    /// clientRequestId), own uploads are recorded as sent and each draft is bound to this thread
    /// tentatively, for this input: the draft record first, then the bytes into the thread's
    /// blobs, its asset index and its record. The binding is final only once that input's line is
    /// in the thread's log ([Self::settle_binding]); a draft tentatively bound to this thread by
    /// an earlier input (a retry, or a resend after a refusal or a crash) is taken over by this
    /// one. Never reads the log, so it can run under the host's command lock.
    pub fn resolve_for_send(
        &self,
        thread_id: Option<&ThreadId>,
        sent: &[ChatAttachment],
        mark: bool,
        key: Option<&str>,
    ) -> Result<Resolved, ResolveError> {
        // Only a marking resolve writes (the thread's record, blobs and index).
        if let (true, Some(id)) = (
            mark && !sent.is_empty(),
            thread_id.filter(|id| !is_draft(id)),
        ) {
            return self
                .assets
                .gated(id, || self.resolve_unlocked(thread_id, sent, mark, key))
                .map_err(|refusal| match refusal {
                    GateRefusal::Missing => ResolveError::NotUploaded,
                    GateRefusal::Refused => ResolveError::Storage,
                })?;
        }
        self.resolve_unlocked(thread_id, sent, mark, key)
    }

    fn resolve_unlocked(
        &self,
        thread_id: Option<&ThreadId>,
        sent: &[ChatAttachment],
        mark: bool,
        key: Option<&str>,
    ) -> Result<Resolved, ResolveError> {
        if sent.is_empty() {
            return Ok(Resolved::default());
        }
        if sent.len() > ATTACHMENTS_PER_INPUT_MAX {
            return Err(ResolveError::TooMany);
        }
        let mut ids = std::collections::HashSet::new();
        if !sent.iter().all(|a| ids.insert(a.id.as_str())) {
            return Err(ResolveError::Duplicate);
        }
        // v1 counts an attachment of type image or of a supported image type.
        let image_bytes: u64 = sent
            .iter()
            .filter(|a| {
                a.kind == ChatAttachmentType::Image
                    || matches!(
                        a.mime_type.to_ascii_lowercase().as_str(),
                        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
                    )
            })
            .map(|a| a.size_bytes)
            .fold(0u64, u64::saturating_add);
        if image_bytes > ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX {
            return Err(ResolveError::ImagesTooLarge);
        }
        let draft = draft_id();
        // Lock order: the draft area, then the thread (nothing takes two threads' locks).
        let draft_lock = self.thread_lock(&draft);
        let _draft_guard = draft_lock.lock().expect("upload record");
        let thread_lock = thread_id.map(|t| self.thread_lock(t));
        let _thread_guard = thread_lock
            .as_ref()
            .map(|l| l.lock().expect("upload record"));
        let thread_dir = match thread_id {
            Some(t) => Some(self.thread_dir(t).ok_or(ResolveError::NotUploaded)?),
            None => None,
        };
        let mut record = match &thread_dir {
            Some(dir) => Self::read_record(dir).map_err(|_| ResolveError::Storage)?,
            None => Record::default(),
        };
        let drafts_dir = self.thread_dir(&draft);
        let mut drafts: Option<Record> = None;
        let mine = |t: &ThreadId| Some(t) == thread_id;
        let mut out = Vec::with_capacity(sent.len());
        let mut to_bind: Vec<String> = Vec::new();
        for given in sent {
            let own = record.uploads.get(&given.id);
            // A thread's own upload, minted for it (a draft's entry carries no key or token).
            let minted_here =
                own.is_some_and(|u| !u.client_request_id.is_empty() || !u.token.is_empty());
            let (host, dir) = if let (true, Some(dir)) = (minted_here, &thread_dir) {
                let host = own
                    .and_then(|u| u.attachment(&given.id))
                    .ok_or(ResolveError::NotUploaded)?;
                (host, dir.clone())
            } else {
                let Some(drafts_dir) = &drafts_dir else {
                    return Err(ResolveError::NotUploaded);
                };
                if drafts.is_none() {
                    drafts =
                        Some(Self::read_record(drafts_dir).map_err(|_| ResolveError::Storage)?);
                }
                let upload = drafts
                    .as_ref()
                    .and_then(|r| r.uploads.get(&given.id))
                    .ok_or(ResolveError::NotUploaded)?;
                match (&upload.bound_to, &upload.binding) {
                    // Finally bound to another thread, or tentatively to another input's thread
                    // (refused until that binding is settled and frees it).
                    (Some(bound), _) if !mine(bound) => return Err(ResolveError::OtherThread),
                    (_, Some(binding)) if !mine(&binding.thread) => {
                        return Err(ResolveError::OtherThread);
                    }
                    // This thread's for good: its own entry.
                    (Some(_), None) => {
                        let (Some(host), Some(dir)) =
                            (own.and_then(|u| u.attachment(&given.id)), &thread_dir)
                        else {
                            return Err(ResolveError::NotUploaded);
                        };
                        (host, dir.clone())
                    }
                    // Free, or tentatively this thread's: bound (again) by this input.
                    _ => {
                        let host = upload
                            .attachment(&given.id)
                            .ok_or(ResolveError::NotUploaded)?;
                        to_bind.push(given.id.clone());
                        (host, drafts_dir.clone())
                    }
                }
            };
            // The bytes must still be there, a plain file of the recorded size (v1
            // AttachmentClaims.ts:141-157), or the input would name bytes no engine can read.
            let present = host.blob.as_ref().is_some_and(|b| {
                b.path
                    .strip_prefix("blobs/")
                    .filter(|n| valid_blob_file(n))
                    .and_then(|n| std::fs::symlink_metadata(dir.join(BLOB_DIR).join(n)).ok())
                    .is_some_and(|m| m.is_file() && m.len() == b.size_bytes)
            });
            if !present {
                return Err(ResolveError::NotUploaded);
            }
            let same = given.kind == host.kind
                && given.name == host.name
                && given.mime_type == host.mime_type
                && given.size_bytes == host.size_bytes
                && given
                    .blob
                    .as_ref()
                    .is_none_or(|b| Some(b) == host.blob.as_ref());
            if !same {
                return Err(ResolveError::Mismatch);
            }
            out.push(host);
        }
        let (true, Some(thread_id), Some(thread_dir), Some(key)) =
            (mark, thread_id, &thread_dir, key)
        else {
            return Ok(Resolved {
                attachments: out,
                ..Resolved::default()
            });
        };
        let now = self.now();
        let attempt = self
            .next_attempt
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let (false, Some(drafts_dir), Some(drafts)) =
            (to_bind.is_empty(), &drafts_dir, drafts.as_mut())
        {
            {
                let mut in_flight = self.in_flight.lock().expect("in flight");
                for id in &to_bind {
                    in_flight.insert(id.clone(), attempt);
                }
            }
            match self.bind(
                thread_id,
                thread_dir,
                drafts_dir,
                drafts,
                &mut record,
                &to_bind,
                key,
                attempt,
                now,
            ) {
                Ok(()) => {}
                Err(BindFailed::Crashed) => return Err(ResolveError::Storage),
                Err(BindFailed::Undo) => {
                    // A storage error before the input: undone at once (the draft is free again).
                    self.undo_binding(thread_id, thread_dir, drafts_dir, &to_bind, key, attempt);
                    let mut in_flight = self.in_flight.lock().expect("in flight");
                    for id in &to_bind {
                        in_flight.remove(id);
                    }
                    return Err(ResolveError::Storage);
                }
            }
        }
        let mut changed = false;
        let mut marked = Vec::new();
        for given in sent {
            let Some(upload) = record.uploads.get_mut(&given.id) else {
                continue;
            };
            if upload.sent_at.is_none() {
                upload.sent_at = Some(now);
                upload.sent_by_request = Some(key.to_string());
                marked.push(given.id.clone());
                changed = true;
            } else if upload
                .sent_by_request
                .as_deref()
                .is_some_and(|by| by != key)
            {
                // A second input names it while the first's mark is still undoable: either may
                // be the one whose line is written, so the mark stays for good.
                upload.sent_by_request = None;
                changed = true;
            }
        }
        if changed {
            Self::write_record(thread_dir, &record).map_err(|_| ResolveError::Storage)?;
        }
        Ok(Resolved {
            attachments: out,
            bound: to_bind,
            attempt,
            marked,
            marked_at: now,
        })
    }

    /// Undo the sent marks [Self::resolve_for_send] made for the input `key` (`ids` and `at`
    /// from its [Resolved]), once that input was refused before its line was written: each upload
    /// whose mark is still exactly that input's (same time, same key, no other input named it
    /// since) is pending again, so it is listed, discardable and swept as before. Any other mark
    /// stays. The thread's upload lock only (lock order unchanged).
    pub fn undo_sent(&self, thread_id: &ThreadId, ids: &[String], key: &str, at: u64) {
        if ids.is_empty() {
            return;
        }
        if self
            .assets
            .gated(thread_id, || {
                self.undo_sent_unlocked(thread_id, ids, key, at)
            })
            .is_err()
        {
            tracing::warn!(thread = %thread_id, "refused send kept its sent marks: write refused");
        }
    }

    fn undo_sent_unlocked(&self, thread_id: &ThreadId, ids: &[String], key: &str, at: u64) {
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let Some(dir) = self.thread_dir(thread_id) else {
            return;
        };
        let Ok(mut record) = Self::read_record(&dir) else {
            tracing::warn!(thread = %thread_id, "refused send kept its sent marks: record unreadable");
            return;
        };
        let mut changed = false;
        for id in ids {
            if let Some(upload) = record.uploads.get_mut(id)
                && upload.sent_at == Some(at)
                && upload.sent_by_request.as_deref() == Some(key)
            {
                upload.sent_at = None;
                upload.sent_by_request = None;
                changed = true;
            }
        }
        if changed && Self::write_record(&dir, &record).is_err() {
            tracing::warn!(thread = %thread_id, "refused send kept its sent marks: record not written");
        }
    }

    /// Steps of a binding, for [Self::fail_binding_for_tests].
    fn failpoint(&self, step: BindStep) -> Result<(), BindFailed> {
        match *self.bind_failpoint.lock().expect("failpoint") {
            Some((at, crash)) if at == step => Err(if crash {
                BindFailed::Crashed
            } else {
                BindFailed::Undo
            }),
            _ => Ok(()),
        }
    }

    /// The tentative binding of [Self::resolve_for_send]: the draft record (binding), then each
    /// draft's bytes into the thread's blobs under the same name (same blob ref), its asset
    /// index, and the thread record (sent; the token and key stay with the draft).
    #[allow(clippy::too_many_arguments)]
    fn bind(
        &self,
        thread_id: &ThreadId,
        thread_dir: &Path,
        drafts_dir: &Path,
        drafts: &mut Record,
        record: &mut Record,
        to_bind: &[String],
        key: &str,
        attempt: u64,
        now: u64,
    ) -> Result<(), BindFailed> {
        for id in to_bind {
            if let Some(upload) = drafts.uploads.get_mut(id) {
                upload.binding = Some(Binding {
                    thread: thread_id.clone(),
                    key: key.to_string(),
                    at: now,
                    attempt,
                });
            }
        }
        Self::write_record(drafts_dir, drafts).map_err(|_| BindFailed::Undo)?;
        self.failpoint(BindStep::AfterMark)?;
        for id in to_bind {
            let Some(upload) = drafts.uploads.get(id).cloned() else {
                return Err(BindFailed::Undo);
            };
            let (Some(blob), Some(digest)) = (upload.blob.clone(), upload.sha256.clone()) else {
                return Err(BindFailed::Undo);
            };
            let name = Self::blob_name(id, &upload);
            Self::link_blob(
                &drafts_dir.join(BLOB_DIR).join(&name),
                thread_dir,
                &name,
                &digest,
            )
            .map_err(|_| BindFailed::Undo)?;
            self.failpoint(BindStep::AfterLink)?;
            let index_mime = Self::index_mime(
                &upload.mime_type,
                &upload.name,
                &thread_dir.join(BLOB_DIR).join(&name),
            );
            self.assets
                .adopt_thread_blob(thread_id, id, index_mime, &blob, &digest)
                .map_err(|_| BindFailed::Undo)?;
            self.failpoint(BindStep::AfterIndex)?;
            let mut entry = upload;
            entry.client_request_id.clear();
            entry.token.clear();
            entry.bound_to = None;
            entry.bound_at = None;
            entry.binding = None;
            entry.sent_at = Some(now);
            record.uploads.insert(id.clone(), entry);
        }
        Self::write_record(thread_dir, record).map_err(|_| BindFailed::Undo)?;
        self.failpoint(BindStep::AfterRecord)
    }

    /// Undo a tentative binding of these drafts to this thread for this input: the thread's
    /// entries (only those a binding made), their asset index entries and linked blobs, then the
    /// drafts' binding (only while it is still this input's). Each step is a no-op once done, so a
    /// crash part way is finished by the next settle.
    fn undo_binding(
        &self,
        thread_id: &ThreadId,
        thread_dir: &Path,
        drafts_dir: &Path,
        ids: &[String],
        key: &str,
        attempt: u64,
    ) {
        let Ok(mut drafts) = Self::read_record(drafts_dir) else {
            return;
        };
        let ours: Vec<&String> = ids
            .iter()
            .filter(|id| {
                drafts.uploads.get(*id).is_some_and(|u| {
                    u.bound_to.is_none()
                        && u.binding.as_ref().is_some_and(|b| {
                            &b.thread == thread_id && b.key == key && b.attempt == attempt
                        })
                })
            })
            .collect();
        if ours.is_empty() {
            return;
        }
        let Ok(mut record) = Self::read_record(thread_dir) else {
            return;
        };
        let mut undone = Vec::new();
        for id in &ours {
            if let Some(entry) = record.uploads.get(*id)
                && entry.client_request_id.is_empty()
                && entry.token.is_empty()
                && let Some(entry) = record.uploads.remove(*id)
            {
                undone.push(((*id).clone(), entry));
            }
        }
        if !undone.is_empty() && Self::write_record(thread_dir, &record).is_err() {
            return;
        }
        for id in &ours {
            let Some(upload) = drafts.uploads.get(*id) else {
                continue;
            };
            let name = Self::blob_name(id, upload);
            if let Some(blob) = &upload.blob {
                self.assets.forget_thread_blob(thread_id, id, blob);
            }
            if valid_blob_file(&name) {
                let _ = std::fs::remove_file(thread_dir.join(BLOB_DIR).join(name));
            }
        }
        for id in ours {
            if let Some(upload) = drafts.uploads.get_mut(id) {
                upload.binding = None;
            }
        }
        let _ = Self::write_record(drafts_dir, &drafts);
    }

    /// Settle the drafts the input `key` bound to this thread (`bound` from
    /// [Self::resolve_for_send]), given whether that input's line is in the thread's log (the
    /// caller reads it, never under the host's command lock): written, the binding is final and
    /// the draft area's copy goes; not written, the binding is undone, so the draft is free (v1
    /// releaseClaimedAttachments, AttachmentClaims.ts:52-75). A draft another input has taken
    /// over since is left alone.
    pub fn settle_binding(
        &self,
        thread_id: &ThreadId,
        bound: &[String],
        key: &str,
        attempt: u64,
        written: bool,
    ) {
        if bound.is_empty() {
            return;
        }
        let draft = draft_id();
        let hold = self.settle_hold.lock().expect("hold")[usize::from(written)].clone();
        if let Some(hold) = &hold {
            hold.wait();
        }
        let settle = || {
            let draft_lock = self.thread_lock(&draft);
            let _draft_guard = draft_lock.lock().expect("upload record");
            let Some(drafts_dir) = self.thread_dir(&draft) else {
                return;
            };
            if written {
                if self.failpoint(BindStep::BeforeFinalize).is_err() {
                    return;
                }
                let Ok(mut drafts) = Self::read_record(&drafts_dir) else {
                    return;
                };
                let now = self.now();
                let mut finished = Vec::new();
                for id in bound {
                    if let Some(upload) = drafts.uploads.get_mut(id)
                        && upload.binding.as_ref().is_some_and(|b| {
                            &b.thread == thread_id && b.key == key && b.attempt == attempt
                        })
                    {
                        upload.binding = None;
                        upload.bound_to = Some(thread_id.clone());
                        upload.bound_at = Some(now);
                        finished.push((id.clone(), Self::blob_name(id, upload)));
                    }
                }
                if finished.is_empty() || Self::write_record(&drafts_dir, &drafts).is_err() {
                    return;
                }
                for (_, name) in finished {
                    if valid_blob_file(&name) {
                        let _ = std::fs::remove_file(drafts_dir.join(BLOB_DIR).join(name));
                    }
                }
                return;
            }
            let thread_lock = self.thread_lock(thread_id);
            let _thread_guard = thread_lock.lock().expect("upload record");
            if let Some(thread_dir) = self.thread_dir(thread_id) {
                self.undo_binding(thread_id, &thread_dir, &drafts_dir, bound, key, attempt);
            }
        };
        if self.assets.write_refusal().is_some() {
            // The data folder takes no write (the draft area included); a later settle retries.
            tracing::warn!(thread = %thread_id, "binding not settled: the thread store refuses writes");
        } else if written {
            // Only the draft area is written.
            settle();
        } else {
            // Undoing writes the thread's record, blobs and index: under its write gate. A thread
            // that is gone has nothing to undo there (the draft area is still freed).
            match self.assets.gated(thread_id, settle) {
                Ok(()) => {}
                Err(GateRefusal::Missing) => settle(),
                Err(GateRefusal::Refused) => {
                    tracing::warn!(thread = %thread_id, "binding not undone: write refused; a later settle retries");
                }
            }
        }
        {
            let mut in_flight = self.in_flight.lock().expect("in flight");
            for id in bound {
                if in_flight.get(id).is_some_and(|a| *a == attempt) {
                    in_flight.remove(id);
                }
            }
        }
        if let Some(hold) = hold {
            hold.finished();
        }
    }

    /// Tentative bindings no input in this process is binding now (left by a crash, or by a
    /// refused input whose settle has not run), at least `older_than_ms` old: (thread, input key,
    /// draft ids), for the caller to settle from the thread's log.
    pub fn tentative_bindings(
        &self,
        older_than_ms: Option<u64>,
    ) -> Vec<(ThreadId, String, u64, Vec<String>)> {
        let draft = draft_id();
        let draft_lock = self.thread_lock(&draft);
        let _draft_guard = draft_lock.lock().expect("upload record");
        let Some(record) = self
            .thread_dir(&draft)
            .and_then(|d| Self::read_record(&d).ok())
        else {
            return Vec::new();
        };
        let now = self.now();
        let in_flight = self.in_flight.lock().expect("in flight").clone();
        let mut out: Vec<(ThreadId, String, u64, Vec<String>)> = Vec::new();
        for (id, upload) in &record.uploads {
            let Some(binding) = &upload.binding else {
                continue;
            };
            if in_flight.contains_key(id)
                || older_than_ms.is_some_and(|age| now.saturating_sub(binding.at) < age)
            {
                continue;
            }
            match out.iter_mut().find(|(t, k, a, _)| {
                t == &binding.thread && k == &binding.key && *a == binding.attempt
            }) {
                Some((_, _, _, ids)) => ids.push(id.clone()),
                None => out.push((
                    binding.thread.clone(),
                    binding.key.clone(),
                    binding.attempt,
                    vec![id.clone()],
                )),
            }
        }
        out
    }

    // The test hooks below (failpoints, settle holds, a forced refusal) are compiled into the host
    // as doc(hidden) methods; each costs one uncontended check when unset. A test-hooks feature can
    // take them out of release builds later (lane E check P3).

    /// Tests only: settles of refused (`written` false) or accepted (true) inputs wait until the
    /// returned hold is released.
    #[doc(hidden)]
    pub fn hold_settles_for_tests(&self, written: bool) -> SettleHold {
        let hold = SettleHold::default();
        self.settle_hold.lock().expect("hold")[usize::from(written)] = Some(hold.clone());
        hold
    }

    /// Tests only: the next input that binds drafts is refused (passing, so the same key runs
    /// again) right after the binding, as an engine or actor refusal would.
    #[doc(hidden)]
    pub fn refuse_next_bound_input_for_tests(&self) {
        self.refuse_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn take_refusal_for_tests(&self) -> bool {
        self.refuse_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// Tests only: run `f` once, after the next send marked this thread's uploads sent and
    /// before its input reaches the thread's actor (to end the calling run in between, or to make
    /// the input's write fail).
    #[doc(hidden)]
    pub fn after_next_mark_for_tests(&self, f: impl FnOnce() + Send + 'static) {
        *self.after_mark.lock().expect("after mark") = Some(Box::new(f));
    }

    pub fn run_after_mark_for_tests(&self) {
        let f = self.after_mark.lock().expect("after mark").take();
        if let Some(f) = f {
            f();
        }
    }

    /// Tests only: make the next bindings stop at `step`, as a crash would there (`crash`: nothing
    /// undone, as if the process died) or as a storage error would (undone at once).
    #[doc(hidden)]
    pub fn fail_binding_for_tests(&self, step: Option<(BindStep, bool)>) {
        *self.bind_failpoint.lock().expect("failpoint") = step;
    }

    /// A draft's bytes into a thread's blobs under the same name, without replacing anything: a
    /// hard link, else an exclusive copy; a file already there (a binding a crash cut short) must
    /// hold these very bytes.
    fn link_blob(
        from: &Path,
        thread_dir: &Path,
        name: &str,
        digest: &str,
    ) -> Result<(), ResolveError> {
        let blobs = thread_dir.join(BLOB_DIR);
        if super::create_owner_only_dir(&blobs).map_err(|_| ResolveError::Storage)? {
            sync_dir(thread_dir).map_err(|_| ResolveError::Storage)?;
        }
        if !valid_blob_file(name) {
            return Err(ResolveError::Storage);
        }
        let to = blobs.join(name);
        let created = match std::fs::hard_link(from, &to) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => {
                copy_exclusive(from, &blobs, &to, &|| {}).map_err(|_| ResolveError::Storage)?
            }
        };
        if !created {
            let same = std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_file())
                && file_sha256(&to).is_ok_and(|(_, d)| d == digest);
            if !same {
                return Err(ResolveError::Storage);
            }
        }
        super::tighten_existing_file(&to);
        sync_dir(&blobs).map_err(|_| ResolveError::Storage)
    }

    /// Remove uploads no input named once [PENDING_ATTACHMENT_MAX_AGE_MS] passed (record, blob
    /// and asset index entry), and part files older than [PARTIAL_UPLOAD_MAX_AGE_MS]. Reads only
    /// the threads that have an uploads folder. A sent upload is never removed.
    pub fn sweep(&self) -> SweepReport {
        let mut report = SweepReport::default();
        // A data folder whose thread store refuses writes (read-only) is not swept at all: no
        // upload record, blob, draft or part file is rewritten or removed (review R2 P1-1).
        if self.assets.write_refusal().is_some() {
            return report;
        }
        let Ok(entries) = std::fs::read_dir(&self.threads_dir) else {
            return report;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let uploads = entry.path().join(UPLOADS_DIR);
            if !std::fs::symlink_metadata(&uploads).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let swept = self.sweep_thread(&ThreadId::from(name.as_str()));
            report.uploads += swept.uploads;
            report.parts += swept.parts;
        }
        let swept = self.sweep_thread(&draft_id());
        report.uploads += swept.uploads;
        report.parts += swept.parts;
        report.parts += self.sweep_parts();
        report
    }

    /// Part files in [PARTS_DIR] no upload is streaming into, older than
    /// [PARTIAL_UPLOAD_MAX_AGE_MS] (a body cut off by a crash). Not a thread folder: no gate.
    fn sweep_parts(&self) -> usize {
        let now = self.now();
        let active = self.active_parts.lock().expect("active parts").clone();
        let Ok(entries) = std::fs::read_dir(&self.parts_dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            if meta.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(PART_SUFFIX))
                && !active.contains(&path)
                && now.saturating_sub(modified) >= PARTIAL_UPLOAD_MAX_AGE_MS
                && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    fn sweep_thread(&self, thread_id: &ThreadId) -> SweepReport {
        if is_draft(thread_id) {
            return self.sweep_thread_unlocked(thread_id);
        }
        self.assets
            .gated(thread_id, || self.sweep_thread_unlocked(thread_id))
            .unwrap_or_default()
    }

    fn sweep_thread_unlocked(&self, thread_id: &ThreadId) -> SweepReport {
        let mut report = SweepReport::default();
        let Some(thread_dir) = self.thread_dir(thread_id) else {
            return report;
        };
        let now = self.now();
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let blobs = thread_dir.join(BLOB_DIR);
        let blobs_real = std::fs::symlink_metadata(&blobs).is_ok_and(|m| m.is_dir());
        if let Ok(mut record) = Self::read_record(&thread_dir) {
            let mut swept = Vec::new();
            // A bound draft is finished once its thread's record holds it (the binding wrote it
            // last) and its own copy is gone; a swept one once its copy is gone.
            let thread_holds = |id: &str, bound: &ThreadId| -> bool {
                let Some(dir) = self.thread_dir(bound) else {
                    return false;
                };
                // Lock order: the draft area (held here), then the thread.
                let lock = self.thread_lock(bound);
                let _guard = lock.lock().expect("upload record");
                Self::read_record(&dir)
                    .is_ok_and(|r| r.uploads.get(id).is_some_and(|u| u.blob.is_some()))
            };
            let copy_gone = |id: &str, upload: &Upload| {
                std::fs::symlink_metadata(blobs.join(Self::blob_name(id, upload))).is_err()
            };
            let before = record.uploads.len();
            if is_draft(thread_id) {
                // A draft's record goes a while after it was bound or swept (DRAFT_RECORD_KEEP_MS),
                // and only once nothing is left to finish (review r1 P2 on f4a969b03e).
                record.uploads.retain(|id, u| {
                    let old = u
                        .bound_at
                        .or(u.swept_at)
                        .is_some_and(|at| now.saturating_sub(at) >= DRAFT_RECORD_KEEP_MS);
                    let done = u.binding.is_none()
                        && copy_gone(id, u)
                        && (u.swept_at.is_some()
                            || u.bound_to.as_ref().is_some_and(|t| thread_holds(id, t)));
                    !(old && done)
                });
            }
            let pruned = record.uploads.len() != before;
            for (id, upload) in record.uploads.iter_mut() {
                // A bound draft's copy, once its thread's record holds the upload and the input
                // that bound it is long settled ([Self::settle_binding] removes it at once when
                // that input was accepted; review r1 P1 on f4a969b03e: never before the thread
                // has it, or an interrupted binding could not be finished).
                // A binding still tentative keeps everything until it is settled.
                if upload.binding.is_some() {
                    continue;
                }
                if let Some(bound) = upload.bound_to.clone() {
                    let name = Self::blob_name(id, upload);
                    let settled = upload
                        .bound_at
                        .is_some_and(|at| now.saturating_sub(at) >= PARTIAL_UPLOAD_MAX_AGE_MS);
                    if settled && blobs_real && valid_blob_file(&name) && thread_holds(id, &bound) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    continue;
                }
                // A tombstone whose cleanup a crash or a failed removal cut short: again (review
                // r2 P2 on 063401871b). Both steps are no-ops once done.
                if upload.swept_at.is_some() || upload.discarded_at.is_some() {
                    let name = Self::blob_name(id, upload);
                    self.assets.forget_thread_blob(
                        thread_id,
                        id,
                        &BlobRef {
                            path: format!("{BLOB_DIR}/{name}"),
                            size_bytes: upload.size_bytes,
                        },
                    );
                    if blobs_real && valid_blob_file(&name) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    continue;
                }
                if upload.sent_at.is_some()
                    || now.saturating_sub(upload.since()) < PENDING_ATTACHMENT_MAX_AGE_MS
                {
                    continue;
                }
                // The blob by its fixed name, also when a crash kept the record from naming it.
                let name = Self::blob_name(id, upload);
                let blob = BlobRef {
                    path: format!("{BLOB_DIR}/{name}"),
                    size_bytes: upload.size_bytes,
                };
                upload.blob = None;
                upload.sha256 = None;
                upload.swept_at = Some(now);
                swept.push((id.clone(), name, blob));
            }
            // The record first: a blob is removed only once nothing can resolve it.
            if (pruned || !swept.is_empty()) && Self::write_record(&thread_dir, &record).is_ok() {
                for (id, name, blob) in swept {
                    self.assets.forget_thread_blob(thread_id, &id, &blob);
                    if blobs_real && valid_blob_file(&name) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    report.uploads += 1;
                }
            }
        }
        let active = self.active_parts.lock().expect("active parts").clone();
        let stale = |path: &Path| {
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                return false;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            meta.is_file()
                && !active.contains(path)
                && now.saturating_sub(modified) >= PARTIAL_UPLOAD_MAX_AGE_MS
        };
        if let Ok(entries) = std::fs::read_dir(thread_dir.join(UPLOADS_DIR)) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_str().is_some_and(|n| n.ends_with(PART_SUFFIX))
                    && stale(&entry.path())
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    report.parts += 1;
                }
            }
        }
        // A copy interrupted before it was published ([copy_exclusive]).
        if blobs_real && let Ok(entries) = std::fs::read_dir(&blobs) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name
                    .to_str()
                    .is_some_and(|n| n.starts_with(COPY_PREFIX) && n.ends_with(".tmp"))
                    && stale(&entry.path())
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    report.parts += 1;
                }
            }
        }
        report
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
const COPY_PREFIX: &str = ".upload-";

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
mod tests {
    use super::*;

    fn fixture() -> (
        tempfile::TempDir,
        Arc<AttachmentUploads>,
        ThreadId,
        ThreadId,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let threads = dir.path().join("threads");
        let thread = ThreadId::from("thread");
        // A real thread of the store: writes into its folder go through the store's write gate.
        {
            use crate::store::ThreadStore;
            let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "test"},
                "runtimeMode": "full-access",
                "cwd": "/tmp"
            }))
            .unwrap();
            store
                .create(
                    &thread,
                    goat2_contracts::ThreadCreated {
                        capability_ceiling: None,
                        kind: goat2_contracts::ThreadKind::User,
                        title: "uploads".into(),
                        project_id: None,
                        bot_id: None,
                        parent: None,
                        launched_by: None,
                        side_chat_of: None,
                        forked_from: None,
                        engine_ref: None,
                        workspace: None,
                        client_request_id: None,
                        request_hash: None,
                        engine,
                        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                        bot_work_kind: None,
                    },
                )
                .unwrap();
        }
        let assets = Arc::new(AssetService::new(threads.clone(), Arc::new(store), None));
        let uploads = Arc::new(AttachmentUploads::new(threads, assets, Arc::new(|| 1000)));
        (dir, uploads, thread, ThreadId::from("caller"))
    }

    fn request() -> AttachmentUploadRequest {
        AttachmentUploadRequest::File {
            name: "x.txt".into(),
            mime_type: "text/plain".into(),
            size_bytes: 3,
        }
    }

    #[tokio::test]
    async fn pending_discard_replay_and_send_claim() {
        let (_dir, service, thread, caller) = fixture();
        let other = ThreadId::from("other");
        let ui = service.create(Some(&thread), "ui", request()).unwrap();
        let url = service
            .create_for_caller(&thread, &caller, "key", request())
            .unwrap();
        assert_eq!(service.pending(&thread, &caller).len(), 1);
        assert!(!service.pending(&thread, &caller)[0].uploaded);
        assert!(service.pending(&thread, &other).is_empty());
        assert_eq!(
            service.discard(&thread, &caller, "missing"),
            Err(DiscardError::NotFound)
        );
        assert_eq!(
            service.discard(&thread, &caller, &ui.attachment_id),
            Err(DiscardError::NotOwner)
        );
        let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
        let attachment = service
            .clone()
            .put(token, Some(3), axum::body::Body::from("abc"))
            .await
            .unwrap();
        assert!(service.pending(&thread, &caller)[0].uploaded);
        let blob = attachment.blob.as_ref().unwrap();
        let path = service.thread_dir(&thread).unwrap().join(&blob.path);
        assert!(path.is_file());
        service
            .discard(&thread, &caller, &url.attachment_id)
            .unwrap();
        assert!(!path.exists());
        assert!(
            service
                .assets
                .read_thread_blob(&thread, &url.attachment_id)
                .is_err()
        );
        assert!(service.pending(&thread, &caller).is_empty());
        assert_eq!(
            service.discard(&thread, &caller, &url.attachment_id),
            Err(DiscardError::Discarded)
        );
        assert!(matches!(
            service.resolve_for_send(Some(&thread), &[attachment], true, Some("send")),
            Err(ResolveError::NotUploaded)
        ));
        let replay = service
            .create_for_caller(&thread, &caller, "key", request())
            .unwrap();
        assert_eq!(replay.attachment_id, url.attachment_id);
        assert_eq!(replay.expires_at, 0);
        assert_eq!(
            service.create_for_caller(
                &thread,
                &caller,
                "key",
                AttachmentUploadRequest::File {
                    name: "other".into(),
                    mime_type: "text/plain".into(),
                    size_bytes: 3
                }
            ),
            Err(CreateError::Conflict)
        );
        service.sweep();
        assert_eq!(
            service
                .create_for_caller(&thread, &caller, "key", request())
                .unwrap()
                .attachment_id,
            url.attachment_id
        );
    }

    /// The sent marks one send makes are its own: it reports them, and only they are undone,
    /// only while still that send's (same key, same time, no other input named the upload since).
    #[tokio::test]
    async fn a_refused_send_undoes_only_its_own_sent_marks() {
        let (_dir, service, thread, caller) = fixture();
        let mut ids = Vec::new();
        let mut sent = Vec::new();
        for key in ["k1", "k2", "k3"] {
            let url = service
                .create_for_caller(&thread, &caller, key, request())
                .unwrap();
            let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
            sent.push(
                service
                    .clone()
                    .put(token, Some(3), axum::body::Body::from("abc"))
                    .await
                    .unwrap(),
            );
            ids.push(url.attachment_id);
        }
        let pending = |s: &AttachmentUploads| {
            let mut p: Vec<String> = s
                .pending(&thread, &caller)
                .into_iter()
                .map(|p| p.attachment_id)
                .collect();
            p.sort();
            p
        };
        let mut all = ids.clone();
        all.sort();
        // A refused send: its mark is reported and undone.
        let first = service
            .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
            .unwrap();
        assert_eq!(first.marked, vec![ids[0].clone()]);
        assert_eq!(pending(&service).len(), 2);
        // Another key or another time leaves it.
        service.undo_sent(&thread, &first.marked, "b", first.marked_at);
        service.undo_sent(&thread, &first.marked, "a", first.marked_at + 1);
        assert_eq!(pending(&service).len(), 2);
        service.undo_sent(&thread, &first.marked, "a", first.marked_at);
        assert_eq!(pending(&service), all);
        assert_eq!(service.discard(&thread, &caller, &ids[2]), Ok(()));
        // An accepted send keeps its mark; a refused retry with the same key marks nothing new,
        // so it undoes nothing (a replay never undoes an earlier success).
        let accepted = service
            .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
            .unwrap();
        assert_eq!(accepted.marked, vec![ids[0].clone()]);
        let retry = service
            .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
            .unwrap();
        assert!(retry.marked.is_empty());
        service.undo_sent(&thread, &retry.marked, "a", retry.marked_at);
        assert_eq!(pending(&service), vec![ids[1].clone()]);
        // A re-send of a sent upload with a new one: only the new one is this send's mark.
        let resend = service
            .resolve_for_send(Some(&thread), &sent[..2], true, Some("c"))
            .unwrap();
        assert_eq!(resend.marked, vec![ids[1].clone()]);
        service.undo_sent(&thread, &resend.marked, "c", resend.marked_at);
        assert_eq!(pending(&service), vec![ids[1].clone()]);
        assert_eq!(
            service.discard(&thread, &caller, &ids[0]),
            Err(DiscardError::Sent)
        );
        // Two sends name one unsent upload before either answers: the mark is shared, so the
        // first one's refusal keeps it (the second's line may name it).
        let one = service
            .resolve_for_send(Some(&thread), &sent[1..2], true, Some("d"))
            .unwrap();
        let two = service
            .resolve_for_send(Some(&thread), &sent[1..2], true, Some("e"))
            .unwrap();
        assert!(two.marked.is_empty());
        service.undo_sent(&thread, &one.marked, "d", one.marked_at);
        assert!(pending(&service).is_empty());
    }

    #[tokio::test]
    async fn discarded_during_publish_removes_published_bytes() {
        let (_dir, service, thread, caller) = fixture();
        let url = service
            .create_for_caller(&thread, &caller, "race", request())
            .unwrap();
        let hold = SettleHold::default();
        *service.publish_hold.lock().unwrap() = Some(hold.clone());
        let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
        let worker = tokio::spawn(service.clone().put(
            token,
            Some(3),
            axum::body::Body::from("abc"),
        ));
        let start = std::time::Instant::now();
        while hold.waiting() == 0 {
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // The publish holds the thread's write gate (goat2_win_store_write_gate), so a discard
        // arriving now waits for it instead of racing it, then removes what was published. Every
        // wait is bounded: a lock cycle fails the test instead of hanging it.
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let (service, thread, caller, id) = (
                service.clone(),
                thread.clone(),
                caller.clone(),
                url.attachment_id.clone(),
            );
            std::thread::spawn(move || {
                let _ = tx.send(service.discard(&thread, &caller, &id));
            });
        }
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "the discard waits while the publish holds the write gate"
        );
        hold.release();
        let published = tokio::time::timeout(Duration::from_secs(30), worker)
            .await
            .expect("the publish finished")
            .unwrap();
        assert!(published.is_ok(), "{published:?}");
        rx.recv_timeout(Duration::from_secs(30))
            .expect("the discard ran once the publish released the gate")
            .unwrap();
        assert!(
            !service
                .thread_dir(&thread)
                .unwrap()
                .join("blobs")
                .join(format!("{}.txt", url.attachment_id))
                .exists()
        );
        assert!(
            service
                .assets
                .read_thread_blob(&thread, &url.attachment_id)
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_second_put_meeting_a_binding_keeps_the_first_puts_file() {
        let (_dir, service, thread, _caller) = fixture();
        let url = service.create(None, "draft", request()).unwrap();
        let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
        let attachment = service
            .clone()
            .put(token.clone(), Some(3), axum::body::Body::from("abc"))
            .await
            .unwrap();
        let draft_file = service
            .thread_dir(&draft_id())
            .unwrap()
            .join(&attachment.blob.as_ref().unwrap().path);
        assert!(draft_file.is_file());
        // PUT2 with the same token streams the same bytes and waits before the record step.
        let hold = SettleHold::default();
        *service.publish_hold.lock().unwrap() = Some(hold.clone());
        let worker = tokio::spawn(service.clone().put(
            token,
            Some(3),
            axum::body::Body::from("abc"),
        ));
        let start = std::time::Instant::now();
        while hold.waiting() == 0 {
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // A send marks the draft binding, then stops before copying the bytes (a crash there).
        *service.bind_failpoint.lock().unwrap() = Some((BindStep::AfterMark, true));
        let _ = service.resolve_for_send(
            Some(&thread),
            std::slice::from_ref(&attachment),
            true,
            Some("send"),
        );
        *service.bind_failpoint.lock().unwrap() = None;
        hold.release();
        assert!(matches!(worker.await.unwrap(), Err(UploadError::NotFound)));
        // The draft's only copy stays, so the binding can still finish.
        assert!(draft_file.is_file());
        assert!(
            service
                .resolve_for_send(Some(&thread), &[attachment], true, Some("send"))
                .is_ok()
        );
    }
    #[test]
    fn discard_refusals_preserve_records() {
        let (_dir, service, thread, caller) = fixture();
        let sent = service
            .create_for_caller(&thread, &caller, "sent", request())
            .unwrap();
        let swept = service
            .create_for_caller(&thread, &caller, "swept", request())
            .unwrap();
        let broken = service
            .create_for_caller(&thread, &caller, "broken", request())
            .unwrap();
        let dir = service.thread_dir(&thread).unwrap();
        let mut record = AttachmentUploads::read_record(&dir).unwrap();
        record.uploads.get_mut(&sent.attachment_id).unwrap().sent_at = Some(1);
        record
            .uploads
            .get_mut(&swept.attachment_id)
            .unwrap()
            .swept_at = Some(1);
        AttachmentUploads::write_record(&dir, &record).unwrap();
        assert_eq!(
            service.discard(&thread, &caller, &sent.attachment_id),
            Err(DiscardError::Sent)
        );
        assert_eq!(
            service.discard(&thread, &caller, &swept.attachment_id),
            Err(DiscardError::Swept)
        );
        assert_eq!(service.pending(&thread, &caller).len(), 1);
        let path = dir
            .join("blobs")
            .join(format!("{}.txt", broken.attachment_id));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("child"), b"x").unwrap();
        let before = std::fs::read(dir.join("uploads/uploads.json")).unwrap();
        assert_eq!(
            service.discard(&thread, &caller, &broken.attachment_id),
            Err(DiscardError::Storage)
        );
        assert_eq!(
            std::fs::read(dir.join("uploads/uploads.json")).unwrap(),
            before
        );
    }

    #[test]
    fn file_extensions_follow_v1() {
        assert_eq!(file_extension("Report.PDF"), ".pdf");
        assert_eq!(file_extension("archive.tar.gz"), ".gz");
        assert_eq!(file_extension(".bashrc"), ".bin");
        assert_eq!(file_extension("noext"), ".bin");
        assert_eq!(file_extension("a.part"), ".bin");
        assert_eq!(file_extension("a.verylongext1"), ".bin");
        assert_eq!(file_extension("a.\u{fc}"), ".bin");
    }

    #[test]
    fn svg_files_are_recognised_as_v1_does() {
        assert!(is_svg("x", "image/svg+xml; charset=utf-8"));
        assert!(is_svg("logo.SVG", "application/octet-stream"));
        assert!(!is_svg("logo.svg", "text/plain"));
    }

    #[test]
    fn tokens_name_thread_attachment_and_secret() {
        let secret = "a".repeat(64);
        let (t, a, s) = parse_token(&format!("thr.ead.att_1.{secret}")).unwrap();
        assert_eq!(
            (t.as_str(), a.as_str(), s.as_str()),
            ("thr.ead", "att_1", secret.as_str())
        );
        assert!(parse_token("att_1.aaaa").is_none());
        assert!(parse_token(&format!(".att_1.{secret}")).is_none());
        assert!(parse_token(&format!("t...{secret}")).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn upload_dirs_records_parts_and_blobs_enforce_owner_only_unix_modes() {
        use std::os::unix::fs::PermissionsExt;

        let mode_of = |p: &Path| {
            std::fs::symlink_metadata(p)
                .unwrap_or_else(|e| panic!("metadata for {}: {e}", p.display()))
                .permissions()
                .mode()
                & 0o777
        };

        let (dir, service, thread, caller) = fixture();
        let thread_dir = service.thread_dir(&thread).unwrap();

        // 1. Thread upload + draft upload records and directories must be 0o700 / 0o600.
        let thread_url = service
            .create_for_caller(&thread, &caller, "perm-thread", request())
            .unwrap();
        let draft_url = service.create(None, "perm-draft", request()).unwrap();

        let thread_uploads_dir = thread_dir.join(UPLOADS_DIR);
        let thread_uploads_json = thread_uploads_dir.join(RECORD_FILE);
        assert_eq!(mode_of(&thread_uploads_dir), 0o700, "uploads/ must be 0700");
        assert_eq!(
            mode_of(&thread_uploads_json),
            0o600,
            "uploads.json must be 0600"
        );

        let drafts_dir = dir.path().join(DRAFTS_DIR);
        let drafts_uploads_dir = drafts_dir.join(UPLOADS_DIR);
        let drafts_uploads_json = drafts_uploads_dir.join(RECORD_FILE);
        assert_eq!(
            mode_of(&drafts_dir),
            0o700,
            "attachment-uploads/ must be 0700"
        );
        assert_eq!(
            mode_of(&drafts_uploads_dir),
            0o700,
            "attachment-uploads/uploads/ must be 0700"
        );
        assert_eq!(
            mode_of(&drafts_uploads_json),
            0o600,
            "attachment-uploads/uploads/uploads.json must be 0600"
        );

        // 2. Inspect upload-parts/ (0o700) and the live .part file (0o600) while streaming PUT.
        let parts_dir = dir.path().join(PARTS_DIR);
        let parts_dir_for_stream = parts_dir.clone();
        let observed_part_mode = Arc::new(Mutex::new(None::<(u32, u32)>));
        let observed_clone = observed_part_mode.clone();
        let body_stream = futures_util::stream::once(async move {
            let dir_mode = std::fs::symlink_metadata(&parts_dir_for_stream)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let part_entry = std::fs::read_dir(&parts_dir_for_stream)
                .unwrap()
                .flatten()
                .find(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.ends_with(PART_SUFFIX))
                })
                .expect("live .part file must exist while PUT streams");
            let part_mode = std::fs::symlink_metadata(part_entry.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            *observed_clone.lock().unwrap() = Some((dir_mode, part_mode));
            Ok::<axum::body::Bytes, std::io::Error>(axum::body::Bytes::from_static(b"abc"))
        });
        let thread_token = thread_url
            .relative_url
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned();
        let thread_att = service
            .clone()
            .put(
                thread_token,
                Some(3),
                axum::body::Body::from_stream(body_stream),
            )
            .await
            .unwrap();
        let (observed_parts_dir_mode, observed_part_file_mode) =
            observed_part_mode.lock().unwrap().unwrap();
        assert_eq!(observed_parts_dir_mode, 0o700, "upload-parts/ must be 0700");
        assert_eq!(observed_part_file_mode, 0o600, ".part file must be 0600");

        let thread_blobs_dir = thread_dir.join(BLOB_DIR);
        let thread_blob_path = thread_dir.join(&thread_att.blob.as_ref().unwrap().path);
        assert_eq!(mode_of(&thread_blobs_dir), 0o700, "blobs/ must be 0700");
        assert_eq!(
            mode_of(&thread_blob_path),
            0o600,
            "published blob must be 0600"
        );

        // 3. Copy-fallback publish also creates 0o600 blobs and 0o700 blobs/.
        service.publish_by_copy_for_tests();
        let draft_token = draft_url
            .relative_url
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned();
        let draft_att = service
            .clone()
            .put(draft_token, Some(3), axum::body::Body::from("xyz"))
            .await
            .unwrap();
        let draft_blobs_dir = drafts_dir.join(BLOB_DIR);
        let draft_blob_path = drafts_dir.join(&draft_att.blob.as_ref().unwrap().path);
        assert_eq!(
            mode_of(&draft_blobs_dir),
            0o700,
            "draft blobs/ must be 0700"
        );
        assert_eq!(
            mode_of(&draft_blob_path),
            0o600,
            "copy-published blob must be 0600"
        );

        // 4. Legacy 0o755/0o644 directories and files are tightened on open/load.
        let stale_part = parts_dir.join("att_legacy.0000000000000001.part");
        std::fs::write(&stale_part, b"part").unwrap();
        std::fs::set_permissions(&thread_uploads_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&thread_uploads_json, std::fs::Permissions::from_mode(0o644))
            .unwrap();
        std::fs::set_permissions(&thread_blobs_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&thread_blob_path, std::fs::Permissions::from_mode(0o644))
            .unwrap();
        std::fs::set_permissions(&drafts_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&drafts_uploads_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&drafts_uploads_json, std::fs::Permissions::from_mode(0o644))
            .unwrap();
        std::fs::set_permissions(&draft_blobs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&draft_blob_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&parts_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&stale_part, std::fs::Permissions::from_mode(0o644)).unwrap();

        let reopened = AttachmentUploads::new(
            dir.path().join("threads"),
            service.assets.clone(),
            Arc::new(|| 1000),
        );
        let _ = reopened.pending(&thread, &caller);

        assert_eq!(mode_of(&thread_uploads_dir), 0o700);
        assert_eq!(mode_of(&thread_uploads_json), 0o600);
        assert_eq!(mode_of(&thread_blobs_dir), 0o700);
        assert_eq!(mode_of(&thread_blob_path), 0o600);
        assert_eq!(mode_of(&drafts_dir), 0o700);
        assert_eq!(mode_of(&drafts_uploads_dir), 0o700);
        assert_eq!(mode_of(&drafts_uploads_json), 0o600);
        assert_eq!(mode_of(&draft_blobs_dir), 0o700);
        assert_eq!(mode_of(&draft_blob_path), 0o600);
        assert_eq!(mode_of(&parts_dir), 0o700);
        assert_eq!(mode_of(&stale_part), 0o600);
    }
}
