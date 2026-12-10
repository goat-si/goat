//! Zero-TCC native macOS `.app` bundle icon resolver with pure-Rust `.icns` PNG extraction,
//! optional macOS `sips` downsampling fallback, and a bounded `<dataDir>/cache/native-app-icons/`
//! disk cache with LRU/size eviction.
//!
//! Security invariants:
//! - Rejects relative paths, `..` traversal, NUL/control characters, non-`.app` paths, and
//!   symlinked `.app` bundles or symlinked `Contents`/`Resources`/icon files (`O_NOFOLLOW`).
//! - Restricts `.app` bundle paths to canonicalized allowed application roots (default macOS
//!   system/user Applications directories, never `~/Desktop`, `~/Documents`, `~/Downloads`,
//!   iCloud Drive, or `/Volumes`), preventing macOS TCC Files & Folders prompts.
//! - Validates every output payload as a bounded PNG (`<= 256 KiB`, valid `IHDR` + `IEND`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

mod icon;
mod plist;
#[cfg(target_os = "macos")]
use icon::convert_plist_via_plutil;
use icon::{
    PNG_MAGIC, cache_filename_for_source, ensure_cache_dir, extract_icon_png,
    locate_bundle_icon_source, now_epoch_ms, open_regular_no_follow, read_bounded_no_follow,
};
pub use icon::{extract_png_from_icns, validate_png_dimensions};
use plist::read_info_plist_icon_names;
pub use plist::{parse_bplist_icon_names, parse_xml_plist_icon_names};

/// Subdirectory under `<data_dir>` holding cached 64x64 native app icon PNGs.
pub const CACHE_SUBDIR_REL: &str = "cache/native-app-icons";
/// Maximum Info.plist bytes read from disk.
const MAX_INFO_PLIST_BYTES: usize = 256 * 1024;
/// Maximum source icon file bytes (`.icns` / `.png`) read from disk.
const MAX_ICON_SOURCE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum cached/served PNG bytes for a single app icon.
pub const MAX_ICON_OUTPUT_BYTES: usize = 256 * 1024;
/// Maximum number of PNG entries retained in `<data_dir>/cache/native-app-icons/`.
const MAX_CACHE_ENTRIES: usize = 512;
/// Maximum total bytes retained in `<data_dir>/cache/native-app-icons/` (16 MiB).
const MAX_CACHE_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum entries scanned in `Contents/Resources/` during fallback icon discovery.
const MAX_RESOURCES_SCAN_ENTRIES: usize = 256;
/// Negative-lookup cache TTL so missing icons do not hammer disk or subprocesses.
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
/// Maximum chunks walked when parsing an `.icns` container.
const MAX_ICNS_CHUNKS: usize = 1024;
/// Maximum objects parsed from a binary plist (`bplist00`).
const MAX_BPLIST_OBJECTS: usize = 16_384;
/// Subprocess timeout for macOS `sips` / `plutil` fallbacks.
#[cfg(target_os = "macos")]
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(2);

/// Errors returned while validating or extracting a native app icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppIconError {
    /// Path traversal, symlink escape, non-`.app`, or outside allowed bundle roots.
    InvalidPath,
    /// App bundle or icon asset was not found, or unsupported on this platform.
    NotFound,
    /// Icon could not be read, decoded, or cached within bounds.
    Failed,
}

/// Strictly validates a content-addressed cached icon filename (`<64-lowercase-hex>.png`).
pub fn valid_icon_cache_filename(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".png") else {
        return false;
    };
    stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Allowed `.app` bundle root retaining both its configured path (for lexical pre-filtering
/// before any filesystem syscall) and its canonical path (for post-canonicalization boundary checks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedRoot {
    pub configured: PathBuf,
    pub canonical: PathBuf,
}

impl AllowedRoot {
    #[cfg(target_os = "macos")]
    fn from_path(path: PathBuf) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let canonical = fs::canonicalize(&path).ok()?;
        Some(Self {
            configured: path,
            canonical,
        })
    }

    fn matches_lexical(&self, path: &Path) -> bool {
        path.starts_with(&self.configured) || path.starts_with(&self.canonical)
    }
}

#[derive(Default)]
struct ResolverState {
    /// Cached PNG filename -> last accessed epoch ms (for LRU eviction).
    last_access_ms: HashMap<String, u64>,
    /// Lexical or canonical bundle path -> cached PNG filename (O(1) hot cache lookup).
    bundle_to_cache: HashMap<String, String>,
    /// Canonical or raw bundle path -> negative lookup expiration.
    negative_cache: HashMap<String, Instant>,
}

