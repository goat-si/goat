//! Public UniFFI records, failure mapping, and one-shot completion slot for `PenHttpMedia`.

use crate::error::redact_error_message;
use crate::{PenChannel, PenPqMode};
use goat2_mobile_transport::pen::wire::{close_code, compiled_relays};
use goat2_mobile_transport::svc::Cancel;
use goat2_mobile_transport::svc::http_pool::PoolError;
use goat2_mobile_transport::svc::media_proxy::MediaProxyError;
use goat2_mobile_transport::svc::owner_gen::{OwnerError, OwnerFence};
use sha2::{Digest, Sha256};
use std::panic::AssertUnwindSafe;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpMediaConfig {
    pub channel: PenChannel,
    pub pq_mode: PenPqMode,
    /// Tests only: allow loopback direct candidates. `false` in the app.
    pub allow_loopback_direct: bool,
    /// The app keeps the channel's compiled relay allowlist.
    pub enforce_relay_allowlist: bool,
}

/// The app's configuration for `channel`.
#[uniffi::export]
pub fn default_pen_http_media_config(channel: PenChannel) -> PenHttpMediaConfig {
    PenHttpMediaConfig {
        channel,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: false,
        enforce_relay_allowlist: true,
    }
}

/// The checked-in relay list of `channel` (`pen/internal/relays`), so a Rust request needs no Go call to learn it.
#[uniffi::export]
pub fn pen_http_compiled_relays(channel: PenChannel) -> Vec<String> {
    std::panic::catch_unwind(|| compiled_relays(channel.into())).unwrap_or_default()
}

/// Default bounded disk-cache cap for cached Pen HTTP images and avatars (100 items).
pub const MEDIA_DISK_CACHE_MAX_IMAGES: u32 = 100;
/// Default bounded disk-cache byte cap for cached Pen HTTP images and avatars (48 MiB).
pub const MEDIA_DISK_CACHE_MAX_IMAGE_BYTES: u64 = 48 * 1024 * 1024;
/// Default bounded disk-cache cap for cached Pen HTTP videos (12 items).
pub const MEDIA_DISK_CACHE_MAX_VIDEOS: u32 = 12;
/// Default bounded disk-cache byte cap for cached Pen HTTP videos (96 MiB).
pub const MEDIA_DISK_CACHE_MAX_VIDEO_BYTES: u64 = 96 * 1024 * 1024;
/// Default TTL for cached Pen HTTP media entries (7 days in milliseconds).
pub const MEDIA_DISK_CACHE_DEFAULT_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Bucket kind for bounded Pen HTTP media disk caching.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, uniffi::Enum,
)]
#[serde(rename_all = "snake_case")]
pub enum PenMediaCacheKind {
    Image,
    Video,
}

/// Errors returned by [`super::requests::PenMediaDiskCache`]. Never panics across FFI.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenMediaCacheError {
    #[error("invalid media cache config: {reason}")]
    InvalidConfig { reason: String },
    #[error("invalid media cache path: {reason}")]
    InvalidPath { reason: String },
    #[error("media cache path escapes cache directory: {reason}")]
    PathEscape { reason: String },
    #[error("media cache entry of {bytes} bytes exceeds bucket limit of {max}")]
    TooLarge { bytes: u64, max: u64 },
    #[error("media cache I/O error: {reason}")]
    Io { reason: String },
    #[error("internal media cache error")]
    Internal,
}

/// Configuration for the bounded Pen HTTP media disk cache.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenMediaDiskCacheConfig {
    pub media_cache_dir: String,
    pub max_images: u32,
    pub max_image_bytes: u64,
    pub max_videos: u32,
    pub max_video_bytes: u64,
    pub ttl_ms: u64,
}

