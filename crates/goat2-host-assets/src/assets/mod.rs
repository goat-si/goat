//! Host asset service (P3-R, owner decision 901a1174; API agreed with P3-F and P3-S): files a thread
//! keeps for its frames (html-render pages, McpApp HTML, screen thumbnails) and workspace files the
//! Files viewer shows, served to the app's iframes and <img> tags through short-lived URLs.
//!
//! v1: apps/server/src/assets/AssetAccess.ts @916b5ccc1b2 (createUrl :774-834, 1 h tokens :77, route
//! prefix :74) and apps/server/src/http.ts (GET /api/assets/* :549-640, response headers :118-145:
//! private max-age=3600, nosniff, html served under a sandboxing CSP, xml/svg under a locked CSP).
//!
//! GOAT 2 differences: a URL's token is 32 random bytes naming a claim the host keeps in memory
//! (bounded, expired claims dropped), where v1 sealed and signed the claim into the URL. So the URL
//! carries no thread id or path, and a host restart ends every URL (the app mints again, as v1's
//! long-lived URL family re-mints before expiry). Every serve checks the claim again: the blob
//! must still be the thread's, a workspace file must still resolve inside its workspace and never
//! inside the host's data folder (files::file_io, the Files viewer's own read rules).
//!
//! [uploads]: attachment uploads (C5-36), PUT `/api/attachments/upload/{token}` on [upload_router]
//! with the same CORS, published into the thread's blobs and this service's index.

pub mod agent_files;
pub mod app_icons;
mod dimensions;
mod html_list;
pub mod surface_icons;
mod thread_media;
pub use thread_media::is_absolute_media_path;
pub mod remote;
pub mod uploads;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::mcp_app::{AssetUrl, ImageDimensions};
use goat2_contracts::{BlobRef, ThreadId};
use serde::{Deserialize, Serialize};

use crate::store::ThreadStore;

/// v1 AssetAccess.ts:77.
pub const TOKEN_TTL: Duration = Duration::from_secs(60 * 60);
/// v1 http.ts route prefix (AssetAccess.ts:74).
pub const ROUTE_PREFIX: &str = "/api/assets";
/// Largest thread blob kept for a frame (P3-F/P3-S agreement).
pub const MAX_THREAD_BLOB: usize = 2 * 1024 * 1024;
/// Largest raster image blob kept from a tool's output (v1 `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`,
/// `packages/contracts/src/chatAttachment.ts:15`).
pub const MAX_TOOL_OUTPUT_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// Most images kept from one completed tool item (v1 `MAX_TOOL_OUTPUT_IMAGES`,
/// `packages/shared/src/toolOutput.ts:394`).
pub const MAX_TOOL_OUTPUT_IMAGES_PER_ITEM: usize = 8;
/// Cumulative decoded image byte budget for one completed tool item.
pub const MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES: usize = 32 * 1024 * 1024;
/// Largest text/html thread blob: an html.render page with its images inlined as data: URLs, up
/// to v1's MAX_PAGE_BYTES (apps/server/src/htmlRender/HtmlRender.ts:49 @916b5ccc1b2). Images and
/// every other kept type stay at [MAX_THREAD_BLOB].
pub const MAX_THREAD_HTML: usize = crate::html_render::MAX_PAGE_BYTES;
/// Largest workspace file served (read whole; ranges are a later Files slice).
pub const MAX_WORKSPACE_FILE: u64 = 64 * 1024 * 1024;
/// Files served from memory at once (workspace files up to [MAX_WORKSPACE_FILE], kept pages up to 25 MiB); more wait for a retry.
const MAX_WORKSPACE_READS: usize = 4;

/// One of the [MAX_WORKSPACE_READS] slots, given back when dropped.
struct WorkspaceRead<'a>(&'a std::sync::atomic::AtomicUsize);
impl<'a> WorkspaceRead<'a> {
    fn take(count: &'a std::sync::atomic::AtomicUsize) -> Option<Self> {
        use std::sync::atomic::Ordering;
        count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_WORKSPACE_READS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(count))
    }
}
impl Drop for WorkspaceRead<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// A [WorkspaceRead] slot a streamed response holds until its body ends.
struct OwnedWorkspaceRead(Arc<AssetService>);
impl WorkspaceRead<'_> {
    fn take_owned(assets: &Arc<AssetService>) -> Option<OwnedWorkspaceRead> {
        let slot = WorkspaceRead::take(&assets.workspace_reads)?;
        std::mem::forget(slot);
        Some(OwnedWorkspaceRead(assets.clone()))
    }
}
impl Drop for OwnedWorkspaceRead {
    fn drop(&mut self) {
        self.0
            .workspace_reads
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Claims kept at once; the oldest go first when full.
const MAX_CLAIMS: usize = 4096;
/// Strict opaque-origin CSP for served HTML widgets (Part 12 Visualize): zero external network
/// egress, no `allow-same-origin`, no popups/downloads/frames/objects/workers.
pub const HTML_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; sandbox allow-scripts allow-forms";
/// v1 http.ts:75.
pub const XML_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const INDEX_FILE: &str = "assets.json";

/// Safe media MIME types that a thread blob may hold and serve inline (raster images, video,
/// audio; never active documents like `text/html` or `image/svg+xml`).
pub fn normalize_safe_media_mime(mime: &str) -> Option<&'static str> {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/avif" => Some("image/avif"),
        "image/bmp" | "image/x-ms-bmp" => Some("image/bmp"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("image/x-icon"),
        "image/heic" => Some("image/heic"),
        "image/heif" => Some("image/heif"),
        "image/tiff" => Some("image/tiff"),
        "image/apng" => Some("image/apng"),
        "video/mp4" | "video/x-m4v" => Some("video/mp4"),
        "video/webm" => Some("video/webm"),
        "video/quicktime" => Some("video/quicktime"),
        "video/ogg" => Some("video/ogg"),
        "video/x-matroska" => Some("video/x-matroska"),
        "video/x-msvideo" | "video/avi" => Some("video/x-msvideo"),
        "audio/mpeg" | "audio/mp3" => Some("audio/mpeg"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("audio/wav"),
        "audio/ogg" => Some("audio/ogg"),
        "audio/mp4" | "audio/x-m4a" => Some("audio/mp4"),
        "audio/webm" => Some("audio/webm"),
        "audio/flac" | "audio/x-flac" => Some("audio/flac"),
        "audio/aac" | "audio/x-aac" => Some("audio/aac"),
        "audio/opus" => Some("audio/opus"),
        _ => None,
    }
}

/// Types a thread blob may hold via [`AssetService::put_thread_blob`] and serve as-is: all safe
/// media types plus `text/html` for `html.render` / McpApp pages. Generic file uploads never pass
/// `text/html` into the asset index (`uploads.rs` uses [`detect_safe_media_mime`]).
fn normalize_thread_blob_mime(mime: &str) -> Option<&'static str> {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if base == "text/html" {
        Some("text/html")
    } else {
        normalize_safe_media_mime(&base)
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Magic-byte sniffing for common safe media formats (images, video, audio). Never returns active
/// document types (`text/html`, `image/svg+xml`).
pub fn sniff_media_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" {
        return match &bytes[8..12] {
            b"WEBP" => Some("image/webp"),
            b"WAVE" => Some("audio/wav"),
            b"AVI " => Some("video/x-msvideo"),
            _ => None,
        };
    }
    if bytes.len() >= 18 && &bytes[0..2] == b"BM" && bytes[6..10] == [0, 0, 0, 0] {
        return Some("image/bmp");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return match &bytes[8..12] {
            b"avif" | b"avis" => Some("image/avif"),
            b"heic" | b"heix" | b"hevc" | b"hevx" => Some("image/heic"),
            b"mif1" | b"msf1" | b"heif" => Some("image/heif"),
            b"qt  " => Some("video/quicktime"),
            b"M4A " | b"M4B " => Some("audio/mp4"),
            _ => Some("video/mp4"),
        };
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return if contains_subslice(bytes, b"webm") {
            Some("video/webm")
        } else if contains_subslice(bytes, b"matroska") {
            Some("video/x-matroska")
        } else {
            Some("video/webm")
        };
    }
    if bytes.starts_with(b"OggS") {
        return if contains_subslice(bytes, b"\x80theora") || contains_subslice(bytes, b"fishead") {
            Some("video/ogg")
        } else {
            Some("audio/ogg")
        };
    }
    if bytes.starts_with(b"fLaC") {
        return Some("audio/flac");
    }
    if bytes.starts_with(b"ID3") {
        return Some("audio/mpeg");
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF {
        // AAC ADTS frame sync (12 sync bits, layer == 00).
        if (bytes[1] & 0xF6) == 0xF0 {
            return Some("audio/aac");
        }
        // MPEG audio frame sync (11 sync bits, non-reserved version & non-zero layer).
        if (bytes[1] & 0xE0) == 0xE0 && (bytes[1] & 0x18) != 0x08 && (bytes[1] & 0x06) != 0x00 {
            return Some("audio/mpeg");
        }
    }
    None
}

/// Determine the safe inline MIME type for an uploaded attachment.
///
/// - Safe raster images, video, and audio declared MIME types are normalized and preserved.
/// - Non-generic non-media types (including `text/html`, `image/svg+xml`, `application/pdf`,
///   `text/plain`) always downgrade to `application/octet-stream` so untrusted uploads never open
///   as active documents.
/// - Generic/empty declared MIME types (`application/octet-stream`, `binary/octet-stream`,
///   `application/unknown`, `""`) fall back to the file name's media extension and then magic-byte
///   sniffing, still strictly bounded to safe media types.
pub fn detect_safe_media_mime(
    declared_mime: &str,
    file_name: Option<&str>,
    header_bytes: Option<&[u8]>,
) -> &'static str {
    let base = declared_mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(safe) = normalize_safe_media_mime(&base) {
        return safe;
    }
    let is_generic = matches!(
        base.as_str(),
        "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
    );
    if !is_generic {
        return "application/octet-stream";
    }
    if let Some(name) = file_name {
        let from_ext = content_type_for_path(Path::new(name));
        if let Some(safe) = normalize_safe_media_mime(from_ext) {
            return safe;
        }
        if matches!(from_ext, "text/html" | "image/svg+xml" | "application/pdf") {
            return "application/octet-stream";
        }
    }
    if let Some(bytes) = header_bytes
        && let Some(sniffed) = sniff_media_mime(bytes)
    {
        return sniffed;
    }
    "application/octet-stream"
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AssetError {
    #[error("not found")]
    NotFound,
    #[error("this attachment id already holds other bytes")]
    Conflict,
    #[error("too large")]
    TooLarge,
    #[error("this type cannot be kept")]
    UnsupportedType,
    #[error("invalid id")]
    InvalidId,
    #[error("outside the workspace")]
    Outside,
    #[error("storage failed")]
    Storage,
    #[error("busy")]
    Busy,
    /// A range that starts past the end of an asset of this many bytes (HTTP 416).
    #[error("range not satisfiable")]
    Unsatisfiable(u64),
    /// The machine that has this file did not answer (a remote claim, [remote]).
    #[error("the machine that has this file did not answer")]
    Remote,
}

/// What a URL serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetSource {
    ThreadMediaFile {
        thread_id: ThreadId,
        path: String,
    },
    ThreadBlob {
        thread_id: ThreadId,
        attachment_id: String,
    },
    WorkspaceFile {
        cwd: String,
        relative_path: String,
    },
    NativeAppIcon {
        cache_filename: String,
    },
    SurfaceIcon {
        cache_filename: String,
    },
}

