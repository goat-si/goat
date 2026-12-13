//! External read-only markdown folders (docs/design/memory-v3-personal-assistant.md §6): the
//! host-private registry `<memory>/.external/sources.json`, fail-closed root validation, the deny
//! policy applied to every walked folder and file, the open-handle identity check, and the derived
//! FTS5 cache `<memory>/.index/external.sqlite`.
//!
//! Nothing here ever writes, creates, renames or copies anything inside a registered folder: files
//! are opened read-only and only their text reaches the cache. Non-Unix hosts refuse external folders
//! (`external_sources_unsupported`) because std has no stable file identity there to close a
//! symlink swap between listing and opening.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use goat2_contracts::{
    MemoryExternalSkipCounts, MemoryExternalSourceRef, MemoryExternalSourceState,
    MemoryExternalSourceStatus, MemoryFileKind, MemoryMatchKind, MemorySearchHit,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::forget::{ForgetTombstone, scrub_content_against_tombstones};
use crate::io::{atomic_write, now_rfc3339, safe_read_to_string, sha256_hex};
use crate::paths::{INDEX_DIR, validate_slug};
use crate::secrets::scan_for_secrets;

/// Logical path prefix of external hits: `external/<sourceId>/<relPath>`.
pub const EXTERNAL_PATH_PREFIX: &str = "external/";
/// Registry file under the memory root (dot folder: no memory tool can address it).
pub const REGISTRY_REL_PATH: &str = ".external/sources.json";
const INDEX_DB_FILE: &str = "external.sqlite";
/// Most registered folders per host.
pub const EXTERNAL_MAX_SOURCES: usize = 8;
/// Most indexed files per folder.
pub const EXTERNAL_MAX_FILES: usize = 5_000;
/// Most indexed bytes per folder.
pub const EXTERNAL_MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest indexed file.
pub const EXTERNAL_MAX_FILE_BYTES: u64 = 256 * 1024;
/// Deepest folder level walked below the root.
pub const EXTERNAL_MAX_DEPTH: usize = 12;
const LABEL_MAX_CHARS: usize = 60;
const EXCERPT_MAX_CHARS: usize = 300;
const SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;
const EXTERNAL_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
const EXTERNAL_VACUUM_MAX_PAGES: u32 = 256;
const EXTERNAL_FREE_BUDGET_PERCENT: u64 = 5;
const EXTERNAL_FREE_BUDGET_CAP_BYTES: u64 = 64 << 20;

/// A stable, reason-coded refusal or failure (`external_source_*` / `external_sources_unsupported`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalError {
    pub code: &'static str,
    pub message: String,
}

impl ExternalError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ExternalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ExternalError {}

impl From<MemoryError> for ExternalError {
    fn from(e: MemoryError) -> Self {
        Self::new("external_index_error", e.to_string())
    }
}

impl From<rusqlite::Error> for ExternalError {
    fn from(e: rusqlite::Error) -> Self {
        Self::new("external_index_error", e.to_string())
    }
}

impl From<std::io::Error> for ExternalError {
    fn from(e: std::io::Error) -> Self {
        Self::new("external_index_error", e.to_string())
    }
}

/// Whether this host can read external folders safely.
pub const fn external_sources_supported() -> bool {
    cfg!(unix)
}

fn unsupported() -> ExternalError {
    ExternalError::new(
        "external_sources_unsupported",
        "external folders need a Unix host: this OS has no stable file identity to rule out a symlink swap",
    )
}

/// One registered folder (canonical absolute path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSource {
    pub id: String,
    pub path: String,
    pub label: String,
    pub added_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    #[serde(default)]
    sources: Vec<ExternalSource>,
}

/// Reads the registry; a missing file is empty, a corrupt one is an error (never silently empty).
pub fn load_registry(memory_root: &Path) -> Result<Vec<ExternalSource>, ExternalError> {
    let Some(raw) = safe_read_to_string(memory_root, Path::new(REGISTRY_REL_PATH))? else {
        return Ok(Vec::new());
    };
    let parsed: RegistryFile = serde_json::from_str(&raw)
        .map_err(|e| ExternalError::new("external_registry_corrupt", e.to_string()))?;
    Ok(parsed.sources)
}

/// Writes the registry atomically.
pub fn save_registry(memory_root: &Path, sources: &[ExternalSource]) -> Result<(), ExternalError> {
    let body = serde_json::to_vec_pretty(&RegistryFile {
        version: 1,
        sources: sources.to_vec(),
    })
    .map_err(|e| ExternalError::new("external_index_error", e.to_string()))?;
    atomic_write(memory_root, Path::new(REGISTRY_REL_PATH), &body)?;
    Ok(())
}

/// Machine facts root validation needs.
#[derive(Debug, Clone, Default)]
pub struct RootPolicy {
    /// The person's home folder (refused as a root itself).
    pub home: Option<PathBuf>,
    /// GOAT data folders (refused when equal, an ancestor or a descendant).
    pub data_dirs: Vec<PathBuf>,
}

#[cfg(target_os = "macos")]
const SYSTEM_PREFIXES: &[&str] = &[
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/dev",
    "/cores",
    "/private/etc",
    "/private/var",
    "/var",
    "/opt/homebrew",
];
#[cfg(target_os = "macos")]
const SYSTEM_EXCEPTIONS: &[&str] = &["/private/var/folders", "/private/tmp"];
#[cfg(not(target_os = "macos"))]
const SYSTEM_PREFIXES: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/boot", "/dev",
    "/proc", "/sys", "/run", "/root", "/var", "/snap", "/srv", "/private", "/System", "/Library",
];
#[cfg(not(target_os = "macos"))]
const SYSTEM_EXCEPTIONS: &[&str] = &[];