/// Default Pen HTTP media disk-cache configuration (100 images / 48 MiB, 12 videos / 96 MiB, 7d TTL).
#[uniffi::export]
pub fn default_pen_media_disk_cache_config(media_cache_dir: String) -> PenMediaDiskCacheConfig {
    PenMediaDiskCacheConfig {
        media_cache_dir,
        max_images: MEDIA_DISK_CACHE_MAX_IMAGES,
        max_image_bytes: MEDIA_DISK_CACHE_MAX_IMAGE_BYTES,
        max_videos: MEDIA_DISK_CACHE_MAX_VIDEOS,
        max_video_bytes: MEDIA_DISK_CACHE_MAX_VIDEO_BYTES,
        ttl_ms: MEDIA_DISK_CACHE_DEFAULT_TTL_MS,
    }
}

/// Reserved `.part` sink path and deterministic final cache path for a Pen HTTP media fetch.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenMediaDiskCacheReservation {
    pub cache_key: String,
    pub part_path: String,
    pub final_path: String,
}

/// Indexed Pen HTTP media cache entry persisted across launches.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct PenMediaDiskCacheEntry {
    pub cache_key: String,
    pub environment_id: String,
    pub path: String,
    pub kind: PenMediaCacheKind,
    pub file_path: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub created_at_ms: i64,
    pub last_accessed_at_ms: i64,
    pub expires_at_ms: i64,
}

/// Live counts and byte totals for the Pen HTTP media disk cache.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenMediaDiskCacheStats {
    pub image_count: u32,
    pub image_bytes: u64,
    pub video_count: u32,
    pub video_bytes: u64,
    pub evicted_entries: u32,
}

const MAX_MEDIA_CACHE_DIR_BYTES: usize = 1024;
pub(super) const MAX_MEDIA_ENV_ID_BYTES: usize = 256;
const MAX_MEDIA_PATH_BYTES: usize = 4096;
const MAX_MEDIA_CONTENT_TYPE_BYTES: usize = 256;
const MAX_MEDIA_CACHE_IMAGES_CAP: u32 = 10_000;
const MAX_MEDIA_CACHE_VIDEOS_CAP: u32 = 1_000;
const MAX_MEDIA_CACHE_IMAGE_BYTES_CAP: u64 = 1024 * 1024 * 1024;
const MAX_MEDIA_CACHE_VIDEO_BYTES_CAP: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MEDIA_CACHE_TTL_MS_CAP: u64 = 30 * 24 * 60 * 60 * 1000;

pub(super) fn validate_printable_field(
    label: &str,
    value: &str,
    max_bytes: usize,
) -> Result<(), PenMediaCacheError> {
    if value.is_empty() || value.len() > max_bytes || value.chars().any(char::is_control) {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("{label} must be 1..={max_bytes} printable bytes"),
        });
    }
    Ok(())
}

pub(super) fn validate_cache_dir_syntax(dir: &str) -> Result<(), PenMediaCacheError> {
    validate_printable_field("media_cache_dir", dir, MAX_MEDIA_CACHE_DIR_BYTES)?;
    let p = Path::new(dir);
    if !p.is_absolute() || p.parent().is_none() {
        return Err(PenMediaCacheError::InvalidPath {
            reason: "media_cache_dir must be a non-root absolute path".into(),
        });
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(PenMediaCacheError::PathEscape {
            reason: "media_cache_dir must not contain '..'".into(),
        });
    }
    Ok(())
}

pub(super) fn validate_disk_cache_config(
    cfg: &PenMediaDiskCacheConfig,
) -> Result<(), PenMediaCacheError> {
    validate_cache_dir_syntax(&cfg.media_cache_dir)?;
    if cfg.max_images == 0 || cfg.max_images > MAX_MEDIA_CACHE_IMAGES_CAP {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("max_images must be 1..={MAX_MEDIA_CACHE_IMAGES_CAP}"),
        });
    }
    if cfg.max_image_bytes == 0 || cfg.max_image_bytes > MAX_MEDIA_CACHE_IMAGE_BYTES_CAP {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("max_image_bytes must be 1..={MAX_MEDIA_CACHE_IMAGE_BYTES_CAP}"),
        });
    }
    if cfg.max_videos == 0 || cfg.max_videos > MAX_MEDIA_CACHE_VIDEOS_CAP {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("max_videos must be 1..={MAX_MEDIA_CACHE_VIDEOS_CAP}"),
        });
    }
    if cfg.max_video_bytes == 0 || cfg.max_video_bytes > MAX_MEDIA_CACHE_VIDEO_BYTES_CAP {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("max_video_bytes must be 1..={MAX_MEDIA_CACHE_VIDEO_BYTES_CAP}"),
        });
    }
    if cfg.ttl_ms == 0 || cfg.ttl_ms > MAX_MEDIA_CACHE_TTL_MS_CAP {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: format!("ttl_ms must be 1..={MAX_MEDIA_CACHE_TTL_MS_CAP}"),
        });
    }
    Ok(())
}