/// Resolves and caches native `.app` bundle icons as bounded PNG files.
pub struct NativeAppIconResolver {
    cache_dir: PathBuf,
    allowed_roots: Vec<AllowedRoot>,
    max_entries: usize,
    max_total_bytes: u64,
    // Cache maps remain usable independently if a writer panics mid-update.
    state: Mutex<ResolverState>,
}

impl NativeAppIconResolver {
    /// Builds a resolver storing cached PNGs under `<data_dir>/cache/native-app-icons/` with the
    /// platform's default zero-TCC allowed application roots.
    pub fn new(data_dir: &Path) -> Self {
        let cache_dir = data_dir.join("cache").join("native-app-icons");
        let allowed_roots = default_allowed_roots();
        Self {
            cache_dir,
            allowed_roots,
            max_entries: MAX_CACHE_ENTRIES,
            max_total_bytes: MAX_CACHE_TOTAL_BYTES,
            state: Mutex::new(ResolverState::default()),
        }
    }

    /// Builds a resolver with explicit allowed roots and cache bounds (used in tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_config(
        cache_dir: PathBuf,
        allowed_roots: Vec<PathBuf>,
        max_entries: usize,
        max_total_bytes: u64,
    ) -> Self {
        let roots = allowed_roots
            .into_iter()
            .filter_map(|p| {
                let canonical = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                if p.is_absolute() {
                    Some(AllowedRoot {
                        configured: p,
                        canonical,
                    })
                } else {
                    None
                }
            })
            .collect();
        Self {
            cache_dir,
            allowed_roots: roots,
            max_entries,
            max_total_bytes,
            state: Mutex::new(ResolverState::default()),
        }
    }

    /// Directory containing `<sha256>.png` cached icons.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Pure lexical check (zero filesystem syscalls) returning `true` iff `raw` is a clean
    /// absolute `.app` bundle path under one of the allowed roots.
    pub fn is_path_within_allowed_roots(&self, raw: &str) -> bool {
        lexical_bundle_path_allowed(raw, &self.allowed_roots).is_ok()
    }

    /// Validates `bundle_path` and resolves/caches its icon PNG, returning `<sha256>.png`.
    ///
    /// When `allow_subprocess` is `false` (used during `list_desktop_apps` batch enrichment),
    /// resolution uses only cached PNGs and fast pure-Rust XML/`bplist00`/`.icns` extraction and
    /// never spawns external processes (`sips`/`plutil`).
    pub fn resolve_bundle_path(
        &self,
        bundle_path: &str,
        allow_subprocess: bool,
    ) -> Result<String, AppIconError> {
        let canonical_bundle = validate_app_bundle_path(bundle_path, &self.allowed_roots)?;
        let bundle_key = canonical_bundle.to_string_lossy().into_owned();

        // Check short-lived negative cache (only skip subprocess-eligible misses if subprocess wasn't allowed).
        let neg_key = format!(
            "{}:{}",
            if allow_subprocess { "full" } else { "fast" },
            bundle_key
        );
        {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&until) = st.negative_cache.get(&neg_key) {
                if Instant::now() < until {
                    return Err(AppIconError::NotFound);
                }
                st.negative_cache.remove(&neg_key);
            }
        }

        let res = self.resolve_validated_bundle(bundle_path, &canonical_bundle, allow_subprocess);
        if matches!(res, Err(AppIconError::NotFound)) {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.negative_cache.len() >= 1024 {
                let now = Instant::now();
                st.negative_cache.retain(|_, exp| *exp > now);
            }
            st.negative_cache
                .insert(neg_key, Instant::now() + NEGATIVE_CACHE_TTL);
        }
        res
    }

    /// O(1) hot lookup returning a previously resolved cached PNG filename without touching the
    /// `.app` bundle's `Info.plist` or `Resources/` directory (verifies only the cached PNG file).
    pub fn lookup_hot_cached_bundle_path(&self, bundle_path: &str) -> Option<String> {
        if !self.is_path_within_allowed_roots(bundle_path) {
            return None;
        }
        let cached = {
            let st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.bundle_to_cache.get(bundle_path).cloned()
        }?;
        if self.cached_png_exists(&cached) {
            self.record_access(&cached);
            Some(cached)
        } else {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.bundle_to_cache.remove(bundle_path);
            None
        }
    }

    /// Returns an already-cached `<sha256>.png` filename for `bundle_path` if present on disk,
    /// checking the O(1) in-memory map first and falling back to a cold bundle-source check
    /// without running any extraction or subprocesses.
    pub fn lookup_cached_bundle_path(&self, bundle_path: &str) -> Option<String> {
        if let Some(hit) = self.lookup_hot_cached_bundle_path(bundle_path) {
            return Some(hit);
        }
        let canonical_bundle = validate_app_bundle_path(bundle_path, &self.allowed_roots).ok()?;
        let source = locate_bundle_icon_source(&canonical_bundle, false).ok()?;
        let cache_filename = cache_filename_for_source(&canonical_bundle, &source);
        if self.cached_png_exists(&cache_filename) {
            self.record_bundle_mapping(bundle_path, &canonical_bundle, &cache_filename);
            self.record_access(&cache_filename);
            Some(cache_filename)
        } else {
            None
        }
    }

    fn resolve_validated_bundle(
        &self,
        raw_bundle_path: &str,
        canonical_bundle: &Path,
        allow_subprocess: bool,
    ) -> Result<String, AppIconError> {
        let source = locate_bundle_icon_source(canonical_bundle, allow_subprocess)?;
        let cache_filename = cache_filename_for_source(canonical_bundle, &source);

        if self.cached_png_exists(&cache_filename) {
            self.record_bundle_mapping(raw_bundle_path, canonical_bundle, &cache_filename);
            self.record_access(&cache_filename);
            return Ok(cache_filename);
        }

        let png_bytes = extract_icon_png(&source, &self.cache_dir, allow_subprocess)?;
        if png_bytes.len() > MAX_ICON_OUTPUT_BYTES || validate_png_dimensions(&png_bytes).is_none()
        {
            return Err(AppIconError::Failed);
        }

        self.write_cached_png(&cache_filename, &png_bytes)?;
        self.record_bundle_mapping(raw_bundle_path, canonical_bundle, &cache_filename);
        self.record_access(&cache_filename);
        self.evict_if_needed();
        Ok(cache_filename)
    }

    fn record_bundle_mapping(
        &self,
        raw_bundle_path: &str,
        canonical_bundle: &Path,
        cache_filename: &str,
    ) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cap = self.max_entries.saturating_mul(2).max(64);
        if st.bundle_to_cache.len() >= cap {
            st.bundle_to_cache.clear();
        }
        st.bundle_to_cache
            .insert(raw_bundle_path.to_string(), cache_filename.to_string());
        st.bundle_to_cache.insert(
            canonical_bundle.to_string_lossy().into_owned(),
            cache_filename.to_string(),
        );
    }

    fn cached_png_exists(&self, cache_filename: &str) -> bool {
        if !valid_icon_cache_filename(cache_filename) {
            return false;
        }
        let path = self.cache_dir.join(cache_filename);
        let Ok(mut file) = open_regular_no_follow(&path) else {
            return false;
        };
        let Ok(meta) = file.metadata() else {
            return false;
        };
        if meta.len() == 0 || meta.len() > MAX_ICON_OUTPUT_BYTES as u64 {
            return false;
        }
        let mut magic = [0u8; 8];
        file.read_exact(&mut magic).is_ok() && magic == PNG_MAGIC
    }

    fn write_cached_png(&self, cache_filename: &str, bytes: &[u8]) -> Result<(), AppIconError> {
        if !valid_icon_cache_filename(cache_filename) {
            return Err(AppIconError::Failed);
        }
        ensure_cache_dir(&self.cache_dir).map_err(|_| AppIconError::Failed)?;
        let nonce: u64 = rand::random();
        let tmp_name = format!(".{cache_filename}.{nonce:016x}.tmp");
        let tmp_path = self.cache_dir.join(tmp_name);
        let final_path = self.cache_dir.join(cache_filename);

        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(bytes)?;
            file.flush()?;
            fs::rename(&tmp_path, &final_path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppIconError::Failed);
        }
        Ok(())
    }

    fn record_access(&self, cache_filename: &str) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.last_access_ms
            .insert(cache_filename.to_string(), now_epoch_ms());
    }

    fn evict_if_needed(&self) {
        let Ok(read_dir) = fs::read_dir(&self.cache_dir) else {
            return;
        };
        let access_snapshot: HashMap<String, u64> = {
            let st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.last_access_ms.clone()
        };

        let mut entries: Vec<(String, PathBuf, u64, u64)> = Vec::new();
        let mut total_bytes: u64 = 0;

        for entry in read_dir.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !valid_icon_cache_filename(name_str) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            let size = meta.len();
            total_bytes = total_bytes.saturating_add(size);
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let last_used = access_snapshot
                .get(name_str)
                .copied()
                .unwrap_or(mtime_ms)
                .max(mtime_ms);
            entries.push((name_str.to_string(), path, size, last_used));
        }

        if entries.len() <= self.max_entries && total_bytes <= self.max_total_bytes {
            return;
        }

        // Oldest last-used first; break ties deterministically by filename.
        entries.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));

        let mut remaining_count = entries.len();
        let mut remaining_bytes = total_bytes;
        let mut removed = Vec::new();
        for (name, path, size, _) in entries {
            if remaining_count <= self.max_entries && remaining_bytes <= self.max_total_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                remaining_count = remaining_count.saturating_sub(1);
                remaining_bytes = remaining_bytes.saturating_sub(size);
                removed.push(name);
            }
        }
        if !removed.is_empty() {
            let removed_set: HashSet<&str> = removed.iter().map(String::as_str).collect();
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for name in &removed {
                st.last_access_ms.remove(name);
            }
            st.bundle_to_cache
                .retain(|_, v| !removed_set.contains(v.as_str()));
        }
    }
}