/// Component sequences refused anywhere in a path (credential stores, app data, mail).
const DENIED_SEQUENCES: &[&[&str]] = &[
    &["Library", "Keychains"],
    &["Library", "Application Support"],
    &["Library", "Containers"],
    &["Library", "Group Containers"],
    &["Library", "Cookies"],
    &["Library", "Mail"],
    &["Library", "Messages"],
    &["Library", "Accounts"],
    &["AppData"],
];

/// Why a canonical path is refused, or `None` when allowed. Applied to the root and to every
/// folder and file during the walk.
pub fn denied_reason(canonical: &Path) -> Option<&'static str> {
    let in_exception = SYSTEM_EXCEPTIONS.iter().any(|e| canonical.starts_with(e));
    if !in_exception && SYSTEM_PREFIXES.iter().any(|p| canonical.starts_with(p)) {
        return Some("system folder");
    }
    let parts: Vec<String> = canonical
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.iter().any(|p| p.starts_with('.')) {
        return Some("hidden folder");
    }
    for seq in DENIED_SEQUENCES {
        if parts
            .windows(seq.len())
            .any(|w| w.iter().zip(seq.iter()).all(|(a, b)| a == b))
        {
            return Some("credential or app data folder");
        }
    }
    None
}

fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Validates a person-chosen folder and returns its canonical path. Fail-closed.
pub fn validate_root(
    raw: &str,
    policy: &RootPolicy,
    existing: &[ExternalSource],
) -> Result<PathBuf, ExternalError> {
    if !external_sources_supported() {
        return Err(unsupported());
    }
    let given = Path::new(raw.trim());
    if raw.trim().is_empty() || !given.is_absolute() {
        return Err(ExternalError::new(
            "external_source_not_absolute",
            "choose an absolute folder path",
        ));
    }
    let meta = fs::symlink_metadata(given).map_err(|_| {
        ExternalError::new("external_source_not_found", "the folder does not exist")
    })?;
    if meta.file_type().is_symlink() {
        return Err(ExternalError::new(
            "external_source_symlink",
            "the folder is a symlink; choose the real folder",
        ));
    }
    if !meta.is_dir() {
        return Err(ExternalError::new(
            "external_source_not_directory",
            "the path is not a folder",
        ));
    }
    let canonical = fs::canonicalize(given)?;
    if canonical.parent().is_none() {
        return Err(ExternalError::new(
            "external_source_denied",
            "the filesystem root cannot be a source",
        ));
    }
    if let Some(home) = policy.home.as_deref()
        && canonical == canonical_or_self(home)
    {
        return Err(ExternalError::new(
            "external_source_home",
            "the home folder itself cannot be a source; choose a folder inside it",
        ));
    }
    if let Some(reason) = denied_reason(&canonical) {
        return Err(ExternalError::new(
            "external_source_denied",
            format!("refused: {reason}"),
        ));
    }
    for data in &policy.data_dirs {
        let data = canonical_or_self(data);
        if canonical.starts_with(&data) || data.starts_with(&canonical) {
            return Err(ExternalError::new(
                "external_source_overlaps_data",
                "the folder overlaps GOAT's own data folder",
            ));
        }
    }
    for src in existing {
        let other = Path::new(&src.path);
        if canonical.starts_with(other) || other.starts_with(&canonical) {
            return Err(ExternalError::new(
                "external_source_duplicate",
                "the folder is already a source or overlaps one",
            ));
        }
    }
    if existing.len() >= EXTERNAL_MAX_SOURCES {
        return Err(ExternalError::new(
            "external_source_limit",
            format!("at most {EXTERNAL_MAX_SOURCES} external folders"),
        ));
    }
    Ok(canonical)
}

/// Label for a folder: the given one, else the folder name; control characters and markup removed.
pub fn clean_label(label: Option<&str>, canonical: &Path) -> String {
    let fallback = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Folder".to_owned());
    let raw = label
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(&fallback);
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '[' | ']' | '`'))
        .take(LABEL_MAX_CHARS)
        .collect();
    let cleaned = cleaned.trim().to_owned();
    if cleaned.is_empty() {
        "Folder".to_owned()
    } else {
        cleaned
    }
}

/// New source id `src-<12 hex>`.
pub fn new_source_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("src-{}", &hex[..12])
}

/// Splits `external/<sourceId>/<relPath>`; refuses traversal, hidden and empty segments.
pub fn parse_external_path(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix(EXTERNAL_PATH_PREFIX)?;
    let (id, rel) = rest.split_once('/')?;
    if validate_slug(id, path).is_err()
        || rel.is_empty()
        || rel.contains('\\')
        || rel.contains('\0')
    {
        return None;
    }
    if rel
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        return None;
    }
    Some((id.to_owned(), rel.to_owned()))
}

/// Logical path of an external file.
pub fn external_logical_path(source_id: &str, rel: &str) -> String {
    format!("{EXTERNAL_PATH_PREFIX}{source_id}/{rel}")
}

/// Reads one file only if the open handle passes the identity check: a regular file within
/// `max_bytes`, whose path re-resolves under `root` and passes [denied_reason], and (Unix) is the very
/// file the handle refers to. `Ok(None)` means "skip this file".
pub fn read_verified_file(
    root: &Path,
    abs: &Path,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, ExternalError> {
    read_verified_file_with_hook(root, abs, max_bytes, || {})
}

pub(crate) fn read_verified_file_with_hook(
    root: &Path,
    abs: &Path,
    max_bytes: u64,
    after_open: impl FnOnce(),
) -> Result<Option<Vec<u8>>, ExternalError> {
    if !external_sources_supported() {
        return Err(unsupported());
    }
    let Ok(file) = fs::File::open(abs) else {
        return Ok(None);
    };
    after_open();
    let handle_meta = file.metadata()?;
    if !handle_meta.is_file() || handle_meta.len() > max_bytes {
        return Ok(None);
    }
    let Ok(resolved) = fs::canonicalize(abs) else {
        return Ok(None);
    };
    if !resolved.starts_with(root) || denied_reason(&resolved).is_some() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(path_meta) = fs::metadata(&resolved) else {
            return Ok(None);
        };
        if path_meta.dev() != handle_meta.dev() || path_meta.ino() != handle_meta.ino() {
            return Ok(None);
        }
    }
    let mut buf = Vec::with_capacity(handle_meta.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Ok(None);
    }
    Ok(Some(buf))
}

