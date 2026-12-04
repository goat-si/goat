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
            let mut st = self.state.lock().expect("app icon state");
            if let Some(&until) = st.negative_cache.get(&neg_key) {
                if Instant::now() < until {
                    return Err(AppIconError::NotFound);
                }
                st.negative_cache.remove(&neg_key);
            }
        }

        let res = self.resolve_validated_bundle(bundle_path, &canonical_bundle, allow_subprocess);
        if matches!(res, Err(AppIconError::NotFound)) {
            let mut st = self.state.lock().expect("app icon state");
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
            let st = self.state.lock().expect("app icon state");
            st.bundle_to_cache.get(bundle_path).cloned()
        }?;
        if self.cached_png_exists(&cached) {
            self.record_access(&cached);
            Some(cached)
        } else {
            let mut st = self.state.lock().expect("app icon state");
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
        let mut st = self.state.lock().expect("app icon state");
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
        let mut st = self.state.lock().expect("app icon state");
        st.last_access_ms
            .insert(cache_filename.to_string(), now_epoch_ms());
    }

    fn evict_if_needed(&self) {
        let Ok(read_dir) = fs::read_dir(&self.cache_dir) else {
            return;
        };
        let access_snapshot: HashMap<String, u64> = {
            let st = self.state.lock().expect("app icon state");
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
            let mut st = self.state.lock().expect("app icon state");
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

fn cache_filename_for_source(canonical_bundle: &Path, source: &IconSourceFile) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-native-app-icon-v1\0");
    hasher.update(canonical_bundle.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(source.canonical_path.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(source.size.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(source.mtime_nanos.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(68);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.push_str(".png");
    hex
}

fn locate_bundle_icon_source(
    canonical_bundle: &Path,
    allow_subprocess: bool,
) -> Result<IconSourceFile, AppIconError> {
    let contents_dir = canonical_bundle.join("Contents");
    let contents_meta = fs::symlink_metadata(&contents_dir).map_err(|_| AppIconError::NotFound)?;
    if contents_meta.file_type().is_symlink() || !contents_meta.is_dir() {
        return Err(AppIconError::InvalidPath);
    }

    let resources_dir = contents_dir.join("Resources");
    let resources_meta =
        fs::symlink_metadata(&resources_dir).map_err(|_| AppIconError::NotFound)?;
    if resources_meta.file_type().is_symlink() || !resources_meta.is_dir() {
        return Err(AppIconError::InvalidPath);
    }
    let canonical_resources =
        fs::canonicalize(&resources_dir).map_err(|_| AppIconError::NotFound)?;
    if !canonical_resources.starts_with(canonical_bundle) {
        return Err(AppIconError::InvalidPath);
    }

    let plist_icons = read_info_plist_icon_names(&contents_dir, allow_subprocess);
    let bundle_stem = canonical_bundle
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    let mut push_candidate = |name: String| {
        if !name.is_empty() && seen.insert(name.clone()) {
            candidates.push(name);
        }
    };

    for raw_name in plist_icons {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.ends_with(".icns") || lower.ends_with(".png") {
            push_candidate(trimmed.to_string());
        } else {
            push_candidate(format!("{trimmed}.icns"));
            push_candidate(format!("{trimmed}.png"));
            push_candidate(trimmed.to_string());
        }
    }

    push_candidate("AppIcon.icns".to_string());
    if let Some(ref stem) = bundle_stem {
        push_candidate(format!("{stem}.icns"));
    }
    push_candidate("AppIcon.png".to_string());
    if let Some(ref stem) = bundle_stem {
        push_candidate(format!("{stem}.png"));
    }

    for candidate in candidates {
        if let Some(source) = try_open_resource_icon(&canonical_resources, &candidate) {
            return Ok(source);
        }
    }

    // Bounded fallback scan of Contents/Resources/ for the first `.icns` (then `.png`).
    if let Ok(read_dir) = fs::read_dir(&canonical_resources) {
        let mut names: Vec<String> = read_dir
            .take(MAX_RESOURCES_SCAN_ENTRIES)
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for ext in [".icns", ".png"] {
            for name in &names {
                if name.to_ascii_lowercase().ends_with(ext)
                    && let Some(source) = try_open_resource_icon(&canonical_resources, name)
                {
                    return Ok(source);
                }
            }
        }
    }

    Err(AppIconError::NotFound)
}

fn try_open_resource_icon(canonical_resources: &Path, candidate: &str) -> Option<IconSourceFile> {
    if candidate.is_empty()
        || candidate.len() > 256
        || candidate.contains('\0')
        || candidate.contains('\\')
        || candidate.starts_with('/')
        || candidate.chars().any(|c| c.is_control())
    {
        return None;
    }

    let rel = Path::new(candidate);
    let mut cursor = canonical_resources.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    if comps.is_empty() {
        return None;
    }
    for (idx, comp) in comps.iter().enumerate() {
        match comp {
            Component::Normal(part) => {
                cursor.push(part);
                let meta = fs::symlink_metadata(&cursor).ok()?;
                if meta.file_type().is_symlink() {
                    return None;
                }
                let is_last = idx + 1 == comps.len();
                if is_last {
                    if !meta.is_file() {
                        return None;
                    }
                } else if !meta.is_dir() {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let canonical_path = fs::canonicalize(&cursor).ok()?;
    if !canonical_path.starts_with(canonical_resources) {
        return None;
    }

    let mut file = open_regular_no_follow(&canonical_path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_SOURCE_BYTES as u64 {
        return None;
    }

    let mut header = [0u8; 8];
    let n = file.read(&mut header).ok()?;
    let kind = if n >= 4 && &header[..4] == b"icns" {
        IconSourceKind::Icns
    } else if n == 8 && header == PNG_MAGIC {
        IconSourceKind::Png
    } else {
        return None;
    };

    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    Some(IconSourceFile {
        canonical_path,
        size: meta.len(),
        mtime_nanos,
        kind,
    })
}

fn read_info_plist_icon_names(contents_dir: &Path, allow_subprocess: bool) -> Vec<String> {
    let info_plist = contents_dir.join("Info.plist");
    let Ok(bytes) = read_bounded_no_follow(&info_plist, MAX_INFO_PLIST_BYTES) else {
        return Vec::new();
    };
    if bytes.starts_with(b"bplist00") {
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut names = parse_bplist_icon_names(&bytes);
        #[cfg(target_os = "macos")]
        if names.is_empty()
            && allow_subprocess
            && let Some(xml) = convert_plist_via_plutil(&info_plist)
        {
            names = parse_xml_plist_icon_names(&xml);
        }
        let _ = allow_subprocess;
        return names;
    }
    let xml = String::from_utf8_lossy(&bytes);
    parse_xml_plist_icon_names(&xml)
}

/// Extracts `CFBundleIconFile` and `CFBundleIconName` values from an XML `Info.plist`.
pub fn parse_xml_plist_icon_names(xml: &str) -> Vec<String> {
    let mut icon_file = None;
    let mut icon_name = None;

    let mut cursor = xml;
    while let Some(key_start) = cursor.find("<key>") {
        let after_key = &cursor[key_start + 5..];
        let Some(key_end) = after_key.find("</key>") else {
            break;
        };
        let key = unescape_xml_entities(after_key[..key_end].trim());
        let after_close = &after_key[key_end + 6..];
        cursor = after_close;

        if key != "CFBundleIconFile" && key != "CFBundleIconName" {
            continue;
        }
        let trimmed = after_close.trim_start();
        if let Some(rest) = trimmed.strip_prefix("<string>")
            && let Some(end) = rest.find("</string>")
        {
            let value = unescape_xml_entities(rest[..end].trim());
            if !value.is_empty() {
                if key == "CFBundleIconFile" && icon_file.is_none() {
                    icon_file = Some(value);
                } else if key == "CFBundleIconName" && icon_name.is_none() {
                    icon_name = Some(value);
                }
            }
        }
    }

    let mut out = Vec::new();
    if let Some(v) = icon_file {
        out.push(v);
    }
    if let Some(v) = icon_name
        && !out.contains(&v)
    {
        out.push(v);
    }
    out
}

fn unescape_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Pure-Rust bounds-checked `bplist00` top-level dictionary reader for `CFBundleIconFile` and
/// `CFBundleIconName`.
pub fn parse_bplist_icon_names(data: &[u8]) -> Vec<String> {
    if data.len() < 40 || !data.starts_with(b"bplist00") {
        return Vec::new();
    }
    let trailer = &data[data.len() - 32..];
    let offset_int_size = trailer[6] as usize;
    let object_ref_size = trailer[7] as usize;
    let num_objects = u64::from_be_bytes(trailer[8..16].try_into().unwrap_or([0; 8])) as usize;
    let top_object = u64::from_be_bytes(trailer[16..24].try_into().unwrap_or([0; 8])) as usize;
    let offset_table_offset =
        u64::from_be_bytes(trailer[24..32].try_into().unwrap_or([0; 8])) as usize;

    if !(1..=8).contains(&offset_int_size)
        || !(1..=8).contains(&object_ref_size)
        || num_objects == 0
        || num_objects > MAX_BPLIST_OBJECTS
        || top_object >= num_objects
    {
        return Vec::new();
    }
    let Some(table_bytes) = num_objects.checked_mul(offset_int_size) else {
        return Vec::new();
    };
    let Some(table_end) = offset_table_offset.checked_add(table_bytes) else {
        return Vec::new();
    };
    if table_end > data.len() - 32 || offset_table_offset < 8 {
        return Vec::new();
    }

    let read_be_usize = |slice: &[u8]| -> Option<usize> {
        let mut val: u64 = 0;
        for &b in slice {
            val = (val << 8) | u64::from(b);
        }
        usize::try_from(val).ok()
    };

    let object_offset = |idx: usize| -> Option<usize> {
        if idx >= num_objects {
            return None;
        }
        let start = offset_table_offset.checked_add(idx.checked_mul(offset_int_size)?)?;
        let end = start.checked_add(offset_int_size)?;
        let off = read_be_usize(data.get(start..end)?)?;
        if off < 8 || off >= offset_table_offset {
            return None;
        }
        Some(off)
    };

    let read_count = |mut pos: usize, low_nibble: u8| -> Option<(usize, usize)> {
        if low_nibble != 0x0F {
            return Some((usize::from(low_nibble), pos));
        }
        let int_marker = *data.get(pos)?;
        pos = pos.checked_add(1)?;
        if (int_marker & 0xF0) != 0x10 {
            return None;
        }
        let byte_count = 1usize.checked_shl(u32::from(int_marker & 0x0F))?;
        if byte_count > 8 {
            return None;
        }
        let end = pos.checked_add(byte_count)?;
        let n = read_be_usize(data.get(pos..end)?)?;
        Some((n, end))
    };

    let read_string = |idx: usize| -> Option<String> {
        let pos = object_offset(idx)?;
        let marker = *data.get(pos)?;
        let kind = marker & 0xF0;
        let (len, start) = read_count(pos.checked_add(1)?, marker & 0x0F)?;
        if len > 1024 {
            return None;
        }
        match kind {
            0x50 => {
                // ASCII string
                let end = start.checked_add(len)?;
                let raw = data.get(start..end)?;
                Some(String::from_utf8_lossy(raw).into_owned())
            }
            0x60 => {
                // UTF-16BE string
                let byte_len = len.checked_mul(2)?;
                let end = start.checked_add(byte_len)?;
                let raw = data.get(start..end)?;
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16(&units).ok()
            }
            _ => None,
        }
    };

    let Some(top_pos) = object_offset(top_object) else {
        return Vec::new();
    };
    let Some(&top_marker) = data.get(top_pos) else {
        return Vec::new();
    };
    if (top_marker & 0xF0) != 0xD0 {
        return Vec::new();
    }
    let Some((pair_count, refs_start)) = read_count(top_pos + 1, top_marker & 0x0F) else {
        return Vec::new();
    };
    if pair_count > MAX_BPLIST_OBJECTS {
        return Vec::new();
    }
    let Some(vals_start) = pair_count
        .checked_mul(object_ref_size)
        .and_then(|n| refs_start.checked_add(n))
    else {
        return Vec::new();
    };

    let mut icon_file = None;
    let mut icon_name = None;
    for i in 0..pair_count {
        let Some(k_pos) = i
            .checked_mul(object_ref_size)
            .and_then(|n| refs_start.checked_add(n))
        else {
            break;
        };
        let Some(v_pos) = i
            .checked_mul(object_ref_size)
            .and_then(|n| vals_start.checked_add(n))
        else {
            break;
        };
        let Some(k_ref) = data
            .get(k_pos..k_pos + object_ref_size)
            .and_then(read_be_usize)
        else {
            break;
        };
        let Some(v_ref) = data
            .get(v_pos..v_pos + object_ref_size)
            .and_then(read_be_usize)
        else {
            break;
        };
        let Some(key) = read_string(k_ref) else {
            continue;
        };
        if key == "CFBundleIconFile" && icon_file.is_none() {
            icon_file = read_string(v_ref).filter(|s| !s.trim().is_empty());
        } else if key == "CFBundleIconName" && icon_name.is_none() {
            icon_name = read_string(v_ref).filter(|s| !s.trim().is_empty());
        }
    }

    let mut out = Vec::new();
    if let Some(v) = icon_file {
        out.push(v);
    }
    if let Some(v) = icon_name
        && !out.contains(&v)
    {
        out.push(v);
    }
    out
}

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Validates PNG structure (magic, `IHDR` dimensions `1..=4096`, intact chunks through `IEND`).
pub fn validate_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 33 || bytes[..8] != PNG_MAGIC {
        return None;
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return None;
    }

    let mut pos = 8usize;
    let mut chunks = 0usize;
    while pos + 12 <= bytes.len() && chunks < 4096 {
        chunks += 1;
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let next = pos.checked_add(12)?.checked_add(len)?;
        if next > bytes.len() {
            return None;
        }
        if kind == b"IEND" {
            return Some((width, height));
        }
        pos = next;
    }
    None
}

/// Extracts the best PNG chunk (preferring 64x64, then 128x128, then 32x32, bounded <= 256 KiB)
/// from an Apple `.icns` byte buffer without external dependencies.
pub fn extract_png_from_icns(icns: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if icns.len() < 16 || &icns[..4] != b"icns" {
        return None;
    }
    let declared_len = u32::from_be_bytes(icns[4..8].try_into().ok()?) as usize;
    let limit = declared_len.min(icns.len());
    if limit < 16 {
        return None;
    }

    struct BestChunk<'a> {
        rank: u32,
        len: usize,
        width: u32,
        height: u32,
        bytes: &'a [u8],
    }

    let mut best: Option<BestChunk<'_>> = None;
    let mut pos = 8usize;
    let mut chunk_count = 0usize;

    while pos + 8 <= limit && chunk_count < MAX_ICNS_CHUNKS {
        chunk_count += 1;
        let ostype = &icns[pos..pos + 4];
        let chunk_len = u32::from_be_bytes(icns[pos + 4..pos + 8].try_into().ok()?) as usize;
        if chunk_len < 8 {
            break;
        }
        let Some(end) = pos.checked_add(chunk_len) else {
            break;
        };
        if end > limit {
            break;
        }
        let payload = &icns[pos + 8..end];
        pos = end;

        if payload.len() > MAX_ICON_OUTPUT_BYTES || !payload.starts_with(&PNG_MAGIC) {
            continue;
        }
        let Some((w, h)) = validate_png_dimensions(payload) else {
            continue;
        };
        let rank = icns_chunk_rank(ostype, w, h);
        let replace = match &best {
            None => true,
            Some(curr) => rank < curr.rank || (rank == curr.rank && payload.len() < curr.len),
        };
        if replace {
            best = Some(BestChunk {
                rank,
                len: payload.len(),
                width: w,
                height: h,
                bytes: payload,
            });
        }
    }

    best.map(|b| (b.bytes.to_vec(), b.width, b.height))
}

fn icns_chunk_rank(ostype: &[u8], width: u32, height: u32) -> u32 {
    let dim = width.max(height);
    match (ostype, dim) {
        (b"icp6" | b"ic11", 64) | (_, 64) => 0,
        (b"ic07" | b"ic12", 128) | (_, 128) => 1,
        (b"icp5", 32) | (_, 32) => 2,
        (b"ic08" | b"ic13", 256) | (_, 256) => 3,
        (b"icp4", 16) | (_, 16) => 4,
        (b"ic09" | b"ic14", 512) | (_, 512) => 5,
        _ => 10 + dim.abs_diff(64),
    }
}

fn extract_icon_png(
    source: &IconSourceFile,
    cache_dir: &Path,
    allow_subprocess: bool,
) -> Result<Vec<u8>, AppIconError> {
    let raw = read_bounded_no_follow(&source.canonical_path, MAX_ICON_SOURCE_BYTES)
        .map_err(|_| AppIconError::NotFound)?;
    let _ = cache_dir;

    match source.kind {
        IconSourceKind::Icns => {
            if let Some((png, w, h)) = extract_png_from_icns(&raw) {
                #[cfg(target_os = "macos")]
                if w > 128 || h > 128 {
                    if allow_subprocess {
                        if let Some(resized) =
                            convert_icon_via_sips(&source.canonical_path, cache_dir)
                        {
                            return Ok(resized);
                        }
                    } else {
                        // Do not cache oversized >128px PNGs in fast mode on macOS so on-demand
                        // resolution can downsample cleanly via `sips -z 64 64`.
                        return Err(AppIconError::NotFound);
                    }
                }
                let _ = (w, h, allow_subprocess);
                return Ok(png);
            }
            #[cfg(target_os = "macos")]
            if allow_subprocess
                && let Some(converted) = convert_icon_via_sips(&source.canonical_path, cache_dir)
            {
                return Ok(converted);
            }
            Err(AppIconError::NotFound)
        }
        IconSourceKind::Png => {
            if let Some((w, h)) = validate_png_dimensions(&raw) {
                #[cfg(target_os = "macos")]
                if w > 128 || h > 128 || raw.len() > MAX_ICON_OUTPUT_BYTES {
                    if allow_subprocess {
                        if let Some(resized) =
                            convert_icon_via_sips(&source.canonical_path, cache_dir)
                        {
                            return Ok(resized);
                        }
                    } else {
                        return Err(AppIconError::NotFound);
                    }
                }
                let _ = (w, h, allow_subprocess);
                if raw.len() <= MAX_ICON_OUTPUT_BYTES {
                    return Ok(raw);
                }
            }
            Err(AppIconError::Failed)
        }
    }
}

#[cfg(target_os = "macos")]
fn convert_icon_via_sips(src_path: &Path, cache_dir: &Path) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};

    ensure_cache_dir(cache_dir).ok()?;
    let nonce: u64 = rand::random();
    let out_path = cache_dir.join(format!(".sips-tmp-{}-{nonce:016x}.png", std::process::id()));

    let mut sips = Command::new("/usr/bin/sips");
    sips.args(["-s", "format", "png", "-z", "64", "64"])
        .arg(src_path)
        .arg("--out")
        .arg(&out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| sips.spawn()).ok()?;

    let deadline = Instant::now() + SUBPROCESS_TIMEOUT;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = if exited_ok {
        read_bounded_no_follow(&out_path, MAX_ICON_OUTPUT_BYTES).ok()
    } else {
        None
    };
    let _ = fs::remove_file(&out_path);
    bytes.filter(|b| b.len() <= MAX_ICON_OUTPUT_BYTES && validate_png_dimensions(b).is_some())
}

#[cfg(target_os = "macos")]
fn convert_plist_via_plutil(plist_path: &Path) -> Option<String> {
    use std::process::{Command, Stdio};

    let mut plutil = Command::new("/usr/bin/plutil");
    plutil
        .args(["-convert", "xml1", "-o", "-", "--"])
        .arg(plist_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| plutil.spawn()).ok()?;

    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(MAX_INFO_PLIST_BYTES as u64)
            .read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + SUBPROCESS_TIMEOUT;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = reader.join().ok()?;
    if !exited_ok || bytes.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn open_regular_no_follow(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn read_bounded_no_follow(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut file = open_regular_no_follow(path)?;
    let meta = file.metadata()?;
    if meta.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file exceeds max bytes",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file exceeds max bytes",
        ));
    }
    Ok(buf)
}

fn ensure_cache_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    use super::*;

    /// Builds a minimal valid PNG with the requested IHDR width/height.
    pub fn make_test_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&PNG_MAGIC);
        // IHDR (13 bytes)
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]); // RGBA8
        out.extend_from_slice(&0u32.to_be_bytes()); // CRC placeholder (dimensions validator only checks structure)
        // IDAT (empty minimal chunk)
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IDAT");
        out.extend_from_slice(&0u32.to_be_bytes());
        // IEND
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IEND");
        out.extend_from_slice(&0xAE42_6082u32.to_be_bytes());
        out
    }

    /// Builds a valid `.icns` container with the given `(ostype, payload)` chunks.
    pub fn make_test_icns(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let body_len: usize = chunks.iter().map(|(_, p)| 8 + p.len()).sum();
        let total = (8 + body_len) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(b"icns");
        out.extend_from_slice(&total.to_be_bytes());
        for (ostype, payload) in chunks {
            out.extend_from_slice(*ostype);
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    /// Builds a valid `bplist00` top-level dictionary with ASCII string keys and values.
    #[cfg(test)]
    fn make_test_bplist(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::from(&b"bplist00"[..]);
        let mut offsets: Vec<u8> = Vec::new();
        let n = entries.len();
        // Object 0: top dict
        offsets.push(buf.len() as u8);
        assert!(n < 15);
        buf.push(0xD0 | (n as u8));
        // Key refs: 1..=n
        for i in 0..n {
            buf.push((1 + i) as u8);
        }
        // Val refs: (n+1)..=(2*n)
        for i in 0..n {
            buf.push((1 + n + i) as u8);
        }
        // Key strings
        for (k, _) in entries {
            offsets.push(buf.len() as u8);
            assert!(k.len() < 15 || k.len() < 128);
            if k.len() < 15 {
                buf.push(0x50 | (k.len() as u8));
            } else {
                buf.push(0x5F);
                buf.push(0x10);
                buf.push(k.len() as u8);
            }
            buf.extend_from_slice(k.as_bytes());
        }
        // Val strings
        for (_, v) in entries {
            offsets.push(buf.len() as u8);
            if v.len() < 15 {
                buf.push(0x50 | (v.len() as u8));
            } else {
                buf.push(0x5F);
                buf.push(0x10);
                buf.push(v.len() as u8);
            }
            buf.extend_from_slice(v.as_bytes());
        }
        let offset_table_offset = buf.len() as u64;
        buf.extend_from_slice(&offsets);
        // 32-byte trailer
        let mut trailer = [0u8; 32];
        trailer[6] = 1; // offset_int_size
        trailer[7] = 1; // object_ref_size
        trailer[8..16].copy_from_slice(&(offsets.len() as u64).to_be_bytes());
        trailer[16..24].copy_from_slice(&0u64.to_be_bytes()); // top_object = 0
        trailer[24..32].copy_from_slice(&offset_table_offset.to_be_bytes());
        buf.extend_from_slice(&trailer);
        buf
    }

    #[cfg(test)]
    fn create_fake_bundle(
        root: &Path,
        name: &str,
        info_plist: &[u8],
        icon_file: (&str, &[u8]),
    ) -> PathBuf {
        let app = root.join(format!("{name}.app"));
        let res = app.join("Contents").join("Resources");
        fs::create_dir_all(&res).unwrap();
        fs::write(app.join("Contents").join("Info.plist"), info_plist).unwrap();
        fs::write(res.join(icon_file.0), icon_file.1).unwrap();
        app
    }

    #[test]
    fn extracts_64x64_png_chunk_preferred_over_other_sizes_from_icns() {
        let png16 = make_test_png(16, 16);
        let png64 = make_test_png(64, 64);
        let png256 = make_test_png(256, 256);
        let icns = make_test_icns(&[(b"icp4", &png16), (b"ic08", &png256), (b"ic11", &png64)]);
        let (extracted, w, h) = extract_png_from_icns(&icns).expect("png extracted");
        assert_eq!((w, h), (64, 64));
        assert_eq!(extracted, png64);
    }

    #[test]
    fn parses_xml_and_binary_info_plist_icon_names() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIconFile</key><string>App&amp;Icon</string>
  <key>CFBundleIconName</key><string>AppIcon</string>
</dict></plist>"#;
        assert_eq!(
            parse_xml_plist_icon_names(xml),
            vec!["App&Icon".to_string(), "AppIcon".to_string()]
        );

        let bplist = make_test_bplist(&[
            ("CFBundleIdentifier", "com.example.Demo"),
            ("CFBundleIconFile", "CustomIcon.icns"),
            ("CFBundleIconName", "DemoAppIcon"),
        ]);
        assert_eq!(
            parse_bplist_icon_names(&bplist),
            vec!["CustomIcon.icns".to_string(), "DemoAppIcon".to_string()]
        );
    }

    #[test]
    fn rejects_traversal_non_app_outside_roots_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let allowed = tmp.path().join("Applications");
        let outside = tmp.path().join("Documents");
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let png64 = make_test_png(64, 64);
        let icns = make_test_icns(&[(b"icp6", &png64)]);
        let xml =
            br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#;
        let outside_app = create_fake_bundle(&outside, "Secret", xml, ("AppIcon.icns", &icns));

        let resolver = NativeAppIconResolver::with_config(
            tmp.path().join("cache"),
            vec![allowed.clone()],
            64,
            1024 * 1024,
        );

        // Traversal rejected
        assert_eq!(
            resolver.resolve_bundle_path("/Applications/../Documents/Secret.app", false),
            Err(AppIconError::InvalidPath)
        );
        // Non-.app rejected
        assert_eq!(
            resolver.resolve_bundle_path(&allowed.join("NotAnApp").to_string_lossy(), false),
            Err(AppIconError::InvalidPath)
        );
        // Outside allowed root rejected
        assert_eq!(
            resolver.resolve_bundle_path(&outside_app.to_string_lossy(), false),
            Err(AppIconError::InvalidPath)
        );
        // P1-1 regression: a NONEXISTENT path outside allowed roots (e.g. ~/Documents or /Volumes)
        // MUST return InvalidPath (lexical rejection BEFORE any fs::symlink_metadata syscall),
        // never NotFound, guaranteeing zero macOS TCC prompts.
        assert_eq!(
            resolver.resolve_bundle_path("/nonexistent/Documents/Secret.app", false),
            Err(AppIconError::InvalidPath)
        );
        assert_eq!(
            resolver
                .resolve_bundle_path(&outside.join("DoesNotExist.app").to_string_lossy(), false),
            Err(AppIconError::InvalidPath)
        );
        // Sibling prefix collision (/ApplicationsEvil) must also be rejected lexically.
        assert_eq!(
            resolver.resolve_bundle_path(
                &tmp.path()
                    .join("ApplicationsEvil")
                    .join("Fake.app")
                    .to_string_lossy(),
                false
            ),
            Err(AppIconError::InvalidPath)
        );
        // A nonexistent path INSIDE an allowed root returns NotFound.
        assert_eq!(
            resolver
                .resolve_bundle_path(&allowed.join("MissingAllowed.app").to_string_lossy(), false),
            Err(AppIconError::NotFound)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // Symlinked .app bundle rejected
            let sym_app = allowed.join("Linked.app");
            symlink(&outside_app, &sym_app).unwrap();
            assert_eq!(
                resolver.resolve_bundle_path(&sym_app.to_string_lossy(), false),
                Err(AppIconError::InvalidPath)
            );

            // Bundle with symlinked icon file escaping Resources rejected
            let secret_png = outside.join("leak.png");
            fs::write(&secret_png, &png64).unwrap();
            let trap_app = allowed.join("Trap.app");
            let trap_res = trap_app.join("Contents").join("Resources");
            fs::create_dir_all(&trap_res).unwrap();
            fs::write(
                trap_app.join("Contents").join("Info.plist"),
                br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon.png</string></dict></plist>"#,
            )
            .unwrap();
            symlink(&secret_png, trap_res.join("AppIcon.png")).unwrap();
            assert_eq!(
                resolver.resolve_bundle_path(&trap_app.to_string_lossy(), false),
                Err(AppIconError::NotFound)
            );
        }
    }

    #[test]
    fn caches_and_evicts_oldest_entries_when_over_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let allowed = tmp.path().join("Applications");
        let cache_dir = tmp.path().join("cache");
        fs::create_dir_all(&allowed).unwrap();

        let png64 = make_test_png(64, 64);
        let icns = make_test_icns(&[(b"ic11", &png64)]);
        let bplist = make_test_bplist(&[("CFBundleIconFile", "AppIcon")]);

        let app1 = create_fake_bundle(&allowed, "One", &bplist, ("AppIcon.icns", &icns));
        let app2 = create_fake_bundle(&allowed, "Two", &bplist, ("AppIcon.icns", &icns));
        let app3 = create_fake_bundle(&allowed, "Three", &bplist, ("AppIcon.icns", &icns));

        // Cap at 2 entries to prove LRU eviction
        let resolver =
            NativeAppIconResolver::with_config(cache_dir.clone(), vec![allowed], 2, 1024 * 1024);

        let f1 = resolver
            .resolve_bundle_path(&app1.to_string_lossy(), false)
            .expect("app1 icon");
        assert!(valid_icon_cache_filename(&f1));
        assert_eq!(fs::read(cache_dir.join(&f1)).unwrap(), png64);

        std::thread::sleep(Duration::from_millis(5));
        let f2 = resolver
            .resolve_bundle_path(&app2.to_string_lossy(), false)
            .expect("app2 icon");
        assert_ne!(f1, f2);

        // Touch f1 via lookup_cached_bundle_path so f2 becomes the LRU victim
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(
            resolver.lookup_cached_bundle_path(&app1.to_string_lossy()),
            Some(f1.clone())
        );

        std::thread::sleep(Duration::from_millis(5));
        let f3 = resolver
            .resolve_bundle_path(&app3.to_string_lossy(), false)
            .expect("app3 icon");
        assert!(cache_dir.join(&f3).exists());
        assert!(
            cache_dir.join(&f1).exists(),
            "recently accessed f1 retained"
        );
        assert!(!cache_dir.join(&f2).exists(), "oldest f2 evicted");
    }
}