/// Default zero-TCC allowed `.app` bundle roots.
fn default_allowed_roots() -> Vec<AllowedRoot> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Library/CoreServices"),
            PathBuf::from("/System/Cryptexes/App/System/Applications"),
        ];
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            candidates.push(PathBuf::from(home).join("Applications"));
        }
        let mut out: Vec<AllowedRoot> = Vec::new();
        for root in candidates {
            if let Some(allowed) = AllowedRoot::from_path(root)
                && !out.iter().any(|existing| {
                    existing.configured == allowed.configured
                        && existing.canonical == allowed.canonical
                })
            {
                out.push(allowed);
            }
        }
        out
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Pure lexical validation BEFORE any filesystem syscall (prevents macOS TCC prompts on paths
/// under ~/Desktop, ~/Documents, ~/Downloads, iCloud Drive, or network /Volumes).
fn lexical_bundle_path_allowed(
    raw: &str,
    allowed_roots: &[AllowedRoot],
) -> Result<(), AppIconError> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.contains('\0')
        || raw
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return Err(AppIconError::InvalidPath);
    }

    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(AppIconError::InvalidPath);
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(AppIconError::InvalidPath);
        }
    }
    if !is_app_bundle_name(path) {
        return Err(AppIconError::InvalidPath);
    }
    if allowed_roots.is_empty() {
        return Err(AppIconError::NotFound);
    }
    if !allowed_roots.iter().any(|root| root.matches_lexical(path)) {
        return Err(AppIconError::InvalidPath);
    }
    Ok(())
}