struct WalkedFile {
    rel: String,
    abs: PathBuf,
    size: u64,
    mtime_ns: i64,
}

fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d: Duration| d.as_nanos().min(i64::MAX as u128) as i64)
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// What one walk saw: the markdown files, and the relative paths it could not list or inspect
/// completely (`""` is the whole folder). Earlier rows under those paths are kept, not removed.
struct Walk {
    files: Vec<WalkedFile>,
    incomplete: Vec<String>,
}

/// Whether `rel` is `prefix` or lies under it (`""` covers every path).
fn is_within(rel: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || rel
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Walks `root` (canonical) without following symlinks, skipping hidden entries and denied folders.
/// Fails when the root itself cannot be listed (#5758): that pass knows nothing about the files.
fn walk(root: &Path, skipped: &mut MemoryExternalSkipCounts) -> std::io::Result<Walk> {
    let mut out = Vec::new();
    let mut incomplete = Vec::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    let mut total_bytes: u64 = 0;
    while let Some((dir, rel_dir, depth)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if rel_dir.is_empty() => return Err(e),
            Err(_) => {
                skipped.unreadable += 1;
                incomplete.push(rel_dir);
                continue;
            }
        };
        let mut listed = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => listed.push(entry),
                Err(_) if !incomplete.contains(&rel_dir) => incomplete.push(rel_dir.clone()),
                Err(_) => {}
            }
        }
        let mut entries = listed;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                skipped.unreadable += 1;
                continue;
            };
            if name.starts_with('.') {
                skipped.denied += 1;
                continue;
            }
            let abs = entry.path();
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            let Ok(meta) = fs::symlink_metadata(&abs) else {
                skipped.unreadable += 1;
                incomplete.push(rel);
                continue;
            };
            if meta.file_type().is_symlink() {
                skipped.symlink += 1;
                continue;
            }
            if meta.is_dir() {
                if depth + 1 > EXTERNAL_MAX_DEPTH {
                    skipped.truncated = true;
                    continue;
                }
                match fs::canonicalize(&abs) {
                    Ok(c) if c.starts_with(root) && denied_reason(&c).is_none() => {
                        stack.push((abs, rel, depth + 1));
                    }
                    _ => skipped.denied += 1,
                }
                continue;
            }
            if !meta.is_file() || !is_markdown(&name) {
                continue;
            }
            if meta.len() > EXTERNAL_MAX_FILE_BYTES {
                skipped.too_large += 1;
                continue;
            }
            if out.len() >= EXTERNAL_MAX_FILES
                || total_bytes.saturating_add(meta.len()) > EXTERNAL_MAX_SOURCE_BYTES
            {
                skipped.truncated = true;
                return Ok(Walk {
                    files: out,
                    incomplete,
                });
            }
            total_bytes += meta.len();
            out.push(WalkedFile {
                rel,
                abs,
                size: meta.len(),
                mtime_ns: mtime_ns(&meta),
            });
        }
    }
    Ok(Walk {
        files: out,
        incomplete,
    })
}

/// What one index pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalIndexReport {
    pub files: u32,
    pub bytes: u64,
    pub unchanged: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: SkipCountsDisk,
}

/// Disk form of [MemoryExternalSkipCounts].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkipCountsDisk {
    pub too_large: u32,
    pub secret: u32,
    pub denied: u32,
    pub symlink: u32,
    pub unreadable: u32,
    pub forgotten: u32,
    pub truncated: bool,
}

impl From<&MemoryExternalSkipCounts> for SkipCountsDisk {
    fn from(s: &MemoryExternalSkipCounts) -> Self {
        Self {
            too_large: s.too_large,
            secret: s.secret,
            denied: s.denied,
            symlink: s.symlink,
            unreadable: s.unreadable,
            forgotten: s.forgotten,
            truncated: s.truncated,
        }
    }
}

impl From<&SkipCountsDisk> for MemoryExternalSkipCounts {
    fn from(s: &SkipCountsDisk) -> Self {
        Self {
            too_large: s.too_large,
            secret: s.secret,
            denied: s.denied,
            symlink: s.symlink,
            unreadable: s.unreadable,
            forgotten: s.forgotten,
            truncated: s.truncated,
        }
    }
}

/// The derived cache `<memory>/.index/external.sqlite`.
pub struct ExternalIndex {
    conn: Connection,
}

