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
pub(crate) mod dimensions;
mod host_media;
mod host_media_referenced;
mod html_list;
mod image_dedupe;
mod link_count;
pub mod surface_icons;
mod thread_folder_media;
#[cfg(all(test, unix))]
mod thread_folder_media_tests;
mod thread_media;
mod thread_referenced;
pub mod video_metadata;
pub use host_media::is_absolute_or_home_media_path;
pub use thread_media::is_absolute_media_path;
mod http;
pub mod remote;
mod serve;
mod service;
mod storage;
#[cfg(test)]
use http::stream_file_range;
pub use http::{
    IMMUTABLE_CACHE_CONTROL, REVALIDATED_CACHE_CONTROL, response_headers, router, upload_router,
};
use http::{refusal, with_cors};
pub use storage::content_type_for_path;
pub(crate) use storage::{
    create_owner_only_dir, create_owner_only_file, tighten_existing_dir, tighten_existing_file,
};
// Keeps the crate path this function had before the W3-2 split; no caller uses it there today.
#[allow(unused_imports)]
pub(crate) use storage::set_owner_only_mode;
use storage::{
    extension_for, open_blob_no_follow, tighten_open_file, valid_blob_name, write_new_blob,
};
pub mod uploads;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::mcp_app::{AssetUrl, ImageDimensions};
use goat2_contracts::{BlobRef, ThreadId};
use goat2_host_kit::streamed_file::StreamedFile;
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
/// Largest generated image blob persisted by `put_generated_media_blob` (20 MiB).
pub const MAX_GENERATED_IMAGE_BYTES: usize = goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES;
/// Largest generated video blob persisted by `put_generated_media_blob` (100 MiB).
pub const MAX_GENERATED_VIDEO_BYTES: usize = goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES;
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
/// Remote asset streams served concurrently (1 MiB chunks streamed over peer link; higher cap prevents
/// transient 503 Busy when Markdown tables load multiple remote images simultaneously).
const MAX_REMOTE_ASSET_READS: usize = 16;

/// One of the bounded concurrent read slots, given back when dropped.
struct WorkspaceRead<'a>(&'a std::sync::atomic::AtomicUsize);
impl<'a> WorkspaceRead<'a> {
    fn take(count: &'a std::sync::atomic::AtomicUsize) -> Option<Self> {
        Self::take_with_limit(count, MAX_WORKSPACE_READS)
    }