/// Validates a raw `.app` bundle path strictly against traversal, allowed roots (checked lexically
/// BEFORE any filesystem syscall to guarantee zero TCC prompts), symlinks, and non-`.app` targets.
pub fn validate_app_bundle_path(
    raw: &str,
    allowed_roots: &[AllowedRoot],
) -> Result<PathBuf, AppIconError> {
    lexical_bundle_path_allowed(raw, allowed_roots)?;
    let path = Path::new(raw);

    let lmeta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppIconError::NotFound
        } else {
            AppIconError::InvalidPath
        }
    })?;
    if lmeta.file_type().is_symlink() || !lmeta.is_dir() {
        return Err(AppIconError::InvalidPath);
    }

    let canonical = fs::canonicalize(path).map_err(|_| AppIconError::NotFound)?;
    if !is_app_bundle_name(&canonical) {
        return Err(AppIconError::InvalidPath);
    }
    let Some(matching_root) = allowed_roots
        .iter()
        .find(|root| canonical.starts_with(&root.canonical))
    else {
        return Err(AppIconError::InvalidPath);
    };

    // Verify no symlink exists between the matching allowed root and the `.app` bundle itself.
    if let Ok(rel) = canonical.strip_prefix(&matching_root.canonical) {
        let mut cursor = matching_root.canonical.clone();
        for comp in rel.components() {
            cursor.push(comp);
            let meta = fs::symlink_metadata(&cursor).map_err(|_| AppIconError::InvalidPath)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(AppIconError::InvalidPath);
            }
        }
    }

    Ok(canonical)
}

fn is_app_bundle_name(path: &Path) -> bool {
    let ext_ok = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    let stem_ok = path
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| !s.is_empty() && s != "." && s != "..");
    ext_ok && stem_ok
}

struct IconSourceFile {
    canonical_path: PathBuf,
    size: u64,
    mtime_nanos: u128,
    kind: IconSourceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconSourceKind {
    Icns,
    Png,
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests;