/// One served file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedAsset {
    pub bytes: Vec<u8>,
    pub content_type: String,
    /// The whole asset's size in bytes.
    pub total: u64,
    /// The inclusive byte range `bytes` holds when a range was asked for and served (a 206).
    pub range: Option<(u64, u64)>,
}

/// An HTTP `Range` header against an asset of `total` bytes (one range; RFC 9110 14.1.2). Anything this
/// does not understand, several ranges included, is ignored and the whole asset is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeAsk {
    Whole,
    Bytes(u64, u64),
    Unsatisfiable,
}

fn parse_u64_digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

pub fn parse_range(header: Option<&str>, total: u64) -> RangeAsk {
    let Some(trimmed) = header.map(str::trim) else {
        return RangeAsk::Whole;
    };
    let Some((unit, spec)) = trimmed.split_once('=') else {
        return RangeAsk::Whole;
    };
    // RFC 9110 §14.1.2: range units are case-insensitive ("bytes" / "Bytes" / "BYTES").
    if !unit.eq_ignore_ascii_case("bytes") {
        return RangeAsk::Whole;
    }
    if spec.contains(',') {
        return RangeAsk::Whole;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return RangeAsk::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    let (start, end) = if first.is_empty() {
        // A suffix: the last `n` bytes.
        let Some(n) = parse_u64_digits(last) else {
            return RangeAsk::Whole;
        };
        if n == 0 || total == 0 {
            return RangeAsk::Unsatisfiable;
        }
        (total.saturating_sub(n), total - 1)
    } else {
        let Some(start) = parse_u64_digits(first) else {
            return RangeAsk::Whole;
        };
        let end = if last.is_empty() {
            u64::MAX
        } else {
            match parse_u64_digits(last) {
                Some(end) if end >= start => end,
                _ => return RangeAsk::Whole,
            }
        };
        if start >= total {
            return RangeAsk::Unsatisfiable;
        }
        (start, end.min(total - 1))
    };
    // One answer holds at most MAX_WORKSPACE_FILE bytes; a reader asks again from where it ends.
    RangeAsk::Bytes(start, end.min(start.saturating_add(MAX_WORKSPACE_FILE - 1)))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    blob: BlobRef,
    mime: String,
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    v: u32,
    attachments: HashMap<String, IndexEntry>,
}

struct Claim {
    source: AssetSource,
    expires_at_ms: u64,
}

pub struct AssetService {
    threads_dir: PathBuf,
    store: Arc<dyn ThreadStore>,
    internal_dir: Option<PathBuf>,
    app_icons: app_icons::NativeAppIconResolver,
    surface_icons: surface_icons::SurfaceIconStore,
    claims: Mutex<HashMap<String, Claim>>,
    /// URLs of this host for assets of a thread on another machine ([remote]).
    remote_claims: Mutex<HashMap<String, remote::RemoteClaim>>,
    remote_reader: std::sync::OnceLock<Arc<dyn remote::RemoteAssetReader>>,
    /// Serializes index read-modify-write (one host, few writers).
    index_lock: Mutex<()>,
    workspace_reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    test_body_bytes_read: Arc<std::sync::atomic::AtomicU64>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

thread_local! {
    /// The threads whose write gate this OS thread holds right now: a write nested in another
    /// write of the same operation (an upload publish adopting its index entry) runs inside the
    /// outer gate instead of taking the thread's lock again (it is not reentrant).
    static GATED: std::cell::RefCell<Vec<ThreadId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Why a write into a thread folder did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateRefusal {
    /// The thread is not in the store.
    Missing,
    /// The store's write gate refused (read-only data folder, unsupported volume, or the hot
    /// log's identity could not be read or did not match).
    Refused,
}

impl From<GateRefusal> for AssetError {
    fn from(refusal: GateRefusal) -> Self {
        match refusal {
            GateRefusal::Missing => AssetError::NotFound,
            GateRefusal::Refused => AssetError::Storage,
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// v1 ChatAttachmentId: 1-128 characters; GOAT 2 keeps them to one plain name. On Windows never a
/// device name: the id names `blobs/<id>.<ext>`, and `CON.png` opens the console there. Elsewhere
/// an attachment already stored under such an id stays readable (see [valid_new_attachment_id]).
fn valid_attachment_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !(cfg!(windows) && goat2_thread_store::is_windows_reserved_device_name(id))
}

/// [valid_attachment_id] for an id about to name a NEW blob: never a Windows device name on any
/// platform, since thread folders move between hosts.
fn valid_new_attachment_id(id: &str) -> bool {
    valid_attachment_id(id) && !goat2_thread_store::is_windows_reserved_device_name(id)
}

/// The thread folder name, only when it is one plain name (the store's own rule).
fn thread_folder(threads_dir: &Path, thread_id: &ThreadId) -> Option<PathBuf> {
    let id = thread_id.as_str();
    let plain = !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    plain.then(|| threads_dir.join(id))
}

/// Set owner-only Unix permissions (`mode`, e.g. `0o700` for dirs or `0o600` for files).
/// No-op on non-Unix platforms.
#[cfg(unix)]
pub(crate) fn set_owner_only_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn set_owner_only_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Create `dir` with `0o700` permissions on Unix, or verify an existing entry is a real directory
/// (never a symlink) and tighten it to `0o700`. Returns `Ok(true)` when newly created.
pub(crate) fn create_owner_only_dir(dir: &Path) -> std::io::Result<bool> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {
            set_owner_only_mode(dir, 0o700)?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(dir)?.is_dir() {
                return Err(std::io::Error::other("path is not a folder"));
            }
            set_owner_only_mode(dir, 0o700)?;
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Create a brand-new regular file (`create_new`) with `0o600` permissions on Unix (`OpenOptionsExt::mode`
/// + `File::set_permissions` on the opened descriptor).
pub(crate) fn create_owner_only_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Best-effort tightening of an existing real directory (never a symlink) to `0o700` on Unix.
pub(crate) fn tighten_existing_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(dir)
            && meta.is_dir()
            && (meta.permissions().mode() & 0o777) != 0o700
            && let Err(e) = set_owner_only_mode(dir, 0o700)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = ?e.kind(), "asset directory could not be made owner-only");
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

/// Best-effort tightening of an existing regular file (never a symlink) to `0o600` on Unix.
pub(crate) fn tighten_existing_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.is_file()
            && (meta.permissions().mode() & 0o777) != 0o600
            && let Err(e) = set_owner_only_mode(path, 0o600)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = ?e.kind(), "asset file could not be made owner-only");
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Best-effort tightening of an already-opened regular file descriptor to `0o600` on Unix.
fn tighten_open_file(file: &std::fs::File) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = file.metadata()
            && meta.is_file()
            && (meta.permissions().mode() & 0o777) != 0o600
            && let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
        {
            tracing::warn!(error = ?e.kind(), "opened asset blob could not be made owner-only");
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
}

/// Write a new file `name` under `<thread_dir>/blobs/`: the folder must be a real folder (made when
/// missing), the file is created new (never replacing one), written and synced. Call it only under
/// the thread's write gate ([AssetService::gated]).
fn write_new_blob(thread_dir: &Path, name: &str, bytes: &[u8]) -> Result<BlobRef, AssetError> {
    let blobs_dir = thread_dir.join("blobs");
    create_owner_only_dir(&blobs_dir).map_err(|_| AssetError::Storage)?;
    let dest_path = blobs_dir.join(name);
    let mut file = create_owner_only_file(&dest_path).map_err(|_| AssetError::Storage)?;
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&dest_path);
        return Err(AssetError::Storage);
    }
    Ok(BlobRef {
        path: format!("blobs/{name}"),
        size_bytes: bytes.len() as u64,
    })
}

fn extension_for(mime: &str) -> &'static str {
    match normalize_thread_blob_mime(mime) {
        Some("image/png") => "png",
        Some("image/jpeg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        Some("image/avif") => "avif",
        Some("image/bmp") => "bmp",
        Some("image/x-icon") => "ico",
        Some("image/heic") => "heic",
        Some("image/heif") => "heif",
        Some("image/tiff") => "tiff",
        Some("image/apng") => "apng",
        Some("video/mp4") => "mp4",
        Some("video/webm") => "webm",
        Some("video/quicktime") => "mov",
        Some("video/ogg") => "ogv",
        Some("video/x-matroska") => "mkv",
        Some("video/x-msvideo") => "avi",
        Some("audio/mpeg") => "mp3",
        Some("audio/wav") => "wav",
        Some("audio/ogg") => "ogg",
        Some("audio/mp4") => "m4a",
        Some("audio/webm") => "weba",
        Some("audio/flac") => "flac",
        Some("audio/aac") => "aac",
        Some("audio/opus") => "opus",
        Some("text/html") => "html",
        _ => "bin",
    }
}

/// v1 hostPreviewMimeTypeFromExtension + INLINE_PREVIEW_MIME_TYPES (AssetAccess.ts:84-95) for the
/// file types the Files viewer previews; anything else is a download-safe octet stream.
pub fn content_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "apng" => "image/apng",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "weba" => "audio/webm",
        _ => "application/octet-stream",
    }
}

/// Valid single-component blob filename inside `<thread_dir>/blobs/`.
fn valid_blob_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(unix)]
fn open_blob_no_follow(dir: &Path, name: &str) -> Result<std::fs::File, AssetError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let c_dir = CString::new(dir.as_os_str().as_bytes()).map_err(|_| AssetError::NotFound)?;
    let c_name = CString::new(name).map_err(|_| AssetError::NotFound)?;
    // SAFETY: c_dir is a valid NUL-terminated path; the returned descriptor is owned below.
    let dir_fd = unsafe {
        libc::open(
            c_dir.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(AssetError::NotFound);
    }
    // SAFETY: dir_fd is a fresh descriptor we own.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd) };
    // SAFETY: dir_fd is open; c_name is a validated single path component.
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(AssetError::NotFound);
    }
    // SAFETY: fd is a fresh descriptor we own.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(AssetError::NotFound);
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_blob_no_follow(dir: &Path, name: &str) -> Result<std::fs::File, AssetError> {
    if std::fs::symlink_metadata(dir)
        .map_err(|_| AssetError::NotFound)?
        .file_type()
        .is_symlink()
    {
        return Err(AssetError::NotFound);
    }
    let path = dir.join(name);
    if std::fs::symlink_metadata(&path)
        .map_err(|_| AssetError::NotFound)?
        .file_type()
        .is_symlink()
    {
        return Err(AssetError::NotFound);
    }
    let file = std::fs::File::open(path).map_err(|_| AssetError::NotFound)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(AssetError::NotFound);
    }
    Ok(file)
}