pub(super) fn derive_cache_key(
    environment_id: &str,
    path: &str,
    kind: PenMediaCacheKind,
) -> Result<String, PenMediaCacheError> {
    validate_printable_field("environment_id", environment_id, MAX_MEDIA_ENV_ID_BYTES)?;
    validate_printable_field("path", path, MAX_MEDIA_PATH_BYTES)?;
    let kind_tag = match kind {
        PenMediaCacheKind::Image => "image",
        PenMediaCacheKind::Video => "video",
    };
    let mut hasher = Sha256::new();
    hasher.update(b"goat2:media-disk-cache:v1\0");
    hasher.update(kind_tag.as_bytes());
    hasher.update(b"\0");
    hasher.update(environment_id.len().to_string().as_bytes());
    hasher.update(b":");
    hasher.update(environment_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(path.as_bytes());
    Ok(hex_lower(&hasher.finalize()))
}

pub(super) fn normalize_content_type(raw: &str) -> Result<String, PenMediaCacheError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("application/octet-stream".to_owned());
    }
    if trimmed.len() > MAX_MEDIA_CONTENT_TYPE_BYTES || trimmed.chars().any(char::is_control) {
        return Err(PenMediaCacheError::InvalidConfig {
            reason: "invalid content_type".into(),
        });
    }
    Ok(trimmed.to_owned())
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(super) fn is_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn is_cache_bin_name(name: &str) -> bool {
    name.strip_suffix(".bin").is_some_and(is_hex_64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenHttpFailureKind {
    Invalid,
    Retired,
    OwnerBusy,
    Canceled,
    Timeout,
    Dial,
    Http,
    TooLarge,
    Io,
    Resume,
    /// A Rust fault (a caught panic, a runtime that would not start): the group's fatal outcome.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpFailure {
    pub kind: PenHttpFailureKind,
    /// The promise rejection code: `ERR_PEN_REFUSED` (4401) and `ERR_PEN_OVER_CAP` (4430) as Go's module, else
    /// `ERR_PEN_HTTP_<KIND>`.
    pub code: String,
    pub close_code: Option<u16>,
    pub message: String,
}

impl PenHttpFailure {
    pub(super) fn new(
        kind: PenHttpFailureKind,
        close: Option<u16>,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        let (code, message) = match close {
            Some(close_code::NOT_ADMITTED) => (
                "ERR_PEN_REFUSED".to_owned(),
                format!("ERR_PEN_REFUSED: {message}"),
            ),
            Some(close_code::OVER_CAP) => (
                "ERR_PEN_OVER_CAP".to_owned(),
                format!("ERR_PEN_OVER_CAP: {message}"),
            ),
            _ => (format!("ERR_PEN_HTTP_{}", kind_code(kind)), message),
        };
        Self {
            kind,
            code,
            close_code: close,
            message,
        }
    }
}

fn kind_code(kind: PenHttpFailureKind) -> &'static str {
    match kind {
        PenHttpFailureKind::Invalid => "INVALID",
        PenHttpFailureKind::Retired => "RETIRED",
        PenHttpFailureKind::OwnerBusy => "OWNER_BUSY",
        PenHttpFailureKind::Canceled => "CANCELED",
        PenHttpFailureKind::Timeout => "TIMEOUT",
        PenHttpFailureKind::Dial => "DIAL",
        PenHttpFailureKind::Http => "HTTP",
        PenHttpFailureKind::TooLarge => "TOO_LARGE",
        PenHttpFailureKind::Io => "IO",
        PenHttpFailureKind::Resume => "RESUME",
        PenHttpFailureKind::Internal => "INTERNAL",
    }
}

pub(super) fn invalid(message: impl Into<String>) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Invalid, None, message)
}