impl ExternalIndex {
    /// Opens (creating) the cache under the memory root.
    pub fn open(memory_root: &Path) -> Result<Self, ExternalError> {
        crate::io::ensure_dir_no_symlinks(memory_root, Path::new(INDEX_DIR))?;
        let db = memory_root.join(INDEX_DIR).join(INDEX_DB_FILE);
        if fs::symlink_metadata(&db).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(ExternalError::new(
                "external_index_error",
                "the external index path is a symlink",
            ));
        }
        let conn = Connection::open(db)?;
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        if page_count == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(
            None,
            "journal_size_limit",
            EXTERNAL_JOURNAL_SIZE_LIMIT_BYTES,
        )?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS files (
                source_id TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                size INTEGER NOT NULL,
                mtime_ns INTEGER NOT NULL,
                sha256 TEXT NOT NULL,
                content TEXT NOT NULL,
                indexed_at TEXT NOT NULL,
                PRIMARY KEY (source_id, rel_path)
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS files_fts USING fts5(
                source_id UNINDEXED,
                rel_path UNINDEXED,
                body,
                tokenize='trigram'
             );
             CREATE TABLE IF NOT EXISTS suppressed (
                source_id TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                PRIMARY KEY (source_id, rel_path)
             );
             CREATE TABLE IF NOT EXISTS source_state (
                source_id TEXT PRIMARY KEY,
                report TEXT NOT NULL,
                indexed_at TEXT NOT NULL,
                error TEXT
             );
             CREATE TABLE IF NOT EXISTS removed_sources (
                source_id TEXT PRIMARY KEY
             );",
        )?;
        // Written once: an open for search or read must not take the writer lock (a running index
        // pass holds it, and recall would wait on it past its deadline).
        let secure_delete: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM files_fts_config WHERE k = 'secure-delete' AND v = 1)",
            [],
            |r| r.get(0),
        )?;
        if !secure_delete {
            conn.execute(
                "INSERT INTO files_fts(files_fts, rank) VALUES('secure-delete', 1)",
                [],
            )?;
        }
        Ok(Self { conn })
    }

    /// Re-validates the root, walks it and brings the cache up to date (incremental by size, mtime
    /// and sha256). A root that moved, became a symlink or is now denied indexes nothing (state
    /// `missing`); its earlier rows stay until the person removes or refreshes it. A root that
    /// cannot be listed keeps its rows and last report too (state `error`, code
    /// `external_source_unreadable`). Rows under a subfolder or file that cannot be read stay
    /// searchable while the source reads Ready (its skipped count says so) until a pass reads them.
    pub fn index_source(
        &mut self,
        source: &ExternalSource,
        tombstones: &[ForgetTombstone],
    ) -> Result<ExternalIndexReport, ExternalError> {
        self.index_source_with_hook(source, tombstones, || {})
    }

    /// [Self::index_source] with a hook between the walk and the write transaction (tests drive a
    /// concurrent forget or remove there). Suppression and removal are re-read inside the
    /// immediate transaction, so whatever commits before it wins.
    pub(crate) fn index_source_with_hook(
        &mut self,
        source: &ExternalSource,
        tombstones: &[ForgetTombstone],
        before_write: impl FnOnce(),
    ) -> Result<ExternalIndexReport, ExternalError> {
        if !external_sources_supported() {
            return Err(unsupported());
        }
        let root = PathBuf::from(&source.path);
        let root_ok = fs::symlink_metadata(&root)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            && fs::canonicalize(&root).is_ok_and(|c| c == root)
            && denied_reason(&root).is_none();
        if !root_ok {
            self.record_state(
                &source.id,
                &ExternalIndexReport::default(),
                Some("external_source_missing"),
            )?;
            return Err(ExternalError::new(
                "external_source_missing",
                "the folder is gone, moved, or no longer allowed",
            ));
        }
        let mut skipped = MemoryExternalSkipCounts::default();
        let Ok(Walk {
            files: walked,
            mut incomplete,
        }) = walk(&root, &mut skipped)
        else {
            // The folder is there but cannot be listed (permissions): keep every row and say so,
            // never an empty Ready pass (#5758). The last report stays, so its counts still show.
            let last: Option<String> = self
                .conn
                .query_row(
                    "SELECT report FROM source_state WHERE source_id = ?1",
                    params![source.id],
                    |r| r.get(0),
                )
                .optional()?;
            let last: ExternalIndexReport = last
                .and_then(|report| serde_json::from_str(&report).ok())
                .unwrap_or_default();
            self.record_state(&source.id, &last, Some("external_source_unreadable"))?;
            return Err(ExternalError::new(
                "external_source_unreadable",
                "the folder could not be read",
            ));
        };
        let mut existing: BTreeMap<String, (i64, i64, String)> = BTreeMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT rel_path, size, mtime_ns, sha256 FROM files WHERE source_id = ?1",
            )?;
            let rows = stmt.query_map(params![source.id], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })?;
            for row in rows {
                let (rel, v) = row?;
                existing.insert(rel, v);
            }
        }
        let now = now_rfc3339();
        let mut report = ExternalIndexReport::default();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        before_write();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM removed_sources WHERE source_id = ?1)",
            params![source.id],
            |r| r.get(0),
        )?;
        if removed {
            return Err(ExternalError::new(
                "external_source_unknown",
                "the folder was removed while it was being indexed",
            ));
        }
        let suppressed: BTreeSet<String> = {
            let mut stmt = tx.prepare("SELECT rel_path FROM suppressed WHERE source_id = ?1")?;
            let rows = stmt.query_map(params![source.id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for file in walked {
            if suppressed.contains(&file.rel) {
                skipped.forgotten += 1;
                continue;
            }
            if let Some((size, mtime, _)) = existing.get(&file.rel)
                && *size == file.size as i64
                && *mtime == file.mtime_ns
            {
                seen.insert(file.rel.clone());
                report.unchanged += 1;
                report.files += 1;
                report.bytes += file.size;
                continue;
            }
            let Some(bytes) = read_verified_file(&root, &file.abs, EXTERNAL_MAX_FILE_BYTES)? else {
                skipped.unreadable += 1;
                // There but not readable (permissions): its row stays until a pass can read it.
                if fs::File::open(&file.abs)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
                {
                    incomplete.push(file.rel.clone());
                }
                continue;
            };
            let sha = sha256_hex(&bytes);
            if let Some((_, _, old_sha)) = existing.get(&file.rel)
                && *old_sha == sha
            {
                tx.execute(
                    "UPDATE files SET size = ?3, mtime_ns = ?4 WHERE source_id = ?1 AND rel_path = ?2",
                    params![source.id, file.rel, bytes.len() as i64, file.mtime_ns],
                )?;
                seen.insert(file.rel.clone());
                report.unchanged += 1;
                report.files += 1;
                report.bytes += bytes.len() as u64;
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                skipped.unreadable += 1;
                continue;
            };
            if scan_for_secrets(&text).is_err() {
                skipped.secret += 1;
                continue;
            }
            let logical = external_logical_path(&source.id, &file.rel);
            let Some(clean) = scrub_content_against_tombstones(tombstones, &logical, &text) else {
                skipped.forgotten += 1;
                continue;
            };
            upsert_row(
                &tx,
                RowWrite {
                    source_id: &source.id,
                    rel: &file.rel,
                    size: file.size,
                    mtime_ns: file.mtime_ns,
                    sha: &sha,
                    content: &clean,
                    now: &now,
                },
            )?;
            seen.insert(file.rel.clone());
            report.updated += 1;
            report.files += 1;
            report.bytes += clean.len() as u64;
        }
        // A file under a path this walk could not list or inspect is kept until a pass can tell.
        for rel in existing
            .keys()
            .filter(|r| !seen.contains(*r) && !incomplete.iter().any(|p| is_within(r, p)))
        {
            delete_row(&tx, &source.id, rel)?;
            report.removed += 1;
        }
        tx.commit()?;
        maintain_external_sqlite(&self.conn, false);
        report.skipped = SkipCountsDisk::from(&skipped);
        self.record_state(&source.id, &report, None)?;
        Ok(report)
    }

    fn record_state(
        &self,
        source_id: &str,
        report: &ExternalIndexReport,
        error: Option<&str>,
    ) -> Result<(), ExternalError> {
        let json = serde_json::to_string(report)
            .map_err(|e| ExternalError::new("external_index_error", e.to_string()))?;
        self.conn.execute(
            "INSERT INTO source_state (source_id, report, indexed_at, error) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(source_id) DO UPDATE SET report = excluded.report,
               indexed_at = excluded.indexed_at, error = excluded.error",
            params![source_id, json, now_rfc3339(), error],
        )?;
        Ok(())
    }

    /// Status row of one source for the UI.
    pub fn status(
        &self,
        source: &ExternalSource,
    ) -> Result<MemoryExternalSourceStatus, ExternalError> {
        let (file_count, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(CAST(content AS BLOB))), 0) FROM files WHERE source_id = ?1",
            params![source.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let state: Option<(String, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT report, indexed_at, error FROM source_state WHERE source_id = ?1",
                params![source.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (skipped, last, error) = match state {
            Some((report, at, error)) => {
                let report: ExternalIndexReport = serde_json::from_str(&report).unwrap_or_default();
                (
                    MemoryExternalSkipCounts::from(&report.skipped),
                    Some(at),
                    error,
                )
            }
            None => (MemoryExternalSkipCounts::default(), None, None),
        };
        let root_present = fs::symlink_metadata(&source.path)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        let state = match error.as_deref() {
            Some("external_source_missing") => MemoryExternalSourceState::Missing,
            _ if !root_present => MemoryExternalSourceState::Missing,
            Some(_) => MemoryExternalSourceState::Error,
            None => MemoryExternalSourceState::Ready,
        };
        Ok(MemoryExternalSourceStatus {
            id: source.id.clone(),
            label: source.label.clone(),
            path: source.path.clone(),
            added_at: source.added_at.clone(),
            state,
            file_count: u32::try_from(file_count).unwrap_or(u32::MAX),
            indexed_bytes: u64::try_from(bytes).unwrap_or(0),
            skipped,
            last_indexed_at: last,
            error,
        })
    }

    /// Records a failed pass without touching rows.
    pub fn record_error(&self, source_id: &str, code: &str) -> Result<(), ExternalError> {
        self.record_state(source_id, &ExternalIndexReport::default(), Some(code))
    }

    /// Deletes every row of a source (files on disk are untouched). Returns rows removed.
    pub fn remove_source(&mut self, source_id: &str) -> Result<u32, ExternalError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO removed_sources (source_id) VALUES (?1)",
            params![source_id],
        )?;
        tx.execute(
            "DELETE FROM files_fts WHERE source_id = ?1",
            params![source_id],
        )?;
        let n = tx.execute("DELETE FROM files WHERE source_id = ?1", params![source_id])?;
        tx.execute(
            "DELETE FROM suppressed WHERE source_id = ?1",
            params![source_id],
        )?;
        tx.execute(
            "DELETE FROM source_state WHERE source_id = ?1",
            params![source_id],
        )?;
        tx.commit()?;
        maintain_external_sqlite(&self.conn, true);
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Forgets one external file: drops its row and keeps it out of later passes. The file on disk
    /// is untouched. Returns whether a row existed.
    pub fn suppress_path(&mut self, logical: &str) -> Result<bool, ExternalError> {
        let (id, rel) = parse_external_path(logical).ok_or_else(|| {
            ExternalError::new("external_source_unknown", "not an external memory path")
        })?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO suppressed (source_id, rel_path) VALUES (?1, ?2)",
            params![id, rel],
        )?;
        let existed = delete_row(&tx, &id, &rel)?;
        tx.commit()?;
        if existed {
            maintain_external_sqlite(&self.conn, false);
        }
        Ok(existed)
    }

    /// Re-applies tombstones to every cached row (after a sentence forget). Returns rows changed.
    pub fn apply_tombstones(
        &mut self,
        tombstones: &[ForgetTombstone],
    ) -> Result<u32, ExternalError> {
        if tombstones.is_empty() {
            return Ok(0);
        }
        let rows: Vec<(String, String, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT source_id, rel_path, content FROM files")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?
        };
        let tx = self.conn.transaction()?;
        let mut changed = 0;
        for (id, rel, content) in rows {
            let logical = external_logical_path(&id, &rel);
            match scrub_content_against_tombstones(tombstones, &logical, &content) {
                Some(clean) if clean == content => {}
                Some(clean) => {
                    tx.execute(
                        "UPDATE files SET content = ?3, sha256 = ?4 WHERE source_id = ?1 AND rel_path = ?2",
                        params![id, rel, clean, sha256_hex(clean.as_bytes())],
                    )?;
                    tx.execute(
                        "DELETE FROM files_fts WHERE source_id = ?1 AND rel_path = ?2",
                        params![id, rel],
                    )?;
                    tx.execute(
                        "INSERT INTO files_fts (source_id, rel_path, body) VALUES (?1, ?2, ?3)",
                        params![id, rel, clean],
                    )?;
                    changed += 1;
                }
                None => {
                    delete_row(&tx, &id, &rel)?;
                    tx.execute(
                        "INSERT OR IGNORE INTO suppressed (source_id, rel_path) VALUES (?1, ?2)",
                        params![id, rel],
                    )?;
                    changed += 1;
                }
            }
        }
        tx.commit()?;
        if changed > 0 {
            maintain_external_sqlite(&self.conn, false);
        }
        Ok(changed)
    }

    /// Searches the given sources (`(id, label)`). Hits are filtered against tombstones and carry
    /// `kind: external` and their source.
    pub fn search(
        &self,
        query: &str,
        sources: &[(String, String)],
        limit: usize,
        tombstones: &[ForgetTombstone],
    ) -> Result<Vec<MemorySearchHit>, ExternalError> {
        let terms = query_terms(query);
        if terms.is_empty() || sources.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let labels: BTreeMap<&str, &str> = sources
            .iter()
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect();
        let mut candidates: BTreeMap<(String, String), Candidate> = BTreeMap::new();
        let fts_terms: Vec<&String> = terms.iter().filter(|t| t.chars().count() >= 3).collect();
        if !fts_terms.is_empty() {
            let expr = fts_terms
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut stmt = self.conn.prepare(
                "SELECT f.source_id, f.rel_path, f.content, f.sha256, f.indexed_at, bm25(files_fts)
                 FROM files_fts JOIN files AS f
                   ON f.source_id = files_fts.source_id AND f.rel_path = files_fts.rel_path
                 WHERE files_fts MATCH ?1
                   AND NOT EXISTS (SELECT 1 FROM suppressed s
                                   WHERE s.source_id = f.source_id AND s.rel_path = f.rel_path)
                   AND NOT EXISTS (SELECT 1 FROM removed_sources r WHERE r.source_id = f.source_id)
                 ORDER BY bm25(files_fts) ASC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![expr, (limit * 8) as i64], |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    Candidate {
                        content: r.get(2)?,
                        sha: r.get(3)?,
                        at: r.get(4)?,
                        bm25: r.get(5)?,
                        fts: true,
                    },
                ))
            })?;
            for row in rows {
                let (key, cand) = row?;
                candidates.insert(key, cand);
            }
        }
        for t in terms.iter().filter(|t| t.chars().count() < 3) {
            let mut stmt = self.conn.prepare(
                "SELECT f.source_id, f.rel_path, f.content, f.sha256, f.indexed_at FROM files AS f
                 WHERE instr(lower(f.content), ?1) > 0
                   AND NOT EXISTS (SELECT 1 FROM suppressed s
                                   WHERE s.source_id = f.source_id AND s.rel_path = f.rel_path)
                   AND NOT EXISTS (SELECT 1 FROM removed_sources r WHERE r.source_id = f.source_id)
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![t, (limit * 8) as i64], |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    Candidate {
                        content: r.get(2)?,
                        sha: r.get(3)?,
                        at: r.get(4)?,
                        bm25: 0.0,
                        fts: false,
                    },
                ))
            })?;
            for row in rows {
                let (key, cand) = row?;
                candidates.entry(key).or_insert(cand);
            }
        }
        let mut hits: Vec<MemorySearchHit> = Vec::new();
        for ((id, rel), cand) in candidates {
            let Some(label) = labels.get(id.as_str()) else {
                continue;
            };
            let logical = external_logical_path(&id, &rel);
            let Some(clean) = scrub_content_against_tombstones(tombstones, &logical, &cand.content)
            else {
                continue;
            };
            let Some((line_no, line, matched)) = best_line(&clean, &terms) else {
                continue;
            };
            let excerpt: String = line.trim().chars().take(EXCERPT_MAX_CHARS).collect();
            let score = (matched as i64) * 1_000 + (-cand.bm25 * 100.0).clamp(0.0, 900.0) as i64;
            hits.push(MemorySearchHit {
                path: logical,
                kind: MemoryFileKind::External,
                line: line_no,
                end_line: line_no,
                excerpt,
                match_kind: if cand.fts {
                    MemoryMatchKind::Fts
                } else {
                    MemoryMatchKind::Exact
                },
                score,
                revision: format!("sha256:{}", cand.sha),
                updated_at: cand.at,
                external_source: Some(MemoryExternalSourceRef {
                    source_id: id.clone(),
                    label: (*label).to_owned(),
                }),
            });
        }
        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        hits.truncate(limit);
        Ok(hits)
    }

    /// Indexed text of one external file (read-only), filtered against tombstones:
    /// `(content, revision, indexed_at)`.
    pub fn read(
        &self,
        logical: &str,
        active_sources: &[String],
        tombstones: &[ForgetTombstone],
    ) -> Result<Option<(String, String, String)>, ExternalError> {
        let Some((id, rel)) = parse_external_path(logical) else {
            return Ok(None);
        };
        if !active_sources.contains(&id) {
            return Ok(None);
        }
        let row: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT f.content, f.sha256, f.indexed_at FROM files AS f
                 WHERE f.source_id = ?1 AND f.rel_path = ?2
                   AND NOT EXISTS (SELECT 1 FROM suppressed s
                                   WHERE s.source_id = f.source_id AND s.rel_path = f.rel_path)
                   AND NOT EXISTS (SELECT 1 FROM removed_sources r WHERE r.source_id = f.source_id)",
                params![id, rel],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.and_then(|(content, sha, at)| {
            scrub_content_against_tombstones(tombstones, logical, &content)
                .map(|clean| (clean, format!("sha256:{sha}"), at))
        }))
    }
}

