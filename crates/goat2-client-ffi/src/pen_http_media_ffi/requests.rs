//! Request deserialization, validation, zeroization, response formatting, and pinned media proxy upstream.

use super::dialer::{DialContext, DialShared, context_key};
use super::records::{
    MAX_MEDIA_ENV_ID_BYTES, PenHttpFailure, PenHttpFailureKind, PenMediaCacheError,
    PenMediaCacheKind, PenMediaDiskCacheConfig, PenMediaDiskCacheEntry,
    PenMediaDiskCacheReservation, PenMediaDiskCacheStats, derive_cache_key, hex_lower, invalid,
    is_cache_bin_name, is_hex_64, lock, normalize_content_type, validate_cache_dir_syntax,
    validate_disk_cache_config, validate_printable_field,
};
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_key_32, encode_b64url, valid_node_id, valid_service_name,
};
use goat2_mobile_transport::svc::BoxFuture;
use goat2_mobile_transport::svc::http_pool::{
    FetchResult, MAX_HTTP_TIMEOUT_MS, PoolError, PoolTarget, UploadResult,
};
use goat2_mobile_transport::svc::media_proxy::{
    MediaUpstream, PoolUpstream, UpstreamRequest, UpstreamResponse,
};
use goat2_mobile_transport::svc::owner_gen::valid_owner_name;
use hyper::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::panic::AssertUnwindSafe;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

/// A request JSON above this is refused unread; large upload bodies must use `sourcePath` or `upload_bytes`.
pub const MAX_HTTP_MEDIA_REQUEST_JSON_BYTES: u64 = 256 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_RELAYS: usize = 32;
/// Direct hint lines a request may carry (LAN discovery's and the QR's); the dial keeps Go's `NodeFromHints` rules: at
/// most 2 MagicDNS names, at most 16 checked literals, the rest dropped.
const MAX_DIRECT: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeFields {
    pub(super) request_id: String,
    pub(super) noise_key: String,
    pub(super) node_id: String,
    pub(super) noise_pub: String,
    #[serde(default)]
    pub(super) relays: Vec<String>,
    #[serde(default)]
    pub(super) direct: Vec<String>,
    pub(super) service: String,
    pub(super) timeout_ms: u64,
    #[serde(default)]
    pub(super) owner: Option<String>,
    #[serde(default)]
    pub(super) owner_gen: Option<u64>,
}

impl Drop for NodeFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FetchFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    #[serde(default)]
    pub(super) method: Option<String>,
    pub(super) path: String,
    #[serde(default)]
    pub(super) headers: Option<serde_json::Value>,
    pub(super) sink_path: String,
    #[serde(default)]
    pub(super) max_bytes: Option<u64>,
    #[serde(default)]
    pub(super) keep_partial: Option<bool>,
    #[serde(default)]
    pub(super) append_on206: Option<bool>,
    #[serde(default)]
    pub(super) media_cache_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UploadFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    #[serde(default)]
    pub(super) method: Option<String>,
    pub(super) path: String,
    #[serde(default)]
    pub(super) headers: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) source_path: Option<String>,
    #[serde(default)]
    pub(super) body_base64: Option<String>,
    #[serde(default)]
    pub(super) body_text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloseIdleFields {
    pub(super) noise_key: String,
    pub(super) node_id: String,
}

impl Drop for CloseIdleFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RouteFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    pub(super) path: String,
}

pub(super) fn parse<T: DeserializeOwned>(json: String) -> Result<T, PenHttpFailure> {
    let json = Zeroizing::new(json);
    if json.len() as u64 > MAX_HTTP_MEDIA_REQUEST_JSON_BYTES {
        return Err(PenHttpFailure::new(
            PenHttpFailureKind::TooLarge,
            None,
            "request too large",
        ));
    }
    serde_json::from_str(&json).map_err(|e| {
        invalid(format!(
            "malformed request ({:?} at line {} column {})",
            e.classify(),
            e.line(),
            e.column()
        ))
    })
}

/// One request's checked node fields.
pub(super) struct Prepared {
    pub(super) request_id: String,
    pub(super) target: PoolTarget,
    pub(super) ctx: Arc<DialContext>,
    pub(super) owner: Option<(String, u64)>,
}