pub(super) fn stopped() -> PenHttpFailure {
    PenHttpFailure::new(
        PenHttpFailureKind::Canceled,
        None,
        "the HTTP service stopped",
    )
}

pub(super) fn internal(message: &str) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Internal, None, message)
}

pub(super) fn from_pool(e: PoolError) -> PenHttpFailure {
    use PenHttpFailureKind as K;
    let message = redact_error_message(&e.to_string());
    match e {
        PoolError::Retired => PenHttpFailure::new(K::Retired, None, message),
        PoolError::OwnerBusy => PenHttpFailure::new(K::OwnerBusy, None, message),
        PoolError::Canceled => PenHttpFailure::new(K::Canceled, None, message),
        PoolError::Timeout => PenHttpFailure::new(K::Timeout, None, message),
        PoolError::Dial { code, .. } => PenHttpFailure::new(K::Dial, code, message),
        PoolError::Http(_) => PenHttpFailure::new(K::Http, None, message),
        // Header names and values can be quoted in these: keep only the first clause.
        PoolError::Invalid(inner) => {
            PenHttpFailure::new(K::Invalid, None, format!("svc: {}", redacted(&inner)))
        }
        PoolError::TooLarge(_) => PenHttpFailure::new(K::TooLarge, None, message),
        PoolError::Io(_) => PenHttpFailure::new(K::Io, None, message),
        PoolError::Resume(_) => PenHttpFailure::new(K::Resume, None, message),
    }
}

pub(super) fn from_owner(e: OwnerError) -> PenHttpFailure {
    from_pool(e.into())
}