struct Candidate {
    content: String,
    sha: String,
    at: String,
    bm25: f64,
    fts: bool,
}

struct RowWrite<'a> {
    source_id: &'a str,
    rel: &'a str,
    size: u64,
    mtime_ns: i64,
    sha: &'a str,
    content: &'a str,
    now: &'a str,
}

fn upsert_row(tx: &rusqlite::Transaction<'_>, row: RowWrite<'_>) -> Result<(), ExternalError> {
    tx.execute(
        "INSERT INTO files (source_id, rel_path, size, mtime_ns, sha256, content, indexed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(source_id, rel_path) DO UPDATE SET size = excluded.size,
           mtime_ns = excluded.mtime_ns, sha256 = excluded.sha256, content = excluded.content,
           indexed_at = excluded.indexed_at",
        params![
            row.source_id,
            row.rel,
            row.size as i64,
            row.mtime_ns,
            row.sha,
            row.content,
            row.now
        ],
    )?;
    tx.execute(
        "DELETE FROM files_fts WHERE source_id = ?1 AND rel_path = ?2",
        params![row.source_id, row.rel],
    )?;
    tx.execute(
        "INSERT INTO files_fts (source_id, rel_path, body) VALUES (?1, ?2, ?3)",
        params![row.source_id, row.rel, row.content],
    )?;
    Ok(())
}