fn line_ok(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains(['\n', '\r', '\0'])
}

pub(super) fn prepare(n: &NodeFields) -> Result<Prepared, PenHttpFailure> {
    if n.request_id.is_empty()
        || n.request_id.len() > MAX_REQUEST_ID_LEN
        || n.request_id.chars().any(char::is_control)
    {
        return Err(invalid("requestId must be 1..=128 printable characters"));
    }
    let mut key = decode_key_32(&n.noise_key).map_err(|_| invalid("invalid noiseKey"))?;
    let identity = PenIdentity::from_phone_noise_key(key);
    key.zeroize();
    let identity = identity.map_err(|_| invalid("invalid noiseKey"))?;
    let node_noise_pub = decode_key_32(&n.noise_pub).map_err(|_| invalid("invalid noisePub"))?;
    if !valid_node_id(&n.node_id) {
        return Err(invalid("invalid nodeId"));
    }
    if !valid_service_name(&n.service) {
        return Err(invalid("invalid service"));
    }
    if n.relays.len() > MAX_RELAYS || !n.relays.iter().all(|r| line_ok(r)) {
        return Err(invalid("each relay is one non-empty line"));
    }
    if n.direct.len() > MAX_DIRECT || !n.direct.iter().all(|r| line_ok(r)) {
        return Err(invalid("direct addresses are at most 64 lines"));
    }
    if n.relays.is_empty() && n.direct.is_empty() {
        return Err(invalid("at least one relay or direct address is required"));
    }
    if n.timeout_ms == 0 || n.timeout_ms > MAX_HTTP_TIMEOUT_MS {
        return Err(invalid(format!(
            "timeoutMs must be 1..{MAX_HTTP_TIMEOUT_MS}"
        )));
    }
    let owner = match (&n.owner, n.owner_gen) {
        (None, None) => None,
        (Some(o), Some(g)) if valid_owner_name(o) && g >= 1 => Some((o.clone(), g)),
        _ => return Err(invalid("owner and ownerGen go together")),
    };
    let target = PoolTarget {
        phone_key: identity.noise_pub_b64(),
        node_id: n.node_id.clone(),
        node_noise_pub: encode_b64url(&node_noise_pub),
        service: n.service.clone(),
    };
    Ok(Prepared {
        request_id: n.request_id.clone(),
        target,
        ctx: Arc::new(DialContext {
            identity,
            node_noise_pub,
            relays: n.relays.clone(),
            direct: n.direct.clone(),
            timeout: Duration::from_millis(n.timeout_ms),
            owner: owner.as_ref().map(|(o, _)| o.clone()),
        }),
        owner,
    })
}

/// A path, or a `file://` URI (percent-decoded), as the Go module's `normalizeFilePath`.
pub(super) fn file_path(raw: &str, label: &str) -> Result<PathBuf, PenHttpFailure> {
    if raw.starts_with("file://") {
        return url::Url::parse(raw)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .ok_or_else(|| invalid(format!("invalid {label}")));
    }
    if !line_ok(raw) {
        return Err(invalid(format!("invalid {label}")));
    }
    Ok(PathBuf::from(raw))
}

pub(super) fn method(raw: &str) -> Result<Method, PenHttpFailure> {
    Method::from_bytes(raw.as_bytes()).map_err(|_| invalid("invalid method"))
}

pub(super) fn headers_json(h: &Option<serde_json::Value>) -> String {
    h.as_ref().map(|v| v.to_string()).unwrap_or_default()
}

fn headers_value(json: &str) -> serde_json::Value {
    serde_json::from_str(json).unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) fn fetch_json(r: FetchResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "bytesWritten": r.bytes_written,
    })
    .to_string()
}

pub(super) fn upload_json(r: UploadResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "body": r.body,
    })
    .to_string()
}

/// [PoolUpstream] that pins the route's dial context while its request dials.
pub(super) struct PinnedUpstream {
    pub(super) pool: PoolUpstream,
    pub(super) dialer: Arc<DialShared>,
}