/// The text of a refusal up to the first quote, colon or brace: the category, never a header name or value.
fn redacted(message: &str) -> &str {
    message
        .split(['"', ':', '{', '`'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// A request that failed after its owner was retired, or after it was cancelled, failed for that reason (a body cut by a
/// sweep or a cancel surfaces from hyper as an HTTP error).
pub(super) fn ended(e: PoolError, owner: Option<&OwnerFence>, cancel: &Cancel) -> PenHttpFailure {
    if owner.is_some_and(|f| !f.is_current()) {
        return from_pool(PoolError::Retired);
    }
    if cancel.is_canceled() {
        return from_pool(PoolError::Canceled);
    }
    from_pool(e)
}

pub(super) fn from_proxy(e: MediaProxyError) -> PenHttpFailure {
    let message = e.to_string();
    match e {
        MediaProxyError::Closed => PenHttpFailure::new(PenHttpFailureKind::Canceled, None, message),
        MediaProxyError::Retired => PenHttpFailure::new(PenHttpFailureKind::Retired, None, message),
        MediaProxyError::Invalid(_) => invalid(message),
        MediaProxyError::Random => internal(&message),
    }
}

/// Where a request's result goes. Called once; see the module invariants.
#[uniffi::export(foreign)]
pub trait PenHttpCompletion: Send + Sync {
    /// `{status, headers, contentType, bytesWritten}` (fetch), `{status, headers, contentType, body}` (upload) or
    /// `{url}` (media route).
    fn on_success(&self, result_json: String);
    fn on_failure(&self, failure: PenHttpFailure);
}

/// The terminal slot of one request's completion.
pub(super) struct Once {
    slot: Mutex<Option<Arc<dyn PenHttpCompletion>>>,
    callback_faults: Arc<AtomicU64>,
}

impl Once {
    pub(super) fn new(c: Arc<dyn PenHttpCompletion>, callback_faults: Arc<AtomicU64>) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(Some(c)),
            callback_faults,
        })
    }

    pub(super) fn deliver(&self, result: Result<String, PenHttpFailure>) {
        // Taken under the lock, called outside it.
        let Some(c) = lock(&self.slot).take() else {
            return;
        };
        let call = std::panic::catch_unwind(AssertUnwindSafe(|| match result {
            Ok(json) => c.on_success(json),
            Err(f) => c.on_failure(f),
        }));
        if call.is_err() {
            self.callback_faults.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Once {
    fn drop(&mut self) {
        // Nothing when already delivered.
        self.deliver(Err(stopped()));
    }
}

#[cfg(test)]
mod media_disk_cache_tests {
    use super::super::requests::{PenMediaDiskCache, pen_http_fetch_media_cache_dir};
    use super::*;
    use std::fs;
    use std::path::Path;

    fn write_part(part_path: &str, bytes: &[u8]) {
        fs::write(part_path, bytes).expect("write part file");
    }

    fn put(
        cache: &PenMediaDiskCache,
        env: &str,
        path: &str,
        kind: PenMediaCacheKind,
        bytes: &[u8],
        ctype: &str,
        now_ms: i64,
    ) -> PenMediaDiskCacheEntry {
        let res = cache
            .prepare_part_path(env.into(), path.into(), kind)
            .expect("prepare part");
        write_part(&res.part_path, bytes);
        cache
            .publish_part(
                env.into(),
                path.into(),
                kind,
                res.part_path,
                ctype.into(),
                now_ms,
            )
            .expect("publish part")
    }

    #[test]
    fn default_config_matches_cache_parity_ledger_limits() {
        let cfg = default_pen_media_disk_cache_config("/tmp/goat-media-cache".into());
        assert_eq!(cfg.media_cache_dir, "/tmp/goat-media-cache");
        assert_eq!(cfg.max_images, 100);
        assert_eq!(cfg.max_image_bytes, 48 * 1024 * 1024);
        assert_eq!(cfg.max_videos, 12);
        assert_eq!(cfg.max_video_bytes, 96 * 1024 * 1024);
        assert_eq!(cfg.ttl_ms, 7 * 24 * 60 * 60 * 1000);
    }

    #[test]
    fn atomic_part_publish_persists_across_reopen_and_enforces_7d_ttl() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = default_pen_media_disk_cache_config(
            dir.path().join("media").to_string_lossy().into_owned(),
        );
        let cache = PenMediaDiskCache::new(cfg.clone()).expect("new cache");
        let t0 = 1_700_000_000_000i64;
        let res = cache
            .prepare_part_path(
                "env-1".into(),
                "/api/assets/photo.png".into(),
                PenMediaCacheKind::Image,
            )
            .expect("prepare part");
        assert!(res.part_path.ends_with(".part") && res.final_path.ends_with(".bin"));
        write_part(&res.part_path, b"png-bytes-hello");
        let entry = cache
            .publish_part(
                "env-1".into(),
                "/api/assets/photo.png".into(),
                PenMediaCacheKind::Image,
                res.part_path.clone(),
                "image/png".into(),
                t0,
            )
            .expect("publish");
        assert!(!Path::new(&res.part_path).exists() && Path::new(&entry.file_path).is_file());
        assert_eq!(entry.size_bytes, 15);
        assert_eq!(
            entry.expires_at_ms,
            t0 + MEDIA_DISK_CACHE_DEFAULT_TTL_MS as i64
        );

        drop(cache);
        let reopened = PenMediaDiskCache::new(cfg).expect("reopen");
        let hit = reopened
            .lookup(
                "env-1".into(),
                "/api/assets/photo.png".into(),
                PenMediaCacheKind::Image,
                entry.expires_at_ms - 1,
            )
            .expect("lookup hit")
            .expect("cached entry");
        assert_eq!(
            fs::read(&hit.file_path).expect("read cached"),
            b"png-bytes-hello"
        );
        assert_eq!(hit.content_type, "image/png");
        assert_eq!(hit.last_accessed_at_ms, entry.expires_at_ms - 1);
        assert!(
            reopened
                .lookup(
                    "env-1".into(),
                    "/api/assets/photo.png".into(),
                    PenMediaCacheKind::Image,
                    entry.expires_at_ms
                )
                .expect("lookup expired")
                .is_none()
        );
        assert!(!Path::new(&entry.file_path).exists());
    }

    #[test]
    fn enforces_image_and_video_count_and_byte_lru_quotas_independently() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = PenMediaDiskCache::new(PenMediaDiskCacheConfig {
            media_cache_dir: dir.path().join("media").to_string_lossy().into_owned(),
            max_images: 2,
            max_image_bytes: 20,
            max_videos: 1,
            max_video_bytes: 30,
            ttl_ms: MEDIA_DISK_CACHE_DEFAULT_TTL_MS,
        })
        .expect("new cache");

        let e1 = put(
            &cache,
            "env-1",
            "/api/assets/i1",
            PenMediaCacheKind::Image,
            &[1u8; 10],
            "image/png",
            100,
        );
        let e2 = put(
            &cache,
            "env-1",
            "/api/assets/i2",
            PenMediaCacheKind::Image,
            &[2u8; 10],
            "image/png",
            200,
        );
        assert!(
            cache
                .lookup(
                    "env-1".into(),
                    "/api/assets/i1".into(),
                    PenMediaCacheKind::Image,
                    250
                )
                .expect("touch")
                .is_some()
        );
        let ev1 = put(
            &cache,
            "env-1",
            "/api/assets/v1.mp4",
            PenMediaCacheKind::Video,
            &[9u8; 25],
            "video/mp4",
            260,
        );
        let _e3 = put(
            &cache,
            "env-1",
            "/api/assets/i3",
            PenMediaCacheKind::Image,
            &[3u8; 10],
            "image/png",
            300,
        );

        assert!(
            Path::new(&e1.file_path).is_file(),
            "recently accessed i1 kept"
        );
        assert!(!Path::new(&e2.file_path).exists(), "LRU i2 evicted");
        assert!(
            Path::new(&ev1.file_path).is_file(),
            "video bucket unaffected"
        );

        let rv_big = cache
            .prepare_part_path(
                "env-1".into(),
                "/api/assets/vbig.mp4".into(),
                PenMediaCacheKind::Video,
            )
            .expect("rv_big");
        write_part(&rv_big.part_path, &[8u8; 31]);
        assert!(matches!(
            cache.publish_part(
                "env-1".into(),
                "/api/assets/vbig.mp4".into(),
                PenMediaCacheKind::Video,
                rv_big.part_path.clone(),
                "video/mp4".into(),
                310
            ),
            Err(PenMediaCacheError::TooLarge { bytes: 31, max: 30 })
        ));
        assert!(!Path::new(&rv_big.part_path).exists() && Path::new(&ev1.file_path).is_file());
    }

    #[test]
    fn rejects_path_escape_symlinks_and_supports_abort_and_env_purge() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = dir.path().join("outside.part");
        fs::write(&outside, b"outside").expect("write outside");
        let cache = PenMediaDiskCache::new(default_pen_media_disk_cache_config(
            dir.path().join("cache").to_string_lossy().into_owned(),
        ))
        .expect("new cache");

        assert!(matches!(
            cache.publish_part(
                "env-1".into(),
                "/api/assets/a".into(),
                PenMediaCacheKind::Image,
                outside.to_string_lossy().into_owned(),
                "image/png".into(),
                100
            ),
            Err(PenMediaCacheError::PathEscape { .. })
        ));
        assert!(outside.is_file() && !cache.abort_part(outside.to_string_lossy().into_owned()));

        #[cfg(unix)]
        {
            let res = cache
                .prepare_part_path(
                    "env-1".into(),
                    "/api/assets/sym".into(),
                    PenMediaCacheKind::Image,
                )
                .expect("prep sym");
            std::os::unix::fs::symlink(&outside, &res.part_path).expect("symlink");
            assert!(matches!(
                cache.publish_part(
                    "env-1".into(),
                    "/api/assets/sym".into(),
                    PenMediaCacheKind::Image,
                    res.part_path,
                    "image/png".into(),
                    100
                ),
                Err(PenMediaCacheError::PathEscape { .. })
            ));
        }

        let r_abort = cache
            .prepare_part_path(
                "env-1".into(),
                "/api/assets/cancel".into(),
                PenMediaCacheKind::Image,
            )
            .expect("r_abort");
        write_part(&r_abort.part_path, b"partial");
        assert!(
            cache.abort_part(r_abort.part_path.clone()) && !Path::new(&r_abort.part_path).exists()
        );

        let e1 = put(
            &cache,
            "env-1",
            "/api/assets/p",
            PenMediaCacheKind::Image,
            b"env1-img",
            "image/png",
            100,
        );
        let e2 = put(
            &cache,
            "env-2",
            "/api/assets/p",
            PenMediaCacheKind::Image,
            b"env2-img",
            "image/png",
            100,
        );
        assert_eq!(
            cache.purge_environment("env-1".into()).expect("purge env1"),
            1
        );
        assert!(!Path::new(&e1.file_path).exists() && Path::new(&e2.file_path).is_file());
        assert_eq!(
            cache
                .lookup(
                    "env-2".into(),
                    "/api/assets/p".into(),
                    PenMediaCacheKind::Image,
                    150
                )
                .expect("e2")
                .map(|e| e.size_bytes),
            Some(8)
        );
    }

    #[test]
    fn prune_sweeps_orphans_corrupt_index_recovers_and_fetch_json_extracts_media_cache_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache_dir = dir.path().join("media");
        let cache = PenMediaDiskCache::new(default_pen_media_disk_cache_config(
            cache_dir.to_string_lossy().into_owned(),
        ))
        .expect("new cache");

        let e1 = put(
            &cache,
            "env-1",
            "/api/assets/avatar",
            PenMediaCacheKind::Image,
            b"v1",
            "",
            1_000,
        );
        assert_eq!(e1.content_type, "application/octet-stream");
        let e2 = put(
            &cache,
            "env-1",
            "/api/assets/avatar",
            PenMediaCacheKind::Image,
            b"version-2",
            "image/webp",
            2_000,
        );
        assert_eq!(e2.size_bytes, 9);
        assert_eq!(cache.stats(2_500).expect("stats").image_bytes, 9);

        let orphan = cache_dir.join(format!("{}.bin", "a".repeat(64)));
        let unrelated = cache_dir.join("notes.txt");
        fs::write(&orphan, b"orphan").expect("write orphan");
        fs::write(&unrelated, b"keep").expect("write unrelated");
        assert_eq!(cache.prune(2_500).expect("prune").evicted_entries, 1);
        assert!(!orphan.exists() && unrelated.is_file());

        fs::write(cache_dir.join("index.json"), "{corrupt").expect("corrupt index");
        assert!(
            cache
                .lookup(
                    "env-1".into(),
                    "/api/assets/avatar".into(),
                    PenMediaCacheKind::Image,
                    2_600
                )
                .expect("recover")
                .is_none()
        );
        assert_eq!(cache.clear().expect("clear"), 0);

        let node =
            goat2_mobile_transport::pen::identity::PenIdentity::from_phone_noise_key([7u8; 32])
                .unwrap();
        let mut req = serde_json::json!({
            "requestId": "req-1", "noiseKey": "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3I",
            "nodeId": node.node_id(), "noisePub": node.noise_pub_b64(),
            "relays": ["https://relay.invalid"], "service": "goat2", "timeoutMs": 1000,
            "path": "/api/assets/a", "sinkPath": "/tmp/a.part",
            "mediaCacheDir": cache_dir.to_string_lossy().into_owned(),
        });
        assert_eq!(
            pen_http_fetch_media_cache_dir(req.to_string()).expect("dir"),
            Some(cache_dir.to_string_lossy().into_owned())
        );
        req["mediaCacheDir"] = serde_json::json!("/tmp/../escape");
        assert!(matches!(
            pen_http_fetch_media_cache_dir(req.to_string()),
            Err(PenMediaCacheError::PathEscape { .. })
        ));
    }

    #[test]
    fn cgate_hardening_rejects_symlink_dir_hardlinks_tampered_index_and_clock_skew() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real_target = dir.path().join("real");
        fs::create_dir_all(&real_target).expect("mkdir");
        #[cfg(unix)]
        {
            let sym_dir = dir.path().join("sym_cache");
            std::os::unix::fs::symlink(&real_target, &sym_dir).expect("symlink dir");
            assert!(matches!(
                PenMediaDiskCache::new(default_pen_media_disk_cache_config(
                    sym_dir.to_string_lossy().into_owned()
                )),
                Err(PenMediaCacheError::PathEscape { .. })
            ));
        }
        assert!(matches!(
            PenMediaDiskCache::new(default_pen_media_disk_cache_config("/".into())),
            Err(PenMediaCacheError::InvalidPath { .. })
        ));

        let cache_dir = dir.path().join("hardened");
        let cache = PenMediaDiskCache::new(default_pen_media_disk_cache_config(
            cache_dir.to_string_lossy().into_owned(),
        ))
        .expect("new cache");

        for bad in [
            cache_dir.join("INDEX.abc.json.part"),
            cache_dir.join(".part"),
            cache_dir.join("../escape.part"),
        ] {
            assert!(matches!(
                cache.publish_part(
                    "e".into(),
                    "/p".into(),
                    PenMediaCacheKind::Image,
                    bad.to_string_lossy().into_owned(),
                    "image/png".into(),
                    100
                ),
                Err(PenMediaCacheError::PathEscape { .. })
            ));
        }
        #[cfg(unix)]
        {
            let r = cache
                .prepare_part_path("e".into(), "/hl".into(), PenMediaCacheKind::Image)
                .expect("prep");
            write_part(&r.part_path, b"data");
            fs::hard_link(&r.part_path, dir.path().join("hardlink_alias")).expect("hardlink");
            assert!(matches!(
                cache.publish_part(
                    "e".into(),
                    "/hl".into(),
                    PenMediaCacheKind::Image,
                    r.part_path,
                    "image/png".into(),
                    100
                ),
                Err(PenMediaCacheError::PathEscape { .. })
            ));
        }

        let e2 = put(
            &cache,
            "env-2",
            "/secret",
            PenMediaCacheKind::Image,
            b"secret-img",
            "image/png",
            1_000,
        );
        let forged_idx = serde_json::json!({
            "v": 1, "entries": [{
                "cacheKey": e2.cache_key, "environmentId": "env-1", "path": "/secret",
                "kind": "image", "filePath": e2.file_path, "contentType": "image/png",
                "sizeBytes": 10, "createdAtMs": 1000, "lastAccessedAtMs": 1000,
                "expiresAtMs": 1000 + MEDIA_DISK_CACHE_DEFAULT_TTL_MS as i64
            }]
        });
        fs::write(cache_dir.join("index.json"), forged_idx.to_string()).expect("write forged");
        assert_eq!(
            cache
                .purge_environment("env-1".into())
                .expect("purge env-1"),
            0
        );
        assert!(
            Path::new(&e2.file_path).is_file(),
            "env-2 file survived tampered index"
        );

        let e3 = put(
            &cache,
            "env-3",
            "/skew",
            PenMediaCacheKind::Image,
            b"skew-img",
            "image/png",
            100_000_000,
        );
        assert!(
            cache
                .lookup(
                    "env-3".into(),
                    "/skew".into(),
                    PenMediaCacheKind::Image,
                    1_000
                )
                .expect("skew")
                .is_none()
        );
        assert!(!Path::new(&e3.file_path).exists());
    }
}
