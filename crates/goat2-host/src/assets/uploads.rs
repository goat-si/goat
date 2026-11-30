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

use super::{AssetService, thread_folder, valid_attachment_id};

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
const RECORD_FILE: &str = "uploads.json";
const BLOB_DIR: &str = "blobs";
const PART_SUFFIX: &str = ".part";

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
    /// Swept unsent after [PENDING_ATTACHMENT_MAX_AGE_MS]: the bytes are gone, the key and its
    /// answer stay, so a resend still replays (an expired URL) or conflicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    swept_at: Option<u64>,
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
            expires_at: self.expires_at,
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
    /// No finished upload of that id on that thread.
    #[error("an attachment was not uploaded to this thread")]
    NotUploaded,
    #[error("the attachments could not be read")]
    Storage,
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
    assets: Arc<AssetService>,
    clock: Clock,
    /// One lock per thread for its record (never held while bytes stream).
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    slots: Arc<tokio::sync::Semaphore>,
    /// Part files being written now: the sweep never removes one, however long it pauses (v1
    /// AttachmentFileLeases).
    active_parts: Arc<Mutex<HashSet<PathBuf>>>,
    /// One publish at a time per thread (review r2 P1 on 063401871b): the copy fallback's
    /// "nothing there yet, then move in" and its undo must not interleave with another upload's
    /// publish. Held only for the publish step, never while bytes stream.
    publish_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Tests: publish by copy as on a file system without hard links.
    force_copy: std::sync::atomic::AtomicBool,
    /// Tests: copies about to be moved in wait (at most a second) for a second one there.
    copy_rendezvous: Mutex<Option<Arc<Rendezvous>>>,
}