impl MediaUpstream for PinnedUpstream {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        let ctx = req
            .context
            .clone()
            .and_then(|c| c.downcast::<DialContext>().ok());
        if let Some(c) = &ctx {
            let owner = req
                .owner
                .as_ref()
                .map(|t| (t.fence().owner().name(), t.fence().generation()));
            self.dialer.remember(context_key(&req.target, owner), c);
        }
        let fetch = self.pool.fetch(req);
        Box::pin(async move {
            let out = fetch.await;
            drop(ctx);
            out
        })
    }
}

const MEDIA_CACHE_INDEX_FILENAME: &str = "index.json";
const MEDIA_CACHE_INDEX_VERSION: u32 = 1;
const MAX_MEDIA_CACHE_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_BACKWARD_CLOCK_SKEW_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCacheIndex {
    v: u32,
    entries: Vec<PenMediaDiskCacheEntry>,
}

/// Extracts and validates the optional `mediaCacheDir` field from a Pen HTTP fetch request JSON.
#[uniffi::export]
pub fn pen_http_fetch_media_cache_dir(
    request_json: String,
) -> Result<Option<String>, PenMediaCacheError> {
    guard_cache(|| {
        let req: FetchFields = parse(request_json)
            .map_err(|f| PenMediaCacheError::InvalidConfig { reason: f.message })?;
        match req.media_cache_dir {
            Some(dir) => {
                validate_cache_dir_syntax(&dir)?;
                Ok(Some(dir))
            }
            None => Ok(None),
        }
    })
}

/// Bounded, cross-launch disk cache index for Pen HTTP media fetches (`media_cache_dir`,
/// 100 images / 48 MiB, 12 videos / 96 MiB, 7d TTL, atomic `.part` publish).
#[derive(uniffi::Object)]
pub struct PenMediaDiskCache {
    config: PenMediaDiskCacheConfig,
    canonical_dir: PathBuf,
    lock: Mutex<()>,
}

#[uniffi::export]
impl PenMediaDiskCache {
    /// Opens or creates `config.media_cache_dir` and validates bounded image/video/TTL caps.
    #[uniffi::constructor]
    pub fn new(config: PenMediaDiskCacheConfig) -> Result<Arc<Self>, PenMediaCacheError> {
        guard_cache(move || {
            validate_disk_cache_config(&config)?;
            let canonical_dir = ensure_cache_dir(&config.media_cache_dir)?;
            Ok(Arc::new(Self {
                config,
                canonical_dir,
                lock: Mutex::new(()),
            }))
        })
    }

    pub fn config(&self) -> PenMediaDiskCacheConfig {
        self.config.clone()
    }

    /// Computes the deterministic, collision-free SHA-256 hex key for `(environment_id, path, kind)`.
    pub fn cache_key(
        &self,
        environment_id: String,
        path: String,
        kind: PenMediaCacheKind,
    ) -> Result<String, PenMediaCacheError> {
        guard_cache(|| derive_cache_key(&environment_id, &path, kind))
    }