/// An asset file opened symlink-safely with its size, normalized content type, strong ETag,
/// and parsed range.
struct OpenedAsset {
    file: std::fs::File,
    content_type: String,
    etag: Option<String>,
    total: u64,
    range: Option<(u64, u64)>,
    enforce_workspace_cap: bool,
}

/// Strong ETag from an already-opened descriptor (v1 http.ts:268-271 @916b5ccc1b2): the open fd
/// pins the inode, and size + inode + mtime/ctime identify the bytes so `If-Range` never splices
/// two versions of a mutated file.
fn strong_etag_from_metadata(meta: &std::fs::Metadata) -> Option<String> {
    let size = meta.len();
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!(
            "\"{:x}-{:x}-{:x}-{:x}-{:x}-{:x}\"",
            size,
            meta.ino(),
            mtime.as_secs(),
            mtime.subsec_nanos(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    {
        Some(format!(
            "\"{:x}-{:x}-{:x}\"",
            size,
            mtime.as_secs(),
            mtime.subsec_nanos()
        ))
    }
}

/// v1 http.ts:279-284: `If-Range` joins bytes from two reads, so it requires an exact strong ETag
/// match; dates, weak ETags, and stale ETags fall back to the full body (200 OK).
fn if_range_matches(if_range: Option<&str>, etag: Option<&str>) -> bool {
    match if_range {
        None => true,
        Some(raw) => match etag {
            Some(tag) => raw.trim() == tag,
            None => false,
        },
    }
}

const STREAM_CHUNK_SIZE: usize = 64 * 1024;

impl AssetService {
    pub fn new(
        threads_dir: PathBuf,
        store: Arc<dyn ThreadStore>,
        internal_dir: Option<PathBuf>,
    ) -> Self {
        let cache_base = internal_dir
            .clone()
            .or_else(|| threads_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| threads_dir.clone());
        let app_icons = app_icons::NativeAppIconResolver::new(&cache_base);
        let surface_icons = surface_icons::SurfaceIconStore::new(&cache_base);
        Self {
            threads_dir,
            store,
            internal_dir,
            app_icons,
            surface_icons,
            claims: Mutex::new(HashMap::new()),
            remote_claims: Mutex::new(HashMap::new()),
            remote_reader: std::sync::OnceLock::new(),
            index_lock: Mutex::new(()),
            workspace_reads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            test_body_bytes_read: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_app_icons(mut self, resolver: app_icons::NativeAppIconResolver) -> Self {
        self.app_icons = resolver;
        self
    }

    /// Resolves and caches a native `.app` bundle icon as a bounded 64x64 PNG, then mints a
    /// signed `/api/assets/{token}/native-app-icon.png` capability URL.
    pub fn mint_native_app_icon_for_bundle(
        &self,
        bundle_path: &str,
        allow_subprocess: bool,
    ) -> Result<AssetUrl, AssetError> {
        let cache_filename = self
            .app_icons
            .resolve_bundle_path(bundle_path, allow_subprocess)
            .map_err(|e| match e {
                app_icons::AppIconError::InvalidPath => AssetError::Outside,
                app_icons::AppIconError::NotFound => AssetError::NotFound,
                app_icons::AppIconError::Failed => AssetError::Storage,
            })?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
    }

    /// Pure lexical check (zero filesystem syscalls) returning `true` iff `bundle_path` is a
    /// clean `.app` path under one of this resolver's zero-TCC allowed application roots.
    pub fn is_app_bundle_path_allowed(&self, bundle_path: &str) -> bool {
        self.app_icons.is_path_within_allowed_roots(bundle_path)
    }

    /// Mints a capability URL for a native `.app` bundle icon ONLY if its PNG is already in the
    /// O(1) hot in-memory cache (zero `Info.plist`/`Resources` reads, zero subprocesses).
    pub fn mint_hot_cached_native_app_icon_for_bundle(
        &self,
        bundle_path: &str,
    ) -> Option<AssetUrl> {
        let cache_filename = self.app_icons.lookup_hot_cached_bundle_path(bundle_path)?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
            .ok()
    }

    /// Mints a capability URL for a native `.app` bundle icon ONLY if its PNG is already cached on
    /// disk (zero extraction, zero subprocesses).
    pub fn mint_cached_native_app_icon_for_bundle(&self, bundle_path: &str) -> Option<AssetUrl> {
        let cache_filename = self.app_icons.lookup_cached_bundle_path(bundle_path)?;
        self.mint(AssetSource::NativeAppIcon { cache_filename })
            .ok()
    }

    /// Validates and stores a bounded `data:image/png;base64,...` surface icon by SHA-256 hash.
    pub fn store_surface_icon_data_url(&self, data_url: &str) -> Option<String> {
        self.surface_icons.store_data_url(data_url)
    }

    /// Validates and stores raw PNG bytes for a surface tool icon by SHA-256 hash.
    pub fn store_surface_icon_png(&self, png_bytes: &[u8]) -> Option<String> {
        self.surface_icons.store_png(png_bytes)
    }

    /// Resolves a desktop `.app` bundle icon (reusing the native app icon disk cache) and stores
    /// it in the bounded surface-icon cache, returning its 64-hex SHA-256 hash.
    pub fn surface_icon_hash_for_bundle(
        &self,
        bundle_path: &str,
        allow_subprocess: bool,
    ) -> Option<String> {
        if let Some(cached) = self.surface_icons.lookup_bundle_hash(bundle_path) {
            return Some(cached);
        }
        let cache_filename = self
            .app_icons
            .resolve_bundle_path(bundle_path, allow_subprocess)
            .ok()?;
        let mut file = open_blob_no_follow(self.app_icons.cache_dir(), &cache_filename).ok()?;
        let mut bytes = Vec::new();
        use std::io::Read as _;
        file.by_ref()
            .take((surface_icons::MAX_SURFACE_ICON_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        let hash = self.surface_icons.store_png(&bytes)?;
        self.surface_icons
            .remember_bundle_hash(bundle_path.to_owned(), hash.clone());
        Some(hash)
    }

    /// Mints a private capability URL (`/api/assets/{token}/surface-icon.png`) for a cached
    /// surface icon identified by its 64-hex SHA-256 digest.
    pub fn mint_surface_icon(&self, icon_hash: &str) -> Result<AssetUrl, AssetError> {
        if !goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(icon_hash) {
            return Err(AssetError::InvalidId);
        }
        let cache_filename = format!("{icon_hash}.png");
        self.mint(AssetSource::SurfaceIcon { cache_filename })
    }

    #[cfg(test)]
    pub(crate) fn test_body_bytes_read(&self) -> u64 {
        self.test_body_bytes_read
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn reset_test_body_bytes_read(&self) {
        self.test_body_bytes_read
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    fn index_path(&self, thread_id: &ThreadId) -> Result<PathBuf, AssetError> {
        let dir = thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        Ok(dir.join(INDEX_FILE))
    }

    fn read_index(path: &Path) -> Result<Index, AssetError> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Index {
                    v: 1,
                    ..Index::default()
                });
            }
            Err(_) => return Err(AssetError::Storage),
            Ok(m) if !m.is_file() => return Err(AssetError::Storage),
            Ok(_) => {}
        }
        let bytes = std::fs::read(path).map_err(|_| AssetError::Storage)?;
        serde_json::from_slice(&bytes).map_err(|_| AssetError::Storage)
    }

    fn write_index(path: &Path, index: &Index) -> Result<(), AssetError> {
        let tmp = path.with_extension(format!("json.tmp-{}", rand::random::<u32>()));
        let bytes = serde_json::to_vec(index).map_err(|_| AssetError::Storage)?;
        let written = (|| {
            use std::io::Write;
            let mut f = create_owner_only_file(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(AssetError::Storage);
        }
        Ok(())
    }

    /// Why no thread write can succeed in this data folder now (the thread store's
    /// [crate::store::ThreadStore::write_refusal]): checked before anything is staged.
    pub(crate) fn write_refusal(&self) -> Option<String> {
        self.store.write_refusal()
    }

    /// Run a write into `thread_id`'s folder under the store's write gate
    /// ([crate::store::ThreadStore::with_thread_write_gate]): the thread's lock is held and the
    /// hot log passed the append's identity check for the whole of `write`. Writes nested in an
    /// outer gated write of the same thread (same OS thread) run inside it. The gate is always the
    /// first lock taken (before the index lock and the uploads' locks), so lock order is fixed.
    ///
    /// Lock rule: `write` must not call the store for this thread (the store's lock is held).
    pub(crate) fn gated<R>(
        &self,
        thread_id: &ThreadId,
        write: impl FnOnce() -> R,
    ) -> Result<R, GateRefusal> {
        if GATED.with(|g| g.borrow().contains(thread_id)) {
            return Ok(write());
        }
        struct Held;
        impl Drop for Held {
            fn drop(&mut self) {
                GATED.with(|g| {
                    g.borrow_mut().pop();
                });
            }
        }
        let mut write = Some(write);
        let mut out = None;
        let result = self.store.with_thread_write_gate(thread_id, &mut |_dir| {
            GATED.with(|g| g.borrow_mut().push(thread_id.clone()));
            let _held = Held;
            if let Some(write) = write.take() {
                out = Some(write());
            }
        });
        match result {
            Ok(()) => out.ok_or(GateRefusal::Refused),
            Err(crate::store::StoreError::ThreadMissing(_)) => Err(GateRefusal::Missing),
            Err(e) => {
                tracing::warn!(thread = %thread_id, error = %e, "write into the thread folder refused by the store's write gate");
                Err(GateRefusal::Refused)
            }
        }
    }

    /// Keep a file with the thread under its attachment id. The same bytes again answer the same
    /// ref; other bytes under that id are a conflict.
    pub fn put_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<BlobRef, AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let mime = normalize_thread_blob_mime(mime)
            .ok_or(AssetError::UnsupportedType)?
            .to_string();
        let cap = if mime == "text/html" {
            MAX_THREAD_HTML
        } else {
            MAX_THREAD_BLOB
        };
        if bytes.len() > cap {
            return Err(AssetError::TooLarge);
        }
        self.gated(thread_id, || {
            self.put_thread_blob_gated(thread_id, attachment_id, &mime, bytes)
        })?
    }

    /// [Self::put_thread_blob] under the write gate: the blob file is written here (never through
    /// the store, whose lock the gate holds).
    fn put_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<BlobRef, AssetError> {
        let path = self.index_path(thread_id)?;
        let _guard = self.index_lock.lock().expect("asset index");
        let mut index = Self::read_index(&path)?;
        let digest = sha256_hex(bytes);
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.sha256 == digest && entry.mime == mime {
                Ok(entry.blob.clone())
            } else {
                Err(AssetError::Conflict)
            };
        }
        let thread_dir = path.parent().ok_or(AssetError::Storage)?;
        let name = format!(
            "asset-{}-{:08x}.txt",
            extension_for(mime),
            rand::random::<u32>()
        );
        let blob = write_new_blob(thread_dir, &name, bytes)?;
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime: mime.to_string(),
                sha256: digest,
            },
        );
        if let Err(err) = Self::write_index(&path, &index) {
            let _ = std::fs::remove_file(thread_dir.join(&blob.path));
            return Err(err);
        }
        Ok(blob)
    }

    /// Keep a raster image from a completed tool output as a real image file under
    /// `<thread_dir>/blobs/<attachment_id>.<ext>` and record it in `assets.json` so
    /// `create_asset_url` and `/api/assets/{token}/{name}` serve it across reconnects, restarts,
    /// and Pen phone clients.
    ///
    /// Enforces [MAX_TOOL_OUTPUT_IMAGE_BYTES] and magic-byte sniffing restricted to the four safe
    /// raster formats (`image/png`, `image/jpeg`, `image/gif`, `image/webp`).
    pub fn put_tool_output_image_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        bytes: &[u8],
    ) -> Result<(&'static str, BlobRef), AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        if bytes.is_empty() {
            return Err(AssetError::UnsupportedType);
        }
        if bytes.len() > MAX_TOOL_OUTPUT_IMAGE_BYTES {
            return Err(AssetError::TooLarge);
        }
        let mime = match sniff_media_mime(bytes) {
            Some(m @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp")) => m,
            _ => return Err(AssetError::UnsupportedType),
        };
        let ext = extension_for(mime);
        let blob_name = format!("{attachment_id}.{ext}");
        if !valid_blob_name(&blob_name) {
            return Err(AssetError::InvalidId);
        }
        self.gated(thread_id, || {
            self.put_tool_output_image_blob_gated(thread_id, attachment_id, mime, &blob_name, bytes)
        })?
    }

    fn put_tool_output_image_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &'static str,
        blob_name: &str,
        bytes: &[u8],
    ) -> Result<(&'static str, BlobRef), AssetError> {
        let thread_dir =
            thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&thread_dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        let index_path = thread_dir.join(INDEX_FILE);
        let _guard = self.index_lock.lock().expect("asset index");
        let mut index = Self::read_index(&index_path)?;
        let digest = sha256_hex(bytes);
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.sha256 == digest && entry.mime == mime {
                Ok((mime, entry.blob.clone()))
            } else {
                Err(AssetError::Conflict)
            };
        }
        let blob = write_new_blob(&thread_dir, blob_name, bytes)?;
        let dest_path = thread_dir.join(&blob.path);
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime: mime.to_string(),
                sha256: digest,
            },
        );
        if let Err(err) = Self::write_index(&index_path, &index) {
            let _ = std::fs::remove_file(&dest_path);
            return Err(err);
        }
        Ok((mime, blob))
    }

    fn inspect_opened_asset_metadata(
        file: &mut std::fs::File,
        mime: &str,
    ) -> (Option<ImageDimensions>, Option<String>) {
        let file_revision = file
            .metadata()
            .ok()
            .and_then(|meta| strong_etag_from_metadata(&meta))
            .map(|etag| etag.trim_matches('"').to_owned())
            .filter(|rev| !rev.is_empty());
        let image_dimensions = if matches!(
            mime,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/apng"
        ) {
            dimensions::sniff_image_dimensions_from_file(file)
        } else {
            None
        };
        (image_dimensions, file_revision)
    }

    /// An attachment upload's blob, already published into the thread's blobs (uploads.rs), kept
    /// under its attachment id with [Self::put_thread_blob]'s rule: the same blob and bytes again
    /// change nothing, anything else under that id is a conflict. Any type is kept; one outside
    /// [normalize_thread_blob_mime] is served as a download-safe octet stream ([Self::read_thread_blob]).
    pub(crate) fn adopt_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        blob: &BlobRef,
        sha256: &str,
    ) -> Result<(), AssetError> {
        if !valid_new_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        self.gated(thread_id, || {
            self.adopt_thread_blob_gated(thread_id, attachment_id, mime, blob, sha256)
        })?
    }

    fn adopt_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        mime: &str,
        blob: &BlobRef,
        sha256: &str,
    ) -> Result<(), AssetError> {
        let mime = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let path = self.index_path(thread_id)?;
        let _guard = self.index_lock.lock().expect("asset index");
        let mut index = Self::read_index(&path)?;
        if let Some(entry) = index.attachments.get(attachment_id) {
            return if entry.blob == *blob && entry.sha256 == sha256 && entry.mime == mime {
                Ok(())
            } else {
                Err(AssetError::Conflict)
            };
        }
        index.v = 1;
        index.attachments.insert(
            attachment_id.to_string(),
            IndexEntry {
                blob: blob.clone(),
                mime,
                sha256: sha256.to_string(),
            },
        );
        Self::write_index(&path, &index)
    }

    /// Drop an attachment id's entry when it still names this blob (the upload sweep, before the
    /// blob itself goes). Best effort: a missing thread or index has nothing to drop.
    pub(crate) fn forget_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) {
        let _ = self.try_forget_thread_blob(thread_id, attachment_id, blob);
    }

    /// [`Self::forget_thread_blob`], reporting which step failed (a fixed kind, never a path)
    /// so a caller that must not leave a served blob behind can log it.
    pub(crate) fn try_forget_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) -> Result<(), &'static str> {
        self.gated(thread_id, || {
            self.try_forget_thread_blob_gated(thread_id, attachment_id, blob)
        })
        .map_err(|_| "write_gate")?
    }

    fn try_forget_thread_blob_gated(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
        blob: &BlobRef,
    ) -> Result<(), &'static str> {
        let path = self.index_path(thread_id).map_err(|_| "index_path")?;
        let _guard = self.index_lock.lock().expect("asset index");
        let mut index = Self::read_index(&path).map_err(|_| "read_index")?;
        if index
            .attachments
            .get(attachment_id)
            .is_some_and(|entry| entry.blob == *blob)
        {
            index.attachments.remove(attachment_id);
            Self::write_index(&path, &index).map_err(|_| "write_index")?;
        }
        Ok(())
    }

    /// The kept file and its type.
    pub fn read_thread_blob(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<(Vec<u8>, String), AssetError> {
        if !valid_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let path = self.index_path(thread_id)?;
        let entry = {
            let _guard = self.index_lock.lock().expect("asset index");
            Self::read_index(&path)?
                .attachments
                .get(attachment_id)
                .cloned()
                .ok_or(AssetError::NotFound)?
        };
        let bytes = self
            .store
            .read_blob(thread_id, &entry.blob)
            .map_err(|_| AssetError::NotFound)?;
        // Only a type this service keeps is served as such (an edited index serves bytes).
        let mime = normalize_thread_blob_mime(&entry.mime)
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((bytes, mime))
    }

    /// A URL for this source, valid for [TOKEN_TTL]. The source must exist now; it is checked
    /// again when served.
    pub fn mint(&self, source: AssetSource) -> Result<AssetUrl, AssetError> {
        let (name, mut file, mime) = match &source {
            AssetSource::ThreadMediaFile { thread_id, path } => {
                let (file, mime) = self.open_thread_media_file(thread_id, path)?;
                let name = Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(AssetError::Outside)?
                    .to_owned();
                (name, file, mime)
            }
            AssetSource::ThreadBlob {
                thread_id,
                attachment_id,
            } => {
                let (file, mime) = self.open_thread_blob_file(thread_id, attachment_id)?;
                let name = format!("{attachment_id}.{}", extension_for(&mime));
                (name, file, mime)
            }
            AssetSource::WorkspaceFile { cwd, relative_path } => {
                let (file, path) = crate::files::file_io::open_asset_file(
                    cwd,
                    relative_path,
                    self.internal_dir.as_deref(),
                )
                .map_err(|_| AssetError::Outside)?;
                let mime = content_type_for_path(&path).to_string();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                (name, file, mime)
            }
            AssetSource::NativeAppIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(cache_filename) {
                    return Err(AssetError::InvalidId);
                }
                let file = open_blob_no_follow(self.app_icons.cache_dir(), cache_filename)?;
                (
                    "native-app-icon.png".to_string(),
                    file,
                    "image/png".to_string(),
                )
            }
            AssetSource::SurfaceIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(cache_filename) {
                    return Err(AssetError::InvalidId);
                }
                let file = open_blob_no_follow(self.surface_icons.cache_dir(), cache_filename)?;
                (
                    "surface-icon.png".to_string(),
                    file,
                    "image/png".to_string(),
                )
            }
        };
        let (image_dimensions, file_revision) =
            Self::inspect_opened_asset_metadata(&mut file, &mime);
        drop(file);
        let now = now_ms();
        let encoded_name = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        // Reuse a still-fresh claim for deterministic cached native app & surface icons so
        // repeated renders keep a stable URL and never churn MAX_CLAIMS.
        if matches!(
            source,
            AssetSource::NativeAppIcon { .. } | AssetSource::SurfaceIcon { .. }
        ) {
            let min_reuse_expiry = now.saturating_add((TOKEN_TTL.as_millis() as u64) / 2);
            let claims = self.claims.lock().expect("asset claims");
            if let Some((existing_token, existing_claim)) = claims
                .iter()
                .find(|(_, c)| c.source == source && c.expires_at_ms > min_reuse_expiry)
            {
                return Ok(AssetUrl {
                    relative_url: format!("{ROUTE_PREFIX}/{existing_token}/{encoded_name}"),
                    expires_at: existing_claim.expires_at_ms,
                    image_dimensions,
                    file_revision,
                });
            }
        }
        let token: String = rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let expires_at_ms = now + TOKEN_TTL.as_millis() as u64;
        {
            let mut claims = self.claims.lock().expect("asset claims");
            claims.retain(|_, c| c.expires_at_ms > now);
            if claims.len() >= MAX_CLAIMS
                && let Some(oldest) = claims
                    .iter()
                    .min_by_key(|(_, c)| c.expires_at_ms)
                    .map(|(k, _)| k.clone())
            {
                claims.remove(&oldest);
            }
            claims.insert(
                token.clone(),
                Claim {
                    source,
                    expires_at_ms,
                },
            );
        }
        Ok(AssetUrl {
            relative_url: format!("{ROUTE_PREFIX}/{token}/{encoded_name}"),
            expires_at: expires_at_ms,
            image_dimensions,
            file_revision,
        })
    }

    /// Serve a minted URL: an unknown or expired token, or a source no longer valid, is not found.
    pub fn serve(&self, token: &str) -> Result<ServedAsset, AssetError> {
        self.serve_range(token, None)
    }

    /// Open the kept thread blob file symlink-safely without reading its payload into RAM.
    fn open_thread_blob_file(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<(std::fs::File, String), AssetError> {
        if !valid_attachment_id(attachment_id) {
            return Err(AssetError::InvalidId);
        }
        let thread_dir =
            thread_folder(&self.threads_dir, thread_id).ok_or(AssetError::InvalidId)?;
        if !std::fs::symlink_metadata(&thread_dir).is_ok_and(|m| m.is_dir()) {
            return Err(AssetError::NotFound);
        }
        let index_path = thread_dir.join(INDEX_FILE);
        let entry = {
            let _guard = self.index_lock.lock().expect("asset index");
            Self::read_index(&index_path)?
                .attachments
                .get(attachment_id)
                .cloned()
                .ok_or(AssetError::NotFound)?
        };
        let blob_name = entry
            .blob
            .path
            .strip_prefix("blobs/")
            .filter(|n| valid_blob_name(n))
            .ok_or(AssetError::NotFound)?;
        let blobs_dir = thread_dir.join("blobs");
        let file = open_blob_no_follow(&blobs_dir, blob_name)?;
        if self.write_refusal().is_none() {
            tighten_existing_dir(&blobs_dir);
            tighten_open_file(&file);
        }
        // Only a type this service keeps is served as such (an edited index serves bytes).
        let mime = normalize_thread_blob_mime(&entry.mime)
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((file, mime))
    }

    /// Resolve a minted token and open the underlying file (symlink-safely) with parsed range
    /// metadata, reading zero payload bytes.
    fn open_for_http(
        &self,
        token: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<OpenedAsset, AssetError> {
        let source = {
            let claims = self.claims.lock().expect("asset claims");
            let claim = claims.get(token).ok_or(AssetError::NotFound)?;
            if claim.expires_at_ms <= now_ms() {
                return Err(AssetError::NotFound);
            }
            claim.source.clone()
        };
        let (file, content_type, enforce_workspace_cap) = match source {
            AssetSource::ThreadMediaFile { thread_id, path } => {
                let (file, mime) = self.open_thread_media_file(&thread_id, &path)?;
                (file, mime, true)
            }
            AssetSource::ThreadBlob {
                thread_id,
                attachment_id,
            } => {
                let (file, mime) = self.open_thread_blob_file(&thread_id, &attachment_id)?;
                (file, mime, false)
            }
            AssetSource::WorkspaceFile { cwd, relative_path } => {
                // Resolved again with the asset rules and opened without following links (P3-F).
                let (file, path) = crate::files::file_io::open_asset_file(
                    &cwd,
                    &relative_path,
                    self.internal_dir.as_deref(),
                )
                .map_err(|_| AssetError::Outside)?;
                (file, content_type_for_path(&path).to_string(), true)
            }
            AssetSource::NativeAppIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(&cache_filename) {
                    return Err(AssetError::NotFound);
                }
                let file = open_blob_no_follow(self.app_icons.cache_dir(), &cache_filename)?;
                (file, "image/png".to_string(), false)
            }
            AssetSource::SurfaceIcon { cache_filename } => {
                if !app_icons::valid_icon_cache_filename(&cache_filename) {
                    return Err(AssetError::NotFound);
                }
                let file = open_blob_no_follow(self.surface_icons.cache_dir(), &cache_filename)?;
                (file, "image/png".to_string(), false)
            }
        };
        let meta = file.metadata().map_err(|_| AssetError::NotFound)?;
        let total = meta.len();
        let etag = strong_etag_from_metadata(&meta);
        let effective_range = if if_range_matches(if_range, etag.as_deref()) {
            range
        } else {
            None
        };
        match parse_range(effective_range, total) {
            RangeAsk::Unsatisfiable => Err(AssetError::Unsatisfiable(total)),
            RangeAsk::Bytes(start, end) => Ok(OpenedAsset {
                file,
                content_type,
                etag,
                total,
                range: Some((start, end)),
                enforce_workspace_cap,
            }),
            RangeAsk::Whole => {
                if enforce_workspace_cap && total > MAX_WORKSPACE_FILE {
                    return Err(AssetError::TooLarge);
                }
                Ok(OpenedAsset {
                    file,
                    content_type,
                    etag,
                    total,
                    range: None,
                    enforce_workspace_cap,
                })
            }
        }
    }

    /// [Self::serve] for an HTTP `Range` header: both workspace files and thread blobs answer a
    /// valid byte range with 206 Partial Content (`RangeAsk::Bytes`), or 416 when unsatisfiable
    /// (enabling video/audio scrubbing on thread attachments as well as large workspace file
    /// paging); a request without a range gets the whole asset.
    pub fn serve_range(&self, token: &str, range: Option<&str>) -> Result<ServedAsset, AssetError> {
        use std::io::{Read, Seek, SeekFrom};
        let opened = self.open_for_http(token, range, None)?;
        let _slot = WorkspaceRead::take(&self.workspace_reads).ok_or(AssetError::Busy)?;
        let mut file = opened.file;
        let total = opened.total;
        match opened.range {
            Some((start, end)) => {
                file.seek(SeekFrom::Start(start))
                    .map_err(|_| AssetError::NotFound)?;
                let mut bytes = Vec::new();
                file.take(end - start + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| AssetError::NotFound)?;
                #[cfg(test)]
                self.test_body_bytes_read
                    .fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::SeqCst);
                if bytes.is_empty() {
                    return Err(AssetError::Unsatisfiable(0));
                }
                let end = start + (bytes.len() as u64) - 1;
                Ok(ServedAsset {
                    bytes,
                    content_type: opened.content_type,
                    total,
                    range: Some((start, end)),
                })
            }
            None => {
                let mut bytes = Vec::new();
                if opened.enforce_workspace_cap {
                    file.take(MAX_WORKSPACE_FILE + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| AssetError::NotFound)?;
                    if bytes.len() as u64 > MAX_WORKSPACE_FILE {
                        return Err(AssetError::TooLarge);
                    }
                } else {
                    file.read_to_end(&mut bytes)
                        .map_err(|_| AssetError::NotFound)?;
                }
                #[cfg(test)]
                self.test_body_bytes_read
                    .fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::SeqCst);
                Ok(ServedAsset {
                    bytes,
                    content_type: opened.content_type,
                    total,
                    range: None,
                })
            }
        }
    }
}