fn delete_row(
    tx: &rusqlite::Transaction<'_>,
    source_id: &str,
    rel: &str,
) -> Result<bool, ExternalError> {
    tx.execute(
        "DELETE FROM files_fts WHERE source_id = ?1 AND rel_path = ?2",
        params![source_id, rel],
    )?;
    let n = tx.execute(
        "DELETE FROM files WHERE source_id = ?1 AND rel_path = ?2",
        params![source_id, rel],
    )?;
    Ok(n > 0)
}

/// Lower-cased query terms of two or more characters, Hangul particles stripped.
fn query_terms(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        for t in [raw.to_owned(), crate::search::strip_hangul_suffix(raw)] {
            if t.chars().count() >= 2 && !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// 1-based line with the most distinct term matches.
fn best_line<'a>(content: &'a str, terms: &[String]) -> Option<(u32, &'a str, usize)> {
    let mut best: Option<(u32, &str, usize)> = None;
    for (i, line) in content.lines().enumerate() {
        let lower = line.to_lowercase();
        let matched = terms.iter().filter(|t| lower.contains(t.as_str())).count();
        if matched > 0 && best.is_none_or(|(_, _, m)| matched > m) {
            best = Some((i as u32 + 1, line, matched));
        }
    }
    best
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn identity_check_refuses_a_symlink_swapped_back_after_open() {
        let base = tempfile::Builder::new()
            .prefix("memv3-swap-")
            .tempdir()
            .unwrap();
        let root = base.path().join("vault");
        let outside = base.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        fs::write(outside.join("secret.md"), "outside text").unwrap();
        let target = root.join("note.md");
        // At open time the path is a symlink to a file outside the root ...
        symlink(outside.join("secret.md"), &target).unwrap();
        let got = read_verified_file_with_hook(&root, &target, 1024, || {
            // ... and before the check it is a regular file inside the root again.
            fs::remove_file(&target).unwrap();
            fs::write(&target, "inside text").unwrap();
        })
        .unwrap();
        assert_eq!(got, None, "the handle still points outside the root");
        // Without a swap the same path reads normally.
        assert_eq!(
            read_verified_file(&root, &target, 1024).unwrap().as_deref(),
            Some(b"inside text".as_slice())
        );
    }

    fn race_fixture() -> (tempfile::TempDir, PathBuf, ExternalSource) {
        let base = tempfile::Builder::new()
            .prefix("memv3-race-")
            .tempdir()
            .unwrap();
        let root = fs::canonicalize(base.path()).unwrap();
        let vault = root.join("vault");
        let memory = root.join("memory");
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&memory).unwrap();
        fs::write(
            vault.join("people.md"),
            "Dana Kim prefers morning meetings.\n",
        )
        .unwrap();
        fs::write(
            vault.join("travel.md"),
            "Passport renewal needs two photos.\n",
        )
        .unwrap();
        let src = ExternalSource {
            id: "src-race".to_owned(),
            path: vault.to_string_lossy().into_owned(),
            label: "Notes".to_owned(),
            added_at: "2026-12-12T00:00:00Z".to_owned(),
        };
        (base, memory, src)
    }

    #[test]
    fn forget_committed_during_a_pass_stays_forgotten() {
        let (_base, memory, src) = race_fixture();
        let mut pass = ExternalIndex::open(&memory).unwrap();
        let mut other = ExternalIndex::open(&memory).unwrap();
        let sources = vec![(src.id.clone(), src.label.clone())];
        pass.index_source_with_hook(&src, &[], || {
            // A forget commits after the pass walked the folder and before it writes.
            other.suppress_path("external/src-race/people.md").unwrap();
        })
        .unwrap();
        assert!(
            pass.search("morning meetings", &sources, 10, &[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            pass.read(
                "external/src-race/people.md",
                std::slice::from_ref(&src.id),
                &[]
            )
            .unwrap(),
            None
        );
        assert_eq!(pass.search("passport", &sources, 10, &[]).unwrap().len(), 1);
    }

    #[test]
    fn remove_committed_during_a_pass_leaves_nothing() {
        let (_base, memory, src) = race_fixture();
        let mut pass = ExternalIndex::open(&memory).unwrap();
        let mut other = ExternalIndex::open(&memory).unwrap();
        let sources = vec![(src.id.clone(), src.label.clone())];
        let err = pass
            .index_source_with_hook(&src, &[], || {
                other.remove_source(&src.id).unwrap();
            })
            .unwrap_err();
        assert_eq!(err.code, "external_source_unknown");
        assert!(
            pass.search("passport", &sources, 10, &[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(pass.status(&src).unwrap().file_count, 0);
        // A later pass for the removed id cannot bring it back either.
        assert!(pass.index_source(&src, &[]).is_err());
        assert!(
            pass.search("passport", &sources, 10, &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn deny_policy_matches_components_anywhere() {
        assert!(denied_reason(Path::new("/data/u/Library/Keychains/x.md")).is_some());
        assert!(denied_reason(Path::new("/data/u/notes/.git/x.md")).is_some());
        assert!(denied_reason(Path::new("/etc/hosts")).is_some());
        assert!(denied_reason(Path::new("/data/u/AppData/Roaming/x.md")).is_some());
        assert!(denied_reason(Path::new("/data/u/notes/Library/x.md")).is_none());
        assert!(denied_reason(Path::new("/data/u/notes/daily/x.md")).is_none());
    }

    #[test]
    fn external_paths_refuse_traversal() {
        assert_eq!(
            parse_external_path("external/src-1/a/b.md"),
            Some(("src-1".to_owned(), "a/b.md".to_owned()))
        );
        for bad in [
            "external/src-1/../x.md",
            "external/src-1/.hidden/x.md",
            "external/../x.md",
            "external/src-1/",
            "external/src-1//x.md",
            "projects/x.md",
        ] {
            assert_eq!(parse_external_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn external_sqlite_uses_incremental_auto_vacuum_and_non_blocking_reclaim() {
        let dir = tempfile::tempdir().unwrap();
        let mut idx = ExternalIndex::open(dir.path()).unwrap();
        let auto_vacuum: i64 = idx
            .conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "external.sqlite must use INCREMENTAL auto_vacuum"
        );

        let blob = "x".repeat(3_500);
        {
            let tx = idx.conn.transaction().unwrap();
            for i in 0..400u32 {
                tx.execute(
                    "INSERT INTO files (source_id, rel_path, size, mtime_ns, sha256, content, indexed_at)
                     VALUES (?1, ?2, ?3, 1, 'h', ?4, '2026-12-13T00:00:00Z')",
                    params!["src-1", format!("f{i}.md"), blob.len() as i64, &blob],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        idx.conn
            .execute("DELETE FROM files WHERE source_id = 'src-1'", [])
            .unwrap();
        let before: i64 = idx
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(before > 20, "expected freelist pages > 20, got {before}");
        maintain_external_sqlite(&idx.conn, false);
        let after: i64 = idx
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(
            after < before,
            "expected incremental vacuum to shrink freelist ({before} -> {after})"
        );
        assert!(
            before - after <= i64::from(EXTERNAL_VACUUM_MAX_PAGES),
            "reclaim must stay bounded to <= {EXTERNAL_VACUUM_MAX_PAGES} pages"
        );

        let reader = Connection::open(dir.path().join(INDEX_DIR).join(INDEX_DB_FILE)).unwrap();
        reader
            .execute_batch("BEGIN DEFERRED; SELECT count(*) FROM files;")
            .unwrap();
        let started = std::time::Instant::now();
        let removed = idx.remove_source("src-1").unwrap();
        assert_eq!(removed, 0);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "remove_source checkpoint blocked on concurrent reader: {:?}",
            started.elapsed()
        );
        let _ = reader.execute_batch("COMMIT;");
    }
}

/// Bounded incremental vacuum + non-blocking WAL checkpoint for `external.sqlite`.
/// Never issues full `VACUUM` or `PRAGMA incremental_vacuum(0)` and never blocks on `TRUNCATE`.
fn external_reclaim_pages(conn: &Connection) -> u32 {
    let Ok(auto_vacuum) = conn.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))
    else {
        return 0;
    };
    if auto_vacuum != 2 {
        return 0;
    }
    let page_size = conn
        .pragma_query_value(None, "page_size", |r| r.get::<_, i64>(0))
        .ok()
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(0);
    let page_count = conn
        .pragma_query_value(None, "page_count", |r| r.get::<_, i64>(0))
        .ok()
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(0);
    let freelist = conn
        .pragma_query_value(None, "freelist_count", |r| r.get::<_, i64>(0))
        .ok()
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(0);
    if page_size == 0 {
        return 0;
    }
    let db_bytes = page_count.saturating_mul(page_size);
    let budget_bytes = (db_bytes.saturating_mul(EXTERNAL_FREE_BUDGET_PERCENT) / 100)
        .min(EXTERNAL_FREE_BUDGET_CAP_BYTES);
    let budget_pages = budget_bytes / page_size;
    freelist
        .saturating_sub(budget_pages)
        .min(u64::from(EXTERNAL_VACUUM_MAX_PAGES)) as u32
}

fn maintain_external_sqlite(conn: &Connection, truncate: bool) {
    let pages = external_reclaim_pages(conn);
    if pages > 0
        && let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
    }
}

#[cfg(all(test, not(unix)))]
mod non_unix_tests {
    use super::*;

    #[test]
    fn non_unix_hosts_refuse_external_folders() {
        let dir = std::env::temp_dir();
        let err = validate_root(&dir.to_string_lossy(), &RootPolicy::default(), &[]).unwrap_err();
        assert_eq!(err.code, "external_sources_unsupported");
        assert!(!external_sources_supported());
    }
}