    /// Reserves a unique `.part` sink path inside `media_cache_dir` for `PenHttpMedia::fetch_to_sink`.
    pub fn prepare_part_path(
        &self,
        environment_id: String,
        path: String,
        kind: PenMediaCacheKind,
    ) -> Result<PenMediaDiskCacheReservation, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let cache_key = derive_cache_key(&environment_id, &path, kind)?;
            let canonical_dir = ensure_cache_dir(&self.config.media_cache_dir)?;
            if canonical_dir != self.canonical_dir {
                return Err(PenMediaCacheError::PathEscape {
                    reason: "media_cache_dir drifted after initialization".into(),
                });
            }
            let nonce = random_hex_12()?;
            let part_path = canonical_dir.join(format!("{cache_key}.{nonce}.part"));
            let final_path = canonical_dir.join(format!("{cache_key}.bin"));
            Ok(PenMediaDiskCacheReservation {
                cache_key,
                part_path: part_path.to_string_lossy().into_owned(),
                final_path: final_path.to_string_lossy().into_owned(),
            })
        })
    }

    /// Atomically publishes a completed `.part` file inside `media_cache_dir` to its final slot,
    /// enforces 7d TTL and per-bucket LRU quotas, and persists `index.json` atomically.
    pub fn publish_part(
        &self,
        environment_id: String,
        path: String,
        kind: PenMediaCacheKind,
        part_path: String,
        content_type: String,
        now_ms: i64,
    ) -> Result<PenMediaDiskCacheEntry, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let cache_key = derive_cache_key(&environment_id, &path, kind)?;
            let content_type = normalize_content_type(&content_type)?;
            let ttl_i64 = i64::try_from(self.config.ttl_ms).map_err(|_| {
                PenMediaCacheError::InvalidConfig {
                    reason: "ttl_ms exceeds i64::MAX".into(),
                }
            })?;
            let expires_at_ms =
                now_ms
                    .checked_add(ttl_i64)
                    .ok_or_else(|| PenMediaCacheError::InvalidConfig {
                        reason: "expires_at_ms overflow".into(),
                    })?;

            let resolved_part = self.resolve_confined_part(&part_path)?;
            let (file, meta) = open_regular_nofollow(&resolved_part)?;
            let size_bytes = meta.len();
            if size_bytes == 0 {
                drop(file);
                let _ = fs::remove_file(&resolved_part);
                return Err(PenMediaCacheError::InvalidPath {
                    reason: "part file is empty".into(),
                });
            }
            let max_bucket_bytes = self.max_bucket_bytes(kind);
            if size_bytes > max_bucket_bytes {
                drop(file);
                let _ = fs::remove_file(&resolved_part);
                return Err(PenMediaCacheError::TooLarge {
                    bytes: size_bytes,
                    max: max_bucket_bytes,
                });
            }
            file.sync_all().map_err(|e| PenMediaCacheError::Io {
                reason: format!("sync part file: {}", e.kind()),
            })?;
            drop(file);

            let final_path = self.canonical_dir.join(format!("{cache_key}.bin"));
            fs::rename(&resolved_part, &final_path).map_err(|e| PenMediaCacheError::Io {
                reason: format!("publish part file atomically: {}", e.kind()),
            })?;
            let pub_meta =
                fs::symlink_metadata(&final_path).map_err(|e| PenMediaCacheError::Io {
                    reason: format!("stat published media file: {}", e.kind()),
                })?;
            if !same_regular_identity(&meta, &pub_meta) {
                let _ = fs::remove_file(&final_path);
                return Err(PenMediaCacheError::PathEscape {
                    reason: "published media file identity drifted after rename".into(),
                });
            }

            let entry = PenMediaDiskCacheEntry {
                cache_key: cache_key.clone(),
                environment_id,
                path,
                kind,
                file_path: final_path.to_string_lossy().into_owned(),
                content_type,
                size_bytes,
                created_at_ms: now_ms,
                last_accessed_at_ms: now_ms,
                expires_at_ms,
            };

            let mut index = self.load_index();
            index.entries.retain(|e| e.cache_key != cache_key);
            index.entries.push(entry.clone());
            self.evict_expired_and_over_quota(&mut index, now_ms, Some(&cache_key));
            if !index.entries.iter().any(|e| e.cache_key == cache_key) {
                let _ = fs::remove_file(&final_path);
                return Err(PenMediaCacheError::Io {
                    reason: "published media entry was evicted before index persist".into(),
                });
            }
            if let Err(err) = self.persist_index(&index) {
                let _ = fs::remove_file(&final_path);
                return Err(err);
            }
            Ok(entry)
        })
    }

    /// Looks up a live, non-expired cached media file, verifying disk integrity and updating LRU.
    pub fn lookup(
        &self,
        environment_id: String,
        path: String,
        kind: PenMediaCacheKind,
        now_ms: i64,
    ) -> Result<Option<PenMediaDiskCacheEntry>, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let cache_key = derive_cache_key(&environment_id, &path, kind)?;
            let mut index = self.load_index();
            let Some(pos) = index.entries.iter().position(|e| e.cache_key == cache_key) else {
                return Ok(None);
            };
            let entry = &index.entries[pos];
            let final_path = self.canonical_dir.join(format!("{cache_key}.bin"));
            let valid_file = fs::symlink_metadata(&final_path).ok().is_some_and(|m| {
                m.file_type().is_file() && m.len() == entry.size_bytes && m.len() > 0
            });
            let expired = self.is_entry_expired(entry, now_ms);
            let scope_matches =
                entry.environment_id == environment_id && entry.path == path && entry.kind == kind;

            if expired || !valid_file || !scope_matches {
                index.entries.remove(pos);
                let _ = fs::remove_file(&final_path);
                let _ = self.persist_index(&index);
                return Ok(None);
            }

            if index.entries[pos].last_accessed_at_ms != now_ms {
                index.entries[pos].last_accessed_at_ms = now_ms;
                let _ = self.persist_index(&index);
            }
            let mut hit = index.entries[pos].clone();
            hit.file_path = final_path.to_string_lossy().into_owned();
            Ok(Some(hit))
        })
    }

    /// Safely unlinks an abandoned `.part` file inside `media_cache_dir`. Returns `true` if removed.
    pub fn abort_part(&self, part_path: String) -> bool {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = lock(&self.lock);
            let Ok(resolved) = self.resolve_confined_part(&part_path) else {
                return false;
            };
            let Ok(meta) = fs::symlink_metadata(&resolved) else {
                return false;
            };
            if !meta.file_type().is_file() {
                return false;
            }
            fs::remove_file(&resolved).is_ok()
        }))
        .unwrap_or(false)
    }

    /// Purges all cached media files and index entries belonging to `environment_id`.
    pub fn purge_environment(&self, environment_id: String) -> Result<u32, PenMediaCacheError> {
        guard_cache(|| {
            validate_printable_field("environment_id", &environment_id, MAX_MEDIA_ENV_ID_BYTES)?;
            let _guard = lock(&self.lock);
            let mut index = self.load_index();
            let mut removed = 0u32;
            index.entries.retain(|entry| {
                if entry.environment_id == environment_id {
                    let _ = fs::remove_file(
                        self.canonical_dir.join(format!("{}.bin", entry.cache_key)),
                    );
                    removed = removed.saturating_add(1);
                    false
                } else {
                    true
                }
            });
            if removed > 0 {
                self.persist_index(&index)?;
            }
            Ok(removed)
        })
    }

    /// Evicts expired entries, enforces image/video quotas, and sweeps orphaned `.bin` files.
    pub fn prune(&self, now_ms: i64) -> Result<PenMediaDiskCacheStats, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let mut index = self.load_index();
            let mut evicted = self.evict_expired_and_over_quota(&mut index, now_ms, None);
            evicted = evicted.saturating_add(self.sweep_orphan_bins(&index));
            self.persist_index(&index)?;
            Ok(self.compute_stats(&index, now_ms, evicted))
        })
    }

    /// Returns live non-expired counts and byte totals without mutating disk.
    pub fn stats(&self, now_ms: i64) -> Result<PenMediaDiskCacheStats, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let index = self.load_index();
            Ok(self.compute_stats(&index, now_ms, 0))
        })
    }

    /// Removes all cached media entries and `.bin`/`.part` files inside `media_cache_dir`.
    pub fn clear(&self) -> Result<u32, PenMediaCacheError> {
        guard_cache(|| {
            let _guard = lock(&self.lock);
            let index = self.load_index();
            let count = u32::try_from(index.entries.len()).unwrap_or(u32::MAX);
            if let Ok(read_dir) = fs::read_dir(&self.canonical_dir) {
                for entry in read_dir.flatten() {
                    let path = entry.path();
                    let name = entry.file_name();
                    let Some(name_str) = name.to_str() else {
                        continue;
                    };
                    if (is_cache_bin_name(name_str) || name_str.ends_with(".part"))
                        && fs::symlink_metadata(&path)
                            .ok()
                            .is_some_and(|m| m.file_type().is_file())
                    {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
            self.persist_index(&DiskCacheIndex {
                v: MEDIA_CACHE_INDEX_VERSION,
                entries: Vec::new(),
            })?;
            Ok(count)
        })
    }
}

impl PenMediaDiskCache {
    fn max_bucket_bytes(&self, kind: PenMediaCacheKind) -> u64 {
        match kind {
            PenMediaCacheKind::Image => self.config.max_image_bytes,
            PenMediaCacheKind::Video => self.config.max_video_bytes,
        }
    }

    fn is_entry_expired(&self, entry: &PenMediaDiskCacheEntry, now_ms: i64) -> bool {
        let Ok(ttl_i64) = i64::try_from(self.config.ttl_ms) else {
            return true;
        };
        entry.expires_at_ms <= now_ms
            || entry.expires_at_ms <= entry.created_at_ms
            || entry.expires_at_ms.saturating_sub(entry.created_at_ms) > ttl_i64
            || entry.expires_at_ms
                > now_ms
                    .saturating_add(ttl_i64)
                    .saturating_add(MAX_BACKWARD_CLOCK_SKEW_MS)
    }

    fn compute_stats(
        &self,
        index: &DiskCacheIndex,
        now_ms: i64,
        evicted_entries: u32,
    ) -> PenMediaDiskCacheStats {
        let (mut img_n, mut img_b, mut vid_n, mut vid_b) = (0u32, 0u64, 0u32, 0u64);
        for entry in &index.entries {
            if self.is_entry_expired(entry, now_ms) {
                continue;
            }
            match entry.kind {
                PenMediaCacheKind::Image => {
                    img_n = img_n.saturating_add(1);
                    img_b = img_b.saturating_add(entry.size_bytes);
                }
                PenMediaCacheKind::Video => {
                    vid_n = vid_n.saturating_add(1);
                    vid_b = vid_b.saturating_add(entry.size_bytes);
                }
            }
        }
        PenMediaDiskCacheStats {
            image_count: img_n,
            image_bytes: img_b,
            video_count: vid_n,
            video_bytes: vid_b,
            evicted_entries,
        }
    }

    fn resolve_confined_part(&self, raw: &str) -> Result<PathBuf, PenMediaCacheError> {
        let parsed = file_path(raw, "partPath")
            .map_err(|f| PenMediaCacheError::InvalidPath { reason: f.message })?;
        if parsed
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(PenMediaCacheError::PathEscape {
                reason: "partPath must not contain '..'".into(),
            });
        }
        let Some(file_name) = parsed.file_name().and_then(|n| n.to_str()) else {
            return Err(PenMediaCacheError::InvalidPath {
                reason: "partPath missing filename".into(),
            });
        };
        if file_name == ".part"
            || !file_name.ends_with(".part")
            || file_name.to_ascii_lowercase().starts_with("index.")
            || file_name.chars().any(char::is_control)
            || file_name.contains(['/', '\\'])
        {
            return Err(PenMediaCacheError::PathEscape {
                reason: "partPath must be a direct .part file inside media_cache_dir".into(),
            });
        }
        let Some(parent) = parsed.parent() else {
            return Err(PenMediaCacheError::PathEscape {
                reason: "partPath missing parent directory".into(),
            });
        };
        let canon_parent =
            fs::canonicalize(parent).map_err(|_| PenMediaCacheError::PathEscape {
                reason: "partPath parent does not resolve inside media_cache_dir".into(),
            })?;
        if canon_parent != self.canonical_dir {
            return Err(PenMediaCacheError::PathEscape {
                reason: "partPath escapes media_cache_dir".into(),
            });
        }
        Ok(canon_parent.join(file_name))
    }

    fn load_index(&self) -> DiskCacheIndex {
        let empty = || DiskCacheIndex {
            v: MEDIA_CACHE_INDEX_VERSION,
            entries: Vec::new(),
        };
        let path = self.canonical_dir.join(MEDIA_CACHE_INDEX_FILENAME);
        let Ok((file, meta)) = open_regular_nofollow(&path) else {
            return empty();
        };
        if meta.len() > MAX_MEDIA_CACHE_INDEX_BYTES {
            return empty();
        }
        let mut raw = Vec::new();
        if file
            .take(MAX_MEDIA_CACHE_INDEX_BYTES + 1)
            .read_to_end(&mut raw)
            .is_err()
            || (raw.len() as u64) > MAX_MEDIA_CACHE_INDEX_BYTES
        {
            return empty();
        }
        let Ok(mut idx) = serde_json::from_slice::<DiskCacheIndex>(&raw) else {
            return empty();
        };
        if idx.v != MEDIA_CACHE_INDEX_VERSION {
            return empty();
        }
        let mut seen = HashSet::new();
        idx.entries.retain(|e| {
            is_hex_64(&e.cache_key)
                && e.size_bytes > 0
                && e.size_bytes <= self.max_bucket_bytes(e.kind)
                && normalize_content_type(&e.content_type).is_ok()
                && derive_cache_key(&e.environment_id, &e.path, e.kind)
                    .ok()
                    .as_deref()
                    == Some(e.cache_key.as_str())
                && seen.insert(e.cache_key.clone())
        });
        idx
    }

    fn persist_index(&self, index: &DiskCacheIndex) -> Result<(), PenMediaCacheError> {
        let payload = serde_json::to_vec(index).map_err(|e| PenMediaCacheError::Io {
            reason: format!("serialize media cache index: {e}"),
        })?;
        let nonce = random_hex_12()?;
        let tmp_path = self.canonical_dir.join(format!("index.{nonce}.json.part"));
        let final_path = self.canonical_dir.join(MEDIA_CACHE_INDEX_FILENAME);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path).map_err(|e| PenMediaCacheError::Io {
            reason: format!("create temp media cache index: {}", e.kind()),
        })?;
        if let Err(e) = file.write_all(&payload).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(PenMediaCacheError::Io {
                reason: format!("write temp media cache index: {}", e.kind()),
            });
        }
        drop(file);
        if let Err(e) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(PenMediaCacheError::Io {
                reason: format!("publish media cache index atomically: {}", e.kind()),
            });
        }
        Ok(())
    }

    fn evict_expired_and_over_quota(
        &self,
        index: &mut DiskCacheIndex,
        now_ms: i64,
        protected_key: Option<&str>,
    ) -> u32 {
        let mut evicted = 0u32;
        index.entries.retain(|entry| {
            let final_path = self.canonical_dir.join(format!("{}.bin", entry.cache_key));
            let exists = fs::symlink_metadata(&final_path).ok().is_some_and(|m| {
                m.file_type().is_file() && m.len() == entry.size_bytes && m.len() > 0
            });
            if self.is_entry_expired(entry, now_ms) || !exists {
                let _ = fs::remove_file(&final_path);
                evicted = evicted.saturating_add(1);
                false
            } else {
                true
            }
        });
        evicted = evicted.saturating_add(self.evict_bucket(
            index,
            PenMediaCacheKind::Image,
            self.config.max_images as usize,
            self.config.max_image_bytes,
            now_ms,
            protected_key,
        ));
        evicted = evicted.saturating_add(self.evict_bucket(
            index,
            PenMediaCacheKind::Video,
            self.config.max_videos as usize,
            self.config.max_video_bytes,
            now_ms,
            protected_key,
        ));
        evicted
    }

    fn evict_bucket(
        &self,
        index: &mut DiskCacheIndex,
        kind: PenMediaCacheKind,
        max_count: usize,
        max_bytes: u64,
        now_ms: i64,
        protected_key: Option<&str>,
    ) -> u32 {
        let mut bucket: Vec<(bool, i64, i64, String, u64)> = index
            .entries
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| {
                (
                    protected_key.is_some_and(|pk| pk == e.cache_key),
                    e.last_accessed_at_ms.min(now_ms),
                    e.created_at_ms.min(now_ms),
                    e.cache_key.clone(),
                    e.size_bytes,
                )
            })
            .collect();
        let mut total_bytes: u64 = bucket
            .iter()
            .fold(0u64, |acc, (_, _, _, _, sz)| acc.saturating_add(*sz));
        let mut count = bucket.len();
        if count <= max_count && total_bytes <= max_bytes {
            return 0;
        }
        // Evict unprotected LRU entries first; protected newly-published key sorts last.
        bucket.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        let mut drop_keys = HashSet::new();
        for (_, _, _, key, sz) in bucket {
            if count <= max_count && total_bytes <= max_bytes {
                break;
            }
            let _ = fs::remove_file(self.canonical_dir.join(format!("{key}.bin")));
            drop_keys.insert(key);
            count = count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(sz);
        }
        let evicted = u32::try_from(drop_keys.len()).unwrap_or(u32::MAX);
        if !drop_keys.is_empty() {
            index.entries.retain(|e| !drop_keys.contains(&e.cache_key));
        }
        evicted
    }

    fn sweep_orphan_bins(&self, index: &DiskCacheIndex) -> u32 {
        let live: HashSet<&str> = index.entries.iter().map(|e| e.cache_key.as_str()).collect();
        let mut removed = 0u32;
        if let Ok(read_dir) = fs::read_dir(&self.canonical_dir) {
            for entry in read_dir.flatten() {
                let name = entry.file_name();
                if let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".bin"))
                    && is_hex_64(stem)
                    && !live.contains(stem)
                    && fs::symlink_metadata(entry.path())
                        .ok()
                        .is_some_and(|m| m.file_type().is_file())
                    && fs::remove_file(entry.path()).is_ok()
                {
                    removed = removed.saturating_add(1);
                }
            }
        }
        removed
    }
}