    fn take_with_limit(count: &'a std::sync::atomic::AtomicUsize, limit: usize) -> Option<Self> {
        use std::sync::atomic::Ordering;
        count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < limit).then_some(n + 1)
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

/// A remote streaming read slot held until its body ends.
struct OwnedRemoteRead(Arc<AssetService>);
impl OwnedRemoteRead {
    fn take_owned(assets: &Arc<AssetService>) -> Option<Self> {
        let slot = WorkspaceRead::take_with_limit(&assets.remote_reads, MAX_REMOTE_ASSET_READS)?;
        std::mem::forget(slot);
        Some(Self(assets.clone()))
    }
}
impl Drop for OwnedRemoteRead {
    fn drop(&mut self) {
        self.0
            .remote_reads
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Claims kept at once; the oldest go first when full.
const MAX_CLAIMS: usize = 4096;
/// Strict opaque-origin CSP for served HTML widgets (Part 12 Visualize): zero external network
/// egress, no `allow-same-origin`, no popups/downloads/frames/objects/workers.
pub const HTML_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'; sandbox allow-scripts allow-forms";
/// Sandboxed SVG documents may use inline styles and embedded data images only.
pub const XML_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'; sandbox";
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
    // The first box states its size: a small number, where text has letters.
    if bytes.len() >= 12 && bytes[..2] == [0, 0] && &bytes[4..8] == b"ftyp" {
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
    // ID3v2.2 to 2.4: the version byte is no letter, so text that begins with "ID3" is none.
    if bytes.starts_with(b"ID3") && matches!(bytes.get(3), Some(2..=4)) {
        return Some("audio/mpeg");
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF {
        // AAC ADTS frame sync (12 sync bits, layer == 00).
        if (bytes[1] & 0xF6) == 0xF0 {
            return Some("audio/aac");
        }
        // MPEG audio frame sync (11 sync bits, non-reserved version), layer II or III. Layer I would make
        // the byte order mark of UTF-16 text (FF FE) an MP3.
        if (bytes[1] & 0xE0) == 0xE0
            && (bytes[1] & 0x18) != 0x08
            && matches!(bytes[1] & 0x06, 0x02 | 0x04)
        {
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
    /// Owner-authorized local media/document file pinned to its canonical path and (on Unix)
    /// `(dev, ino)` so symlink swaps cannot pivot to secrets between mint and serve.
    HostMediaFile {
        canonical_path: PathBuf,
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
        mime: String,
        thread_id: Option<ThreadId>,
        allowed_network_root: Option<PathBuf>,
    },
    /// A host file outside the workspace that the thread's own assistant or tool output names (or a
    /// file inside a folder it names), pinned like [AssetSource::HostMediaFile] and served only as
    /// `application/octet-stream` (see `thread_referenced`).
    ThreadReferencedFile {
        canonical_path: PathBuf,
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
        thread_id: ThreadId,
    },
    NativeAppIcon {
        cache_filename: String,
    },
    SurfaceIcon {
        cache_filename: String,
    },
}

impl AssetSource {
    /// Whether every URL minted for this source names bytes that never change (P14-2), so the browser keeps
    /// them for a year without asking again ([IMMUTABLE_CACHE_CONTROL]) and a second mint may hand out the same
    /// URL (its cached copy is then a hit):
    /// - a thread blob (tool images, generated media, html.render pages, uploaded attachments): `assets.json`
    ///   pins one SHA-256 per attachment id, other bytes under that id are a `Conflict`, `write_new_blob` never
    ///   replaces a file, and attachment ids are fresh random ids (an upload's record keeps a discarded or swept
    ///   id, refusing another upload under it); once a discard or sweep drops the entry the token answers 404;
    /// - a surface icon: named by the SHA-256 of its PNG.
    ///
    /// Paths whose bytes can change in place (workspace, thread media, host media and thread-referenced files) are
    /// not, nor is a native app icon: its cache name hashes the icon's source (bundle, icon file, size, mtime),
    /// not its bytes, and an evicted name is extracted and written again under a live token. These keep
    /// [REVALIDATED_CACHE_CONTROL] and revalidate against their strong `ETag`. The match has no wildcard, so a
    /// new source has to choose.
    pub fn is_content_addressed(&self) -> bool {
        match self {
            Self::ThreadBlob { .. } | Self::SurfaceIcon { .. } => true,
            Self::ThreadMediaFile { .. }
            | Self::WorkspaceFile { .. }
            | Self::HostMediaFile { .. }
            | Self::ThreadReferencedFile { .. }
            | Self::NativeAppIcon { .. } => false,
        }
    }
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
    file_revision: Option<String>,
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
    remote_reads: std::sync::atomic::AtomicUsize,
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

/// An asset file opened symlink-safely with its size, normalized content type, strong ETag,
/// parsed range, and whether its source is content-addressed ([AssetSource::is_content_addressed]).
struct OpenedAsset {
    file: std::fs::File,
    /// The file, or the thread folder it is in, when deleting a thread may have to close it.
    within: Option<PathBuf>,
    content_type: String,
    etag: Option<String>,
    total: u64,
    range: Option<(u64, u64)>,
    enforce_workspace_cap: bool,
    immutable: bool,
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

/// Matches an HTTP `If-None-Match` header against a strong ETag (RFC 9110 §13.1.2).
fn if_none_match_matches(if_none_match: Option<&str>, etag: Option<&str>) -> bool {
    let (Some(raw), Some(tag)) = (if_none_match, etag) else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed == "*" {
        return true;
    }
    trimmed.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let normalized = candidate.strip_prefix("W/").unwrap_or(candidate);
        normalized == tag
    })
}

const STREAM_CHUNK_SIZE: usize = 64 * 1024;

#[cfg(all(test, unix))]
mod image_dedupe_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod rc_doc_img_closure_matrix_tests;

#[cfg(test)]
mod cache_policy_tests;

#[cfg(test)]
mod xml_csp_regression_tests {
    use super::XML_CSP;

    #[test]
    fn xml_csp_directives_are_explicit_and_sandboxed() {
        let directives: std::collections::HashMap<_, Vec<_>> = XML_CSP
            .split(';')
            .map(|directive| {
                let mut words = directive.split_whitespace();
                (words.next().unwrap(), words.collect())
            })
            .collect();
        for (name, expected) in [
            ("default-src", vec!["'none'"]),
            ("style-src", vec!["'unsafe-inline'"]),
            ("img-src", vec!["data:"]),
            ("font-src", vec!["'none'"]),
            ("connect-src", vec!["'none'"]),
            ("object-src", vec!["'none'"]),
            ("base-uri", vec!["'none'"]),
            ("form-action", vec!["'none'"]),
            ("webrtc", vec!["'block'"]),
            ("sandbox", vec![]),
        ] {
            assert_eq!(
                directives.get(name),
                Some(&expected),
                "incorrect CSP directive: {name}"
            );
        }
    }
}