/// v1 http.ts:118-145 response headers for an inline asset.
pub fn response_headers(content_type: &str) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("cache-control", "private, max-age=3600".to_string()),
        ("x-content-type-options", "nosniff".to_string()),
    ];
    let base = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if base == "text/html" {
        headers.push(("content-type", "text/html; charset=utf-8".to_string()));
        headers.push(("content-security-policy", HTML_CSP.to_string()));
    } else {
        headers.push(("content-type", base.clone()));
        if base.ends_with("/xml") || base.ends_with("+xml") || base.contains("/xml-") {
            headers.push(("content-security-policy", XML_CSP.to_string()));
        }
    }
    headers
}

/// GET /api/assets/{token}/{name}: no auth header (iframes and <img> cannot send one); the
/// unguessable token is the capability, as in v1.
///
/// CORS as v1's browser API layer for packaged servers (apps/server/src/httpBrowserCors.ts @916b5ccc1b2,
/// the non-credentialed wildcard): the app page is served from the desktop's own scheme, so the large-text
/// viewer's fetch() of a workspace file (a Range request, reading Content-Range) is cross-origin to this
/// port. No credentials are allowed, so the token stays the only capability; <img>/<iframe> loads are
/// unaffected.
fn with_cors(mut response: axum::response::Response) -> axum::response::Response {
    use axum::http::HeaderValue;
    let headers = response.headers_mut();
    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    headers.insert(
        "access-control-expose-headers",
        HeaderValue::from_static("content-range, accept-ranges, content-length, etag"),
    );
    response
}