fn io_err(ctx: &str, e: std::io::Error) -> PenMediaCacheError {
    PenMediaCacheError::Io {
        reason: format!("{ctx}: {}", e.kind()),
    }
}

fn guard_cache<T>(
    f: impl FnOnce() -> Result<T, PenMediaCacheError>,
) -> Result<T, PenMediaCacheError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(PenMediaCacheError::Internal))
}

fn ensure_cache_dir(dir: &str) -> Result<PathBuf, PenMediaCacheError> {
    let path = Path::new(dir);
    if fs::symlink_metadata(path)
        .ok()
        .is_some_and(|m| !m.file_type().is_dir())
    {
        return Err(PenMediaCacheError::PathEscape {
            reason: "media_cache_dir must not be a symlink or non-directory".into(),
        });
    }
    fs::create_dir_all(path).map_err(|e| io_err("create media_cache_dir", e))?;
    let leaf = fs::symlink_metadata(path).map_err(|e| io_err("stat media_cache_dir", e))?;
    if !leaf.file_type().is_dir() {
        return Err(PenMediaCacheError::PathEscape {
            reason: "media_cache_dir must be a real directory".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    fs::canonicalize(path).map_err(|e| io_err("canonicalize media_cache_dir", e))
}

fn open_regular_nofollow(path: &Path) -> Result<(File, fs::Metadata), PenMediaCacheError> {
    let meta = fs::symlink_metadata(path).map_err(|e| PenMediaCacheError::InvalidPath {
        reason: format!("stat file: {}", e.kind()),
    })?;
    if !meta.file_type().is_file() {
        return Err(PenMediaCacheError::PathEscape {
            reason: "target must be a regular non-symlink file".into(),
        });
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(
            super::spill_dirfd_sys::flags::O_NOFOLLOW | super::spill_dirfd_sys::flags::O_NONBLOCK,
        );
    }
    let file = opts.open(path).map_err(|e| io_err("open file", e))?;
    let opened = file.metadata().map_err(|e| io_err("stat opened file", e))?;
    if !same_regular_identity(&meta, &opened) {
        return Err(PenMediaCacheError::PathEscape {
            reason: "file identity changed or hardlinked".into(),
        });
    }
    Ok((file, meta))
}

fn same_regular_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    if !a.file_type().is_file() || !b.file_type().is_file() || a.len() != b.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.nlink() != 1 || b.nlink() != 1 || a.dev() != b.dev() || a.ino() != b.ino() {
            return false;
        }
    }
    true
}

fn random_hex_12() -> Result<String, PenMediaCacheError> {
    let mut buf = [0u8; 12];
    getrandom::fill(&mut buf).map_err(|_| PenMediaCacheError::Io {
        reason: "entropy unavailable".into(),
    })?;
    Ok(hex_lower(&buf))
}
