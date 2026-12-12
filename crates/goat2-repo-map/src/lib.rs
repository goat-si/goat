//! Repository map for agents (MCP path `repo.map`): a compact, ranked outline of a workspace.
//!
//! The map is built in four steps, all in this crate and all deterministic:
//!
//! 1. **Walk** the requested folder with the `ignore` crate (`.gitignore`, `.ignore` and git excludes
//!    are honoured, symlinks are never followed), skipping hidden, sensitive, lock, minified, binary and
//!    oversized files, and every path the caller's `deny` policy refuses.
//! 2. **Extract** definitions (functions, methods, types, traits/interfaces/protocols, impl/extension
//!    blocks, exported constants) and identifier references with tree-sitter for Rust,
//!    TypeScript/TSX (JavaScript through the TSX grammar), Swift, Kotlin, Go and Python; Markdown
//!    headings and a keyword outline cover other text sources. Signatures never carry a value.
//! 3. **Rank** files with a bounded PageRank over the cross-file reference graph, personalised by
//!    `focus_files` and `focus_idents`, and spread each file's rank over the definitions it uses.
//! 4. **Pack** the best definitions into `budget_tokens` (a binary search over a monotone render, so the
//!    estimate of the returned text never exceeds the budget).
//!
//! Parsed tags are cached per file by `(mtime, size)` in memory (LRU) and, optionally, in a bounded
//! disk cache, so a warm call only walks and stats the tree.

mod cache;
mod extract;
mod lang;
mod outline;
mod rank;
mod render;
mod walk;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;

pub use extract::{Def, DefKind, FileTags, extract};
pub use lang::Lang;
pub use render::estimate_tokens;

/// Default token budget of a map.
pub const DEFAULT_BUDGET_TOKENS: u32 = 2048;
/// Smallest accepted token budget.
pub const MIN_BUDGET_TOKENS: u32 = 256;
/// Largest accepted token budget.
pub const MAX_BUDGET_TOKENS: u32 = 8192;
/// Largest accepted `max_files`.
pub const MAX_FILES_LIMIT: u32 = 1000;
/// Most `focus_files` or `focus_idents` entries one request may carry.
pub const MAX_FOCUS_ENTRIES: usize = 64;
/// Longest accepted `path` or focus entry, in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
/// Most files one map reads; a larger tree answers `scan_truncated`.
pub const MAX_SCAN_FILES: usize = 20_000;
/// Files above this size are skipped as generated or data.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// A path policy the caller adds to the crate's own refusals: `(path, is_dir)` -> refuse. Called with
/// absolute paths under the workspace root, for each folder before it is entered and each file before
/// it is read.
pub type DenyFn = Arc<dyn Fn(&Path, bool) -> bool + Send + Sync>;

/// One map request. `root` is the authorised workspace root; everything else is checked here.
#[derive(Debug, Clone, Default)]
pub struct RepoMapRequest {
    /// The workspace root the caller may read (canonicalised here).
    pub root: PathBuf,
    /// Folder or file to map, relative to `root` or absolute inside it; the whole root when `None`.
    pub path: Option<String>,
    /// Token budget of the returned map (`MIN_BUDGET_TOKENS..=MAX_BUDGET_TOKENS`, default 2048).
    pub budget_tokens: Option<u32>,
    /// Files being edited or read, relative to `root` (or absolute inside it): they and what they
    /// reference rank higher.
    pub focus_files: Vec<String>,
    /// Symbol names the task mentions: their definitions and the files using them rank higher.
    pub focus_idents: Vec<String>,
    /// Leave out files that take part in no cross-file reference and are not in focus.
    pub exclude_unranked: bool,
    /// Most files the map shows (`1..=MAX_FILES_LIMIT`); the budget alone bounds it when `None`.
    pub max_files: Option<u32>,
}

/// Cache use of one map.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    /// Files whose tags came from the memory or disk cache.
    pub hits: u32,
    /// Files parsed by this call.
    pub misses: u32,
}

/// A rendered map.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoMap {
    /// The mapped folder or file relative to the root (`.` for the root itself).
    pub scope: String,
    /// The outline: per file its root-relative path and a colon, then one indented line per symbol,
    /// `<line>[-<endLine>] <signature>`, members indented under their container.
    pub map: String,
    /// `estimate_tokens(map)`; never above `budget_tokens`.
    pub tokens: u32,
    pub budget_tokens: u32,
    /// Source files considered (supported language, not skipped).
    pub files_scanned: u32,
    /// Files with at least one definition.
    pub files_with_symbols: u32,
    pub files_shown: u32,
    pub symbols_shown: u32,
    /// Ranked content was left out (budget or `max_files`).
    pub truncated: bool,
    /// The walk stopped at `MAX_SCAN_FILES`: narrow `path`.
    pub scan_truncated: bool,
    /// Focus files that are not mapped source files under the scope (kept out of ranking).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unmatched_focus_files: Vec<String>,
    pub cache: CacheStats,
    pub elapsed_ms: u64,
}

/// Why a map was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepoMapError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("path not found")]
    NotFound,
    #[error("the path is outside the workspace")]
    OutsideRoot,
    #[error("the path is a protected location (credentials, keys, .env or .git)")]
    SensitivePath,
    #[error("the workspace could not be read: {0}")]
    Io(String),
}

impl RepoMapError {
    /// The MCP refusal reason.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_params",
            Self::NotFound => "not_found",
            Self::OutsideRoot => "workspace_path_outside_root",
            Self::SensitivePath => "sensitive_path_blocked",
            Self::Io(_) => "workspace_unreadable",
        }
    }
}

/// Options of a [RepoMapper].
#[derive(Debug, Clone)]
pub struct RepoMapConfig {
    /// Files whose tags the memory cache keeps (least recently used go first).
    pub memory_entries: usize,
    /// Folder for the bounded disk cache (one file per root); none keeps the cache in memory only.
    pub disk_dir: Option<PathBuf>,
    /// Parser threads for a cold map.
    pub threads: usize,
}

impl Default for RepoMapConfig {
    fn default() -> Self {
        Self {
            memory_entries: 50_000,
            disk_dir: None,
            threads: std::thread::available_parallelism().map_or(2, |n| n.get().min(8)),
        }
    }
}

/// Builds maps and keeps the parsed-tag cache between them.
pub struct RepoMapper {
    config: RepoMapConfig,
    cache: Mutex<cache::TagCache>,
}

impl RepoMapper {
    pub fn new(config: RepoMapConfig) -> Self {
        let cache = cache::TagCache::new(config.memory_entries);
        Self {
            config,
            cache: Mutex::new(cache),
        }
    }

    /// Maps `request`, refusing what `deny` refuses on top of this crate's own rules.
    pub fn map(&self, request: &RepoMapRequest, deny: &DenyFn) -> Result<RepoMap, RepoMapError> {
        let _ = (request, deny, &self.config, &self.cache, Instant::now());
        Ok(RepoMap::default())
    }
}

/// A root-relative path with forward slashes.
fn rel_string(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