fn refusal(status: axum::http::StatusCode) -> axum::response::Response {
    use axum::response::IntoResponse;
    with_cors(
        (
            status,
            [
                ("cache-control", "no-store"),
                ("x-content-type-options", "nosniff"),
            ],
        )
            .into_response(),
    )
}

fn stream_file_range(
    file: tokio::fs::File,
    length: u64,
    expected_etag: Option<String>,
    #[cfg(test)] test_bytes_read: Arc<std::sync::atomic::AtomicU64>,
) -> axum::body::Body {
    use tokio::io::AsyncReadExt;

    if length == 0 {
        return axum::body::Body::empty();
    }
    let buf_len = STREAM_CHUNK_SIZE.min(length as usize).max(1);
    let limited = file.take(length);
    let stream = futures_util::stream::try_unfold(
        (limited, vec![0u8; buf_len], expected_etag),
        move |(mut reader, mut buf, expected_etag)| {
            #[cfg(test)]
            let counter = test_bytes_read.clone();
            async move {
                let n = reader.read(&mut buf).await?;
                if n == 0 {
                    if reader.limit() > 0 {
                        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
                    }
                    Ok::<_, std::io::Error>(None)
                } else {
                    // Re-check the open descriptor's strong ETag before emitting the final chunk
                    // so an in-place modification mid-transfer aborts the stream before
                    // Content-Length completes instead of letting clients commit mixed bytes.
                    if reader.limit() == 0
                        && let Some(expected) = expected_etag.as_deref()
                    {
                        let meta = reader.get_ref().metadata().await?;
                        if strong_etag_from_metadata(&meta).as_deref() != Some(expected) {
                            return Err(std::io::Error::other("asset modified during read"));
                        }
                    }
                    #[cfg(test)]
                    counter.fetch_add(n as u64, std::sync::atomic::Ordering::SeqCst);
                    let chunk = axum::body::Bytes::copy_from_slice(&buf[..n]);
                    Ok(Some((chunk, (reader, buf, expected_etag))))
                }
            }
        },
    );
    axum::body::Body::from_stream(stream)
}