/// Tests: how many copies reached the move, and a wake for the ones waiting there.
type Rendezvous = (Mutex<usize>, std::sync::Condvar);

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
        Self {
            threads_dir,
            assets,
            clock,
            locks: Mutex::new(HashMap::new()),
            slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_UPLOADS)),
            active_parts: Arc::default(),
            publish_locks: Mutex::new(HashMap::new()),
            force_copy: std::sync::atomic::AtomicBool::new(false),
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
        let dir = thread_folder(&self.threads_dir, thread_id)?;
        std::fs::symlink_metadata(&dir)
            .is_ok_and(|m| m.is_dir())
            .then_some(dir)
    }

    fn read_record(thread_dir: &Path) -> Result<Record, ()> {
        let path = thread_dir.join(UPLOADS_DIR).join(RECORD_FILE);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Record {
                    v: 1,
                    ..Record::default()
                });
            }
            Err(_) => return Err(()),
            Ok(m) if !m.is_file() => return Err(()),
            Ok(_) => {}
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
        match std::fs::create_dir(&dir) {
            Ok(()) => sync_dir(thread_dir)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        if !std::fs::symlink_metadata(&dir)?.is_dir() {
            return Err(std::io::Error::other("uploads is not a folder"));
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
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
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
    pub fn create(
        &self,
        thread_id: &ThreadId,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        let thread_dir = self
            .thread_dir(thread_id)
            .ok_or(CreateError::ThreadNotFound)?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let mut record = Self::read_record(&thread_dir).map_err(|_| CreateError::Storage)?;
        if let Some((id, upload)) = record
            .uploads
            .iter()
            .find(|(_, u)| u.client_request_id == client_request_id)
        {
            return if upload.request == request {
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
            swept_at: None,
        };
        let answer = upload.answer(thread_id, &attachment_id);
        record.v = 1;
        record.uploads.insert(attachment_id, upload);
        Self::write_record(&thread_dir, &record).map_err(|_| CreateError::Storage)?;
        Ok(answer)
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
            .filter(|u| same_secret(&u.token, &secret) && u.swept_at.is_none())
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
        let thread_dir = self.thread_dir(&thread_id).ok_or(UploadError::NotFound)?;
        let dir = Self::uploads_dir(&thread_dir).map_err(|_| UploadError::Storage)?;
        let path = dir.join(format!(
            "{attachment_id}.{:016x}{PART_SUFFIX}",
            rand::random::<u64>()
        ));
        self.active_parts
            .lock()
            .expect("active parts")
            .insert(path.clone());
        let part = PartFile(path, self.active_parts.clone());
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part.0)
            .await
            .map_err(|_| UploadError::Storage)?;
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

    /// The asset index type: an image of the four types as that image; any other upload as an
    /// octet stream, so an uploaded .html file downloads instead of opening as a page (P3-R
    /// review on a452dc8c367).
    fn index_mime(mime: &str) -> &str {
        match mime {
            "image/gif" | "image/jpeg" | "image/png" | "image/webp" => mime,
            _ => "application/octet-stream",
        }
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
        let thread_dir = self.thread_dir(thread_id).ok_or(UploadError::NotFound)?;
        let publishing = self
            .publish_locks
            .lock()
            .expect("publish locks")
            .entry(thread_id.as_str().to_string())
            .or_default()
            .clone();
        let _publishing = publishing.lock().expect("publish");
        let name = Self::blob_name(attachment_id, upload);
        let blobs = thread_dir.join(BLOB_DIR);
        match std::fs::create_dir(&blobs) {
            Ok(()) => sync_dir(&thread_dir).map_err(|_| UploadError::Storage)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(UploadError::Storage),
        }
        // Only a real folder: a symlink there would carry the bytes out of the thread folder.
        if !std::fs::symlink_metadata(&blobs).is_ok_and(|m| m.is_dir()) {
            return Err(UploadError::Storage);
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
        self.assets
            .adopt_thread_blob(
                thread_id,
                attachment_id,
                Self::index_mime(&upload.mime_type),
                &blob,
                digest,
            )
            .map_err(|e| {
                undo(match e {
                    super::AssetError::Conflict => UploadError::Conflict,
                    super::AssetError::NotFound => UploadError::NotFound,
                    _ => UploadError::Storage,
                })
            })?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let forget = |e: UploadError| {
            if created {
                self.assets
                    .forget_thread_blob(thread_id, attachment_id, &blob);
            }
            undo(e)
        };
        let mut record =
            Self::read_record(&thread_dir).map_err(|_| forget(UploadError::Storage))?;
        // Swept while the bytes streamed: nothing to publish into.
        let Some(kept) = record
            .uploads
            .get_mut(attachment_id)
            .filter(|u| u.token == upload.token && u.swept_at.is_none())
        else {
            return Err(forget(UploadError::NotFound));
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

    /// `send_input`'s attachments as the host recorded them for this thread. Each must be a
    /// finished upload of this thread, named as its PUT answered it (the `blob` may be left
    /// out). With `mark`, each is recorded as sent before this returns, so the sweep keeps it.
    /// An upload may be sent again in later inputs: the record and blob stay with the thread.
    pub fn resolve_for_send(
        &self,
        thread_id: &ThreadId,
        sent: &[ChatAttachment],
        mark: bool,
    ) -> Result<Vec<ChatAttachment>, ResolveError> {
        if sent.is_empty() {
            return Ok(Vec::new());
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
        let thread_dir = self
            .thread_dir(thread_id)
            .ok_or(ResolveError::NotUploaded)?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().expect("upload record");
        let mut record = Self::read_record(&thread_dir).map_err(|_| ResolveError::Storage)?;
        let mut out = Vec::with_capacity(sent.len());
        for given in sent {
            let host = record
                .uploads
                .get(&given.id)
                .and_then(|u| u.attachment(&given.id))
                .ok_or(ResolveError::NotUploaded)?;
            // The bytes must still be there, a plain file of the recorded size (v1
            // AttachmentClaims.ts:141-157), or the input would name bytes no engine can read.
            let present = host.blob.as_ref().is_some_and(|b| {
                b.path
                    .strip_prefix("blobs/")
                    .filter(|n| valid_blob_file(n))
                    .and_then(|n| std::fs::symlink_metadata(thread_dir.join(BLOB_DIR).join(n)).ok())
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
        if mark {
            let now = self.now();
            let mut changed = false;
            for given in sent {
                if let Some(upload) = record.uploads.get_mut(&given.id)
                    && upload.sent_at.is_none()
                {
                    upload.sent_at = Some(now);
                    changed = true;
                }
            }
            if changed {
                Self::write_record(&thread_dir, &record).map_err(|_| ResolveError::Storage)?;
            }
        }
        Ok(out)
    }

    /// Remove uploads no input named once [PENDING_ATTACHMENT_MAX_AGE_MS] passed (record, blob
    /// and asset index entry), and part files older than [PARTIAL_UPLOAD_MAX_AGE_MS]. Reads only
    /// the threads that have an uploads folder. A sent upload is never removed.
    pub fn sweep(&self) -> SweepReport {
        let mut report = SweepReport::default();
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
        report
    }

    fn sweep_thread(&self, thread_id: &ThreadId) -> SweepReport {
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
            for (id, upload) in record.uploads.iter_mut() {
                // A tombstone whose cleanup a crash or a failed removal cut short: again (review
                // r2 P2 on 063401871b). Both steps are no-ops once done.
                if upload.swept_at.is_some() {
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
            if !swept.is_empty() && Self::write_record(&thread_dir, &record).is_ok() {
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
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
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
}