pub fn router(assets: Arc<AssetService>) -> axum::Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderName, HeaderValue, StatusCode};
    use axum::response::{IntoResponse, Response};
    use tokio::io::{AsyncSeekExt, SeekFrom};

    fn map_open_error(
        err: Result<Result<OpenedAsset, AssetError>, tokio::task::JoinError>,
    ) -> Response {
        match err {
            Ok(Err(AssetError::TooLarge)) => refusal(StatusCode::PAYLOAD_TOO_LARGE),
            Ok(Err(AssetError::Unsatisfiable(total))) => {
                let mut r = refusal(StatusCode::RANGE_NOT_SATISFIABLE);
                r.headers_mut()
                    .insert("accept-ranges", HeaderValue::from_static("bytes"));
                if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    r.headers_mut().insert("content-range", value);
                }
                r
            }
            Ok(Err(AssetError::Busy)) => {
                let mut r = refusal(StatusCode::SERVICE_UNAVAILABLE);
                r.headers_mut()
                    .insert("retry-after", HeaderValue::from_static("1"));
                r
            }
            _ => refusal(StatusCode::NOT_FOUND),
        }
    }

    fn build_asset_response(
        body: axum::body::Body,
        content_type: &str,
        etag: Option<&str>,
        total: u64,
        partial: Option<(u64, u64)>,
    ) -> Response {
        let content_length = match partial {
            Some((start, end)) => end - start + 1,
            None => total,
        };
        let mut response = Response::new(body);
        if let Some((start, end)) = partial {
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                response.headers_mut().insert("content-range", value);
            }
        }
        response.headers_mut().insert(
            axum::http::header::CONTENT_LENGTH,
            HeaderValue::from(content_length),
        );
        response
            .headers_mut()
            .insert("accept-ranges", HeaderValue::from_static("bytes"));
        if let Some(tag) = etag
            && let Ok(value) = HeaderValue::from_str(tag)
        {
            response
                .headers_mut()
                .insert(axum::http::header::ETAG, value);
        }
        for (name, value) in response_headers(content_type) {
            if let Ok(value) = HeaderValue::from_str(&value) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static(name), value);
            }
        }
        with_cors(response)
    }

    /// Preflight for a Range request Chromium does not treat as simple (several ranges, or a
    /// worker's explicit header set): GET with the Range header, cached 10 minutes as in v1.
    async fn preflight() -> Response {
        let mut response = with_cors(StatusCode::NO_CONTENT.into_response());
        let headers = response.headers_mut();
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("GET, HEAD, OPTIONS"),
        );
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("range, if-range"),
        );
        headers.insert("access-control-max-age", HeaderValue::from_static("600"));
        response
    }

    fn valid_asset_name(name: &str) -> bool {
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
    }

    async fn head(
        State(assets): State<Arc<AssetService>>,
        UrlPath((token, name)): UrlPath<(String, String)>,
        headers: axum::http::HeaderMap,
    ) -> Response {
        if !valid_asset_name(&name) {
            return refusal(StatusCode::BAD_REQUEST);
        }
        let range = headers
            .get(axum::http::header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_range = headers
            .get(axum::http::header::IF_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if let Some(response) =
            remote::serve_remote(&assets, &token, true, range.as_deref(), if_range.as_deref()).await
        {
            return response;
        }
        let opened = tokio::task::spawn_blocking(move || {
            assets.open_for_http(&token, range.as_deref(), if_range.as_deref())
        })
        .await;
        match opened {
            Ok(Ok(opened)) => {
                drop(opened.file);
                build_asset_response(
                    axum::body::Body::empty(),
                    &opened.content_type,
                    opened.etag.as_deref(),
                    opened.total,
                    opened.range,
                )
            }
            other => map_open_error(other),
        }
    }

    async fn get(
        State(assets): State<Arc<AssetService>>,
        UrlPath((token, name)): UrlPath<(String, String)>,
        headers: axum::http::HeaderMap,
    ) -> Response {
        if !valid_asset_name(&name) {
            return refusal(StatusCode::BAD_REQUEST);
        }
        let range = headers
            .get(axum::http::header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_range = headers
            .get(axum::http::header::IF_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if let Some(response) = remote::serve_remote(
            &assets,
            &token,
            false,
            range.as_deref(),
            if_range.as_deref(),
        )
        .await
        {
            return response;
        }
        #[cfg(test)]
        let test_counter = assets.test_body_bytes_read.clone();
        let opened = tokio::task::spawn_blocking(move || {
            assets.open_for_http(&token, range.as_deref(), if_range.as_deref())
        })
        .await;
        match opened {
            Ok(Ok(opened)) => {
                let (start, length) = match opened.range {
                    Some((start, end)) => (start, end - start + 1),
                    None => (0, opened.total),
                };
                let mut file = tokio::fs::File::from_std(opened.file);
                if start > 0 && file.seek(SeekFrom::Start(start)).await.is_err() {
                    return refusal(StatusCode::NOT_FOUND);
                }
                let body = stream_file_range(
                    file,
                    length,
                    opened.etag.clone(),
                    #[cfg(test)]
                    test_counter,
                );
                build_asset_response(
                    body,
                    &opened.content_type,
                    opened.etag.as_deref(),
                    opened.total,
                    opened.range,
                )
            }
            other => map_open_error(other),
        }
    }

    axum::Router::new()
        .route(
            "/api/assets/{token}/{name}",
            axum::routing::get(get).head(head).options(preflight),
        )
        .with_state(assets)
}

/// PUT or POST /api/attachments/upload/{token} (C5-36, [uploads]; v1's web client POSTs,
/// apps/web/src/lib/attachmentUploadQueue.ts:166, the contract names PUT: both behave the same).
/// The Content-Type is not read (v1 http.ts:651-688 checks only Content-Length). The body is exactly the upload's
/// `sizeBytes` raw bytes, streamed (the route reads the raw body, so axum's 2 MB default limit
/// does not apply; the upload's own size is the limit). 200 answers the [goat2_contracts::ChatAttachment]
/// JSON to name in send_input; 400, 404, 409, 413 and 503 (Retry-After: 1) as
/// [uploads::UploadError::status]. CORS as `/api/assets` (no credentials: the token is the only
/// capability), with a preflight for PUT, POST and a Content-Type.
pub fn upload_router(uploads: Arc<uploads::AttachmentUploads>) -> axum::Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderValue, StatusCode};
    use axum::response::{IntoResponse, Response};
    async fn preflight() -> Response {
        let mut response = with_cors(StatusCode::NO_CONTENT.into_response());
        let headers = response.headers_mut();
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("PUT, POST, OPTIONS"),
        );
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("content-type"),
        );
        headers.insert("access-control-max-age", HeaderValue::from_static("600"));
        response
    }
    async fn put(
        State(uploads): State<Arc<uploads::AttachmentUploads>>,
        UrlPath(token): UrlPath<String>,
        headers: axum::http::HeaderMap,
        body: axum::body::Body,
    ) -> Response {
        let content_length = headers
            .get(axum::http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        match uploads.put(token, content_length, body).await {
            Ok(attachment) => with_cors(
                (
                    StatusCode::OK,
                    [
                        ("cache-control", "no-store"),
                        ("x-content-type-options", "nosniff"),
                    ],
                    axum::Json(attachment),
                )
                    .into_response(),
            ),
            Err(e) => {
                let status =
                    StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut r = refusal(status);
                if e == uploads::UploadError::Busy {
                    r.headers_mut()
                        .insert("retry-after", HeaderValue::from_static("1"));
                }
                r
            }
        }
    }
    axum::Router::new()
        .route(
            "/api/attachments/upload/{token}",
            axum::routing::put(put).post(put).options(preflight),
        )
        .with_state(uploads)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// fuck-powershell case reserved-dos-device-names: an attachment id names a file
    /// (`blobs/<id>.<ext>`), and on Windows `CON.png` or `nul` opens a device in every folder.
    /// Thread folders move between hosts, so such an id is refused on every platform.
    #[test]
    fn attachment_ids_naming_a_dos_device_are_refused() {
        for bad in ["CON", "con", "Nul", "aux.png", "COM1", "lpt9.webp", "PRN."] {
            assert!(!valid_new_attachment_id(bad), "{bad}");
            // A blob already stored under such an id stays readable where it is a real file.
            assert_eq!(valid_attachment_id(bad), !cfg!(windows), "{bad}");
        }
        for ok in [
            "console",
            "COM10",
            "CON1",
            "nullable",
            "att-1",
            "bound-shot",
        ] {
            assert!(
                valid_new_attachment_id(ok) && valid_attachment_id(ok),
                "{ok}"
            );
        }
    }

    #[test]
    fn parse_range_handles_rfc_9110_cases() {
        assert_eq!(parse_range(None, 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes=0-9"), 100), RangeAsk::Bytes(0, 9));
        // Case-insensitive range unit.
        assert_eq!(parse_range(Some("Bytes=0-9"), 100), RangeAsk::Bytes(0, 9));
        assert_eq!(parse_range(Some("BYTES=10-"), 100), RangeAsk::Bytes(10, 99));
        assert_eq!(parse_range(Some("ByTeS=-5"), 100), RangeAsk::Bytes(95, 99));
        // Empty asset (total == 0): every valid byte range is unsatisfiable (416).
        assert_eq!(parse_range(Some("bytes=0-0"), 0), RangeAsk::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), RangeAsk::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-1"), 0), RangeAsk::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 0), RangeAsk::Unsatisfiable);
        // Out of bounds / zero suffix.
        assert_eq!(
            parse_range(Some("bytes=100-"), 100),
            RangeAsk::Unsatisfiable
        );
        assert_eq!(
            parse_range(Some("bytes=100-105"), 100),
            RangeAsk::Unsatisfiable
        );
        assert_eq!(parse_range(Some("bytes=-0"), 100), RangeAsk::Unsatisfiable);
        // Syntactically invalid ranges are ignored (200 Whole).
        assert_eq!(parse_range(Some("bytes=5-2"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes=+0-5"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes=0-+5"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes=-+5"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes=0-1, 4-5"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("bytes =0-1"), 100), RangeAsk::Whole);
        assert_eq!(parse_range(Some("items=0-1"), 100), RangeAsk::Whole);
        // Saturation near u64::MAX does not overflow.
        assert_eq!(
            parse_range(Some(&format!("bytes={}-", u64::MAX - 5)), u64::MAX),
            RangeAsk::Bytes(u64::MAX - 5, u64::MAX - 1)
        );
    }

    #[test]
    fn content_type_for_path_covers_media_and_images() {
        for (name, want) in [
            ("clip.mp4", "video/mp4"),
            ("clip.M4V", "video/mp4"),
            ("clip.webm", "video/webm"),
            ("clip.mov", "video/quicktime"),
            ("clip.ogv", "video/ogg"),
            ("clip.mkv", "video/x-matroska"),
            ("clip.avi", "video/x-msvideo"),
            ("song.mp3", "audio/mpeg"),
            ("song.wav", "audio/wav"),
            ("song.ogg", "audio/ogg"),
            ("song.oga", "audio/ogg"),
            ("song.opus", "audio/opus"),
            ("song.m4a", "audio/mp4"),
            ("song.aac", "audio/aac"),
            ("song.flac", "audio/flac"),
            ("song.weba", "audio/webm"),
            ("pic.png", "image/png"),
            ("pic.jpg", "image/jpeg"),
            ("pic.jpeg", "image/jpeg"),
            ("pic.jfif", "image/jpeg"),
            ("pic.gif", "image/gif"),
            ("pic.webp", "image/webp"),
            ("pic.avif", "image/avif"),
            ("pic.bmp", "image/bmp"),
            ("pic.ico", "image/x-icon"),
            ("pic.svg", "image/svg+xml"),
            ("pic.heic", "image/heic"),
            ("pic.heif", "image/heif"),
            ("pic.tif", "image/tiff"),
            ("pic.tiff", "image/tiff"),
            ("pic.apng", "image/apng"),
            ("doc.pdf", "application/pdf"),
            ("page.html", "text/html"),
            ("page.htm", "text/html"),
            ("unknown.xyz", "application/octet-stream"),
        ] {
            assert_eq!(content_type_for_path(Path::new(name)), want, "{name}");
        }
    }

    #[test]
    fn sniff_and_detect_safe_media_mime_preserve_security_invariants() {
        // Declared safe media types (including aliases and parameters) are normalized.
        assert_eq!(
            detect_safe_media_mime("video/mp4; codecs=avc1", None, None),
            "video/mp4"
        );
        assert_eq!(
            detect_safe_media_mime("audio/x-m4a", None, None),
            "audio/mp4"
        );
        assert_eq!(
            detect_safe_media_mime("audio/x-wav", None, None),
            "audio/wav"
        );
        assert_eq!(
            detect_safe_media_mime("audio/opus", None, None),
            "audio/opus"
        );
        assert_eq!(
            detect_safe_media_mime("image/avif", None, None),
            "image/avif"
        );
        assert_eq!(
            detect_safe_media_mime("image/heic", None, None),
            "image/heic"
        );

        // Security invariants: HTML, SVG, JS, XML, PDF never become inline types via upload detection.
        for bad in [
            "text/html",
            "text/html; charset=utf-8",
            "image/svg+xml",
            "application/xhtml+xml",
            "text/javascript",
            "application/pdf",
            "text/plain",
        ] {
            assert_eq!(
                detect_safe_media_mime(bad, Some("clip.mp4"), Some(b"\x00\x00\x00\x18ftypisom")),
                "application/octet-stream",
                "{bad}"
            );
        }
        // Generic MIME with .html or .svg filename never promotes even if bytes look like PNG.
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("evil.html"),
                Some(b"\x89PNG\r\n\x1a\n")
            ),
            "application/octet-stream"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("icon.svg"),
                Some(b"\x89PNG\r\n\x1a\n")
            ),
            "application/octet-stream"
        );

        // Generic/empty MIME falls back to safe media extension.
        assert_eq!(
            detect_safe_media_mime("application/octet-stream", Some("demo.mp4"), None),
            "video/mp4"
        );
        assert_eq!(
            detect_safe_media_mime("", Some("voice.flac"), None),
            "audio/flac"
        );
        assert_eq!(
            detect_safe_media_mime("binary/octet-stream", Some("shot.heic"), None),
            "image/heic"
        );

        // Generic MIME with unknown extension sniffs magic bytes accurately.
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00")
            ),
            "video/mp4"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00")
            ),
            "video/quicktime"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00")
            ),
            "audio/mp4"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x1a\x45\xdf\xa3\x93\x42\x82\x84webm")
            ),
            "video/webm"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x1a\x45\xdf\xa3\x93\x42\x82\x88matroska")
            ),
            "video/x-matroska"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"RIFF\x24\x00\x00\x00WAVEfmt ")
            ),
            "audio/wav"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"RIFF\x24\x00\x00\x00WEBPVP8 ")
            ),
            "image/webp"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"OggS\x00\x02\x00\x00")
            ),
            "audio/ogg"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"OggS\x00\x02\x80theora")
            ),
            "video/ogg"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"fLaC\x00\x00\x00\x22")
            ),
            "audio/flac"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"ID3\x04\x00\x00\x00")
            ),
            "audio/mpeg"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(&[0xFF, 0xFB, 0x90, 0x00])
            ),
            "audio/mpeg"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(&[0xFF, 0xF1, 0x50, 0x80])
            ),
            "audio/aac"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"\x89PNG\r\n\x1a\n")
            ),
            "image/png"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(&[0xFF, 0xD8, 0xFF, 0xE0])
            ),
            "image/jpeg"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"GIF89a\x01\x00")
            ),
            "image/gif"
        );
        assert_eq!(
            detect_safe_media_mime(
                "application/octet-stream",
                Some("blob.bin"),
                Some(b"plain text bytes")
            ),
            "application/octet-stream"
        );
    }

    #[tokio::test]
    async fn streaming_thread_blob_range_reads_seek_only_requested_slice_and_head_reads_zero_bytes()
    {
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{EngineConfig, FollowUpMode, ThreadCreated, ThreadKind};

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::new("thr-stream-range");
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap();
        store
            .create(
                &thread_id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "stream".into(),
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
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();

        let threads_dir = dir.path().join("threads");
        let assets = Arc::new(AssetService::new(
            threads_dir.clone(),
            store,
            Some(dir.path().to_path_buf()),
        ));

        // Create a 2 MiB deterministic media blob in `<thread>/blobs/large.mp4` (32x chunk size).
        let total: usize = 2 * 1024 * 1024;
        let payload: Vec<u8> = (0..total).map(|i| ((i * 31 + 17) % 251) as u8).collect();
        let blobs_dir = threads_dir.join(thread_id.as_str()).join("blobs");
        std::fs::create_dir_all(&blobs_dir).unwrap();
        std::fs::write(blobs_dir.join("large.mp4"), &payload).unwrap();
        let digest = sha256_hex(&payload);
        let blob_ref = BlobRef {
            path: "blobs/large.mp4".into(),
            size_bytes: total as u64,
        };
        assets
            .adopt_thread_blob(&thread_id, "vid-large", "video/mp4", &blob_ref, &digest)
            .unwrap();
        let blob_url = assets
            .mint(AssetSource::ThreadBlob {
                thread_id: thread_id.clone(),
                attachment_id: "vid-large".into(),
            })
            .unwrap();

        // Also prepare a 256 KiB workspace file.
        let ws = tempfile::tempdir().unwrap();
        let ws_payload: Vec<u8> = (0..(256 * 1024))
            .map(|i| ((i * 13 + 7) % 251) as u8)
            .collect();
        std::fs::write(ws.path().join("clip.webm"), &ws_payload).unwrap();
        let ws_url = assets
            .mint(AssetSource::WorkspaceFile {
                cwd: ws.path().to_str().unwrap().to_owned(),
                relative_path: "clip.webm".into(),
            })
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let assets_for_router = assets.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(assets_for_router))
                .await
                .unwrap();
        });
        let client = reqwest::Client::new();
        let full_blob = format!("http://{addr}{}", blob_url.relative_url);
        let full_ws = format!("http://{addr}{}", ws_url.relative_url);

        // 1. HEAD without Range -> 200 OK with full Content-Length and ZERO bytes read from disk.
        assets.reset_test_body_bytes_read();
        let r = client.head(&full_blob).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "video/mp4");
        assert_eq!(r.headers()["accept-ranges"], "bytes");
        assert_eq!(r.headers()["content-length"], total.to_string());
        assert!(r.bytes().await.unwrap().is_empty());
        assert_eq!(
            assets.test_body_bytes_read(),
            0,
            "HEAD must read 0 payload bytes"
        );

        // 2. HEAD with Range -> 206 Partial Content with exact Content-Range/Length and 0 bytes read.
        assets.reset_test_body_bytes_read();
        let r = client
            .head(&full_blob)
            .header("range", "bytes=1048576-1048703")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(
            r.headers()["content-range"],
            format!("bytes 1048576-1048703/{total}")
        );
        assert_eq!(r.headers()["content-length"], "128");
        assert!(r.bytes().await.unwrap().is_empty());
        assert_eq!(assets.test_body_bytes_read(), 0);

        // 3. HEAD with out-of-bounds Range -> 416 with bytes */total and 0 bytes read.
        assets.reset_test_body_bytes_read();
        let r = client
            .head(&full_blob)
            .header("range", format!("bytes={total}-"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 416);
        assert_eq!(r.headers()["content-range"], format!("bytes */{total}"));
        assert!(r.bytes().await.unwrap().is_empty());
        assert_eq!(assets.test_body_bytes_read(), 0);

        // 4. GET mid-file 64-byte Range at 1 MiB offset -> seeks directly, reads ONLY 64 bytes!
        assets.reset_test_body_bytes_read();
        let r = client
            .get(&full_blob)
            .header("range", "bytes=1048576-1048639")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(
            r.headers()["content-range"],
            format!("bytes 1048576-1048639/{total}")
        );
        assert_eq!(r.headers()["content-length"], "64");
        assert_eq!(
            r.bytes().await.unwrap().as_ref(),
            &payload[1_048_576..=1_048_639]
        );
        assert_eq!(
            assets.test_body_bytes_read(),
            64,
            "Range GET must seek and read only the requested 64 bytes, not the 2 MiB blob"
        );

        // 5. GET multi-chunk Range (200,000 bytes > 3x STREAM_CHUNK_SIZE) -> streams cleanly.
        assets.reset_test_body_bytes_read();
        let r = client
            .get(&full_blob)
            .header("range", "bytes=500000-699999")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.headers()["content-length"], "200000");
        assert_eq!(
            r.bytes().await.unwrap().as_ref(),
            &payload[500_000..=699_999]
        );
        assert_eq!(assets.test_body_bytes_read(), 200_000);

        // 6. GET suffix Range (bytes=-256) -> seeks to tail and reads only 256 bytes.
        assets.reset_test_body_bytes_read();
        let r = client
            .get(&full_blob)
            .header("range", "bytes=-256")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(
            r.headers()["content-range"],
            format!("bytes {}-{}/{total}", total - 256, total - 1)
        );
        assert_eq!(r.headers()["content-length"], "256");
        assert_eq!(r.bytes().await.unwrap().as_ref(), &payload[total - 256..]);
        assert_eq!(assets.test_body_bytes_read(), 256);

        // 7. GET open-ended Range (bytes=2097000-) -> reads only remaining 152 bytes.
        assets.reset_test_body_bytes_read();
        let start = total - 152;
        let r = client
            .get(&full_blob)
            .header("range", format!("bytes={start}-"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(
            r.headers()["content-range"],
            format!("bytes {start}-{}/{total}", total - 1)
        );
        assert_eq!(r.headers()["content-length"], "152");
        assert_eq!(r.bytes().await.unwrap().as_ref(), &payload[start..]);
        assert_eq!(assets.test_body_bytes_read(), 152);

        // 8. GET out-of-bounds Range -> 416 with 0 bytes read.
        assets.reset_test_body_bytes_read();
        let r = client
            .get(&full_blob)
            .header("range", format!("bytes={total}-"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 416);
        assert_eq!(r.headers()["content-range"], format!("bytes */{total}"));
        assert_eq!(assets.test_body_bytes_read(), 0);

        // 9. WorkspaceFile HEAD (0 bytes read) and Range (exact slice read).
        assets.reset_test_body_bytes_read();
        let r = client.head(&full_ws).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "video/webm");
        assert_eq!(r.headers()["content-length"], ws_payload.len().to_string());
        assert!(r.bytes().await.unwrap().is_empty());
        assert_eq!(assets.test_body_bytes_read(), 0);

        assets.reset_test_body_bytes_read();
        let r = client
            .get(&full_ws)
            .header("range", "bytes=131072-131199")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        let ws_etag = r.headers()["etag"].to_str().unwrap().to_owned();
        assert!(ws_etag.starts_with('"') && ws_etag.ends_with('"'));
        assert_eq!(
            r.bytes().await.unwrap().as_ref(),
            &ws_payload[131_072..=131_199]
        );
        assert_eq!(assets.test_body_bytes_read(), 128);

        // 9b. If-Range matching strong ETag returns 206; weak ETag, date, or stale ETag after file mutation falls back to 200 OK full body.
        let r = client
            .get(&full_ws)
            .header("range", "bytes=10-19")
            .header("if-range", &ws_etag)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.bytes().await.unwrap().as_ref(), &ws_payload[10..=19]);

        let r = client
            .get(&full_ws)
            .header("range", "bytes=10-19")
            .header("if-range", format!("W/{ws_etag}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.bytes().await.unwrap().len(), ws_payload.len());

        // Replace workspace file with a different payload of different length -> stale ETag falls back to 200 OK with new bytes.
        let ws_updated: Vec<u8> = vec![0xAB; 512];
        std::fs::write(ws.path().join("clip.webm"), &ws_updated).unwrap();
        let r = client
            .get(&full_ws)
            .header("range", "bytes=10-19")
            .header("if-range", &ws_etag)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_ne!(r.headers()["etag"].to_str().unwrap(), ws_etag);
        assert_eq!(r.bytes().await.unwrap().as_ref(), ws_updated.as_slice());

        // 10. Symlinked blob is refused (404, never followed).
        #[cfg(unix)]
        {
            let secret = dir.path().join("outside-secret.txt");
            std::fs::write(&secret, b"do-not-read").unwrap();
            std::fs::remove_file(blobs_dir.join("large.mp4")).unwrap();
            std::os::unix::fs::symlink(&secret, blobs_dir.join("large.mp4")).unwrap();
            assert_eq!(client.get(&full_blob).send().await.unwrap().status(), 404);
            assert_eq!(client.head(&full_blob).send().await.unwrap().status(), 404);
        }

        server.abort();
    }

    #[tokio::test]
    async fn native_app_icon_mints_reuses_claim_and_serves_png_over_http() {
        let dir = tempfile::tempdir().unwrap();
        let apps_root = dir.path().join("Applications");
        let cache_dir = dir.path().join("cache").join("native-app-icons");
        let bundle = apps_root.join("Safari.app");
        let res = bundle.join("Contents").join("Resources");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(
            bundle.join("Contents").join("Info.plist"),
            br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#,
        )
        .unwrap();
        let png64 = app_icons::tests::make_test_png(64, 64);
        let icns = app_icons::tests::make_test_icns(&[(b"ic11", &png64)]);
        std::fs::write(res.join("AppIcon.icns"), &icns).unwrap();

        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let resolver = app_icons::NativeAppIconResolver::with_config(
            cache_dir,
            vec![apps_root],
            64,
            1024 * 1024,
        );
        let assets = Arc::new(
            AssetService::new(
                dir.path().join("threads"),
                store,
                Some(dir.path().to_path_buf()),
            )
            .with_app_icons(resolver),
        );

        let url1 = assets
            .mint_native_app_icon_for_bundle(&bundle.to_string_lossy(), false)
            .expect("mint native app icon");
        assert!(url1.relative_url.ends_with("/native-app-icon.png"));

        // Second mint reuses the still-fresh capability token instead of churning claims.
        let url2 = assets
            .mint_cached_native_app_icon_for_bundle(&bundle.to_string_lossy())
            .expect("cached mint");
        assert_eq!(url1.relative_url, url2.relative_url);

        // Traversal is rejected with AssetError::Outside.
        assert_eq!(
            assets.mint_native_app_icon_for_bundle("/Applications/../etc/passwd.app", false),
            Err(AssetError::Outside)
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(assets)).await.unwrap();
        });

        let client = reqwest::Client::new();
        let full = format!("http://{addr}{}", url1.relative_url);
        let resp = client.get(&full).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["content-type"], "image/png");
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(resp.headers()["cache-control"], "private, max-age=3600");
        assert_eq!(resp.bytes().await.unwrap().as_ref(), png64.as_slice());

        server.abort();
    }

    #[tokio::test]
    async fn surface_icon_mint_and_serve_private_capability_url() {
        use base64::Engine as _;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let assets = Arc::new(AssetService::new(
            dir.path().join("threads"),
            Arc::new(store),
            Some(dir.path().to_path_buf()),
        ));

        let png32 = app_icons::tests::make_test_png(32, 32);
        let data_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png32)
        );
        let hash = assets
            .store_surface_icon_data_url(&data_url)
            .expect("store surface icon data url");

        let url1 = assets
            .mint_surface_icon(&hash)
            .expect("mint surface icon capability url");
        assert!(url1.relative_url.starts_with("/api/assets/"));
        assert!(url1.relative_url.ends_with("/surface-icon.png"));

        // Second mint reuses the still-fresh capability token instead of churning claims.
        let url2 = assets
            .mint_surface_icon(&hash)
            .expect("reuse surface icon capability url");
        assert_eq!(url1.relative_url, url2.relative_url);

        // Invalid hashes (traversal, uppercase, short) are rejected before touching disk.
        assert_eq!(
            assets.mint_surface_icon("../etc/passwd"),
            Err(AssetError::InvalidId)
        );
        assert_eq!(
            assets.mint_surface_icon(&hash.to_uppercase()),
            Err(AssetError::InvalidId)
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(assets)).await.unwrap();
        });

        let client = reqwest::Client::new();
        let full = format!("http://{addr}{}", url1.relative_url);
        let resp = client.get(&full).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["content-type"], "image/png");
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(resp.headers()["cache-control"], "private, max-age=3600");
        assert_eq!(resp.bytes().await.unwrap().as_ref(), png32.as_slice());

        server.abort();
    }

    #[tokio::test]
    async fn stream_file_range_aborts_if_file_is_modified_in_place_before_final_chunk() {
        use futures_util::StreamExt;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mutable.mp4");
        let total = STREAM_CHUNK_SIZE * 2;
        std::fs::write(&path, vec![0x11u8; total]).unwrap();

        let std_file = std::fs::File::open(&path).unwrap();
        let initial_etag = strong_etag_from_metadata(&std_file.metadata().unwrap()).unwrap();
        let mut stream = stream_file_range(
            tokio::fs::File::from_std(std_file),
            total as u64,
            Some(initial_etag),
            Arc::new(std::sync::atomic::AtomicU64::new(0)),
        )
        .into_data_stream();

        // First 64 KiB chunk streams immediately.
        let first = stream
            .next()
            .await
            .expect("first chunk")
            .expect("first chunk ok");
        assert_eq!(first.len(), STREAM_CHUNK_SIZE);

        // Mutate the file in place (same inode) before the final chunk is emitted.
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        writer.write_all(&vec![0x22u8; total + 17]).unwrap();
        writer.flush().unwrap();
        drop(writer);

        // Final chunk must fail with an I/O error instead of completing Content-Length with mixed bytes.
        let mut saw_error = false;
        while let Some(item) = stream.next().await {
            if item.is_err() {
                saw_error = true;
                break;
            }
        }
        assert!(
            saw_error,
            "expected stream_file_range to abort when underlying file changed in place mid-transfer"
        );
    }

    #[test]
    fn mint_populates_image_dimensions_and_file_revision_and_updates_on_edit() {
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{EngineConfig, FollowUpMode, ThreadCreated, ThreadKind};

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::new("thr-s3-meta");
        let ws = tempfile::tempdir().unwrap();
        let cwd = ws.path().to_str().unwrap().to_owned();
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": cwd
        }))
        .unwrap();
        store
            .create(
                &thread_id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "s3".into(),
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
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();

        let assets = AssetService::new(
            dir.path().join("threads"),
            store,
            Some(dir.path().to_path_buf()),
        );

        let make_png = |w: u32, h: u32| -> Vec<u8> {
            let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            out.extend_from_slice(&13u32.to_be_bytes());
            out.extend_from_slice(b"IHDR");
            out.extend_from_slice(&w.to_be_bytes());
            out.extend_from_slice(&h.to_be_bytes());
            out.extend_from_slice(&[8, 6, 0, 0, 0]);
            out
        };

        // Workspace image gets dimensions + revision; editing updates both.
        let shot = ws.path().join("shot.png");
        std::fs::write(&shot, make_png(640, 360)).unwrap();
        let first = assets
            .mint(AssetSource::WorkspaceFile {
                cwd: cwd.clone(),
                relative_path: "shot.png".into(),
            })
            .unwrap();
        assert_eq!(
            first.image_dimensions,
            Some(ImageDimensions {
                width: 640,
                height: 360
            })
        );
        assert!(
            first
                .file_revision
                .as_deref()
                .is_some_and(|r| !r.is_empty())
        );

        std::fs::write(&shot, [make_png(1280, 720), vec![0u8; 32]].concat()).unwrap();
        let edited = assets
            .mint(AssetSource::WorkspaceFile {
                cwd: cwd.clone(),
                relative_path: "shot.png".into(),
            })
            .unwrap();
        assert_eq!(
            edited.image_dimensions,
            Some(ImageDimensions {
                width: 1280,
                height: 720
            })
        );
        assert_ne!(edited.file_revision, first.file_revision);

        // Non-image workspace file omits image_dimensions but still carries file_revision.
        std::fs::write(ws.path().join("clip.mp4"), b"0123456789").unwrap();
        let video = assets
            .mint(AssetSource::WorkspaceFile {
                cwd: cwd.clone(),
                relative_path: "clip.mp4".into(),
            })
            .unwrap();
        assert_eq!(video.image_dimensions, None);
        assert!(video.file_revision.is_some());

        // ThreadBlob image also carries sniffed dimensions + file_revision.
        assets
            .put_thread_blob(&thread_id, "att-img", "image/png", &make_png(300, 200))
            .unwrap();
        let blob = assets
            .mint(AssetSource::ThreadBlob {
                thread_id: thread_id.clone(),
                attachment_id: "att-img".into(),
            })
            .unwrap();
        assert_eq!(
            blob.image_dimensions,
            Some(ImageDimensions {
                width: 300,
                height: 200
            })
        );
        assert!(blob.file_revision.is_some());

        // mint_remote preserves image_dimensions and file_revision from the owner AssetUrl.
        let relayed = assets.mint_remote("peer-node-1", &blob).unwrap();
        assert_eq!(relayed.image_dimensions, blob.image_dimensions);
        assert_eq!(relayed.file_revision, blob.file_revision);
    }

    #[cfg(unix)]
    #[test]
    fn thread_blobs_and_blobs_dir_enforce_owner_only_unix_modes() {
        use std::os::unix::fs::PermissionsExt;

        let mode_of = |p: &Path| {
            std::fs::symlink_metadata(p)
                .unwrap_or_else(|e| panic!("metadata for {}: {e}", p.display()))
                .permissions()
                .mode()
                & 0o777
        };

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
        let thread_id = ThreadId::new("thr-blob-perms");
        let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap();
        store
            .create(
                &thread_id,
                goat2_contracts::ThreadCreated {
                    kind: goat2_contracts::ThreadKind::User,
                    title: "blob perms".into(),
                    capability_ceiling: None,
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

        let threads_dir = dir.path().join("threads");
        let assets = AssetService::new(threads_dir.clone(), store, Some(dir.path().to_path_buf()));
        let blob_ref = assets
            .put_thread_blob(&thread_id, "att-perm", "text/html", b"<h1>hi</h1>")
            .unwrap();

        let thread_dir = threads_dir.join(thread_id.as_str());
        let blobs_dir = thread_dir.join("blobs");
        let blob_path = thread_dir.join(&blob_ref.path);
        let index_path = thread_dir.join(INDEX_FILE);
        assert_eq!(mode_of(&blobs_dir), 0o700, "blobs/ dir must be 0700");
        assert_eq!(mode_of(&blob_path), 0o600, "written blob file must be 0600");
        assert_eq!(mode_of(&index_path), 0o600, "assets.json must be 0600");

        // Legacy 0o755 / 0o644 blobs dir and file are tightened on open.
        std::fs::set_permissions(&blobs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&blob_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = assets
            .mint(AssetSource::ThreadBlob {
                thread_id: thread_id.clone(),
                attachment_id: "att-perm".into(),
            })
            .unwrap();
        assert_eq!(
            mode_of(&blobs_dir),
            0o700,
            "existing blobs/ dir must be tightened to 0700 on open"
        );
        assert_eq!(
            mode_of(&blob_path),
            0o600,
            "existing blob file must be tightened to 0600 on open"
        );
    }
}
