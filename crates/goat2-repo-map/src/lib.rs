//! Repository map for agents (MCP path `repo.map`): a compact, ranked outline of a workspace.
//!
//! The map is built in four steps, all in this crate and all deterministic:
//!
//! 1. **Walk** the requested folder with the `ignore` crate (`.gitignore`, `.ignore` and git excludes
//!    are honoured, symlinks are never followed), skipping hidden, sensitive, lock, minified, binary and
//!    oversized files, and every path the caller's `deny` policy refuses. Past [MAX_SCAN_FILES] the
//!    files are picked in turns across folders, code before tests and Markdown.
//! 2. **Extract** definitions (functions, methods, types, traits/interfaces/protocols, impl/extension
//!    blocks, exported constants) and identifier references with tree-sitter for Rust,
//!    TypeScript/TSX (JavaScript through the TSX grammar), Swift, Kotlin, Go and Python; Markdown
//!    headings and a keyword outline cover other text sources. Signatures never carry a value.
//! 3. **Rank** files with a bounded PageRank over the cross-file reference graph, personalised by
//!    `focus_files` and `focus_idents`, and spread each file's rank over the definitions it uses (its
//!    best one ranks with the whole file). A name resolves within its language family, a member only
//!    from files that name its container, and a name with several definers splits its weight.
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
mod read;
mod render;
mod walk;

use std::path::{Component, Path, PathBuf};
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
/// Most files one map reads; a larger tree answers `scan_truncated`, its files taken from the
/// folders in turn.
pub const MAX_SCAN_FILES: usize = 20_000;
/// Files above this size are skipped as generated or data.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Most definitions one map ranks; files past it are left out (`scan_truncated`).
pub const MAX_TOTAL_DEFS: usize = 400_000;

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
        let started = Instant::now();
        let budget = validate(request)?;
        let root =
            std::fs::canonicalize(&request.root).map_err(|e| RepoMapError::Io(e.to_string()))?;
        if !root.is_dir() {
            return Err(RepoMapError::Io(
                "the workspace root is not a folder".into(),
            ));
        }
        if root.components().any(|c| {
            matches!(c, Component::Normal(seg) if walk::sensitive_dir_name(&seg.to_string_lossy()))
        }) || root
            .file_name()
            .is_some_and(|name| walk::sensitive_name(&name.to_string_lossy()))
            || deny(&root, true)
        {
            return Err(RepoMapError::SensitivePath);
        }
        let (target, scope) = resolve_target(&root, &request.root, request.path.as_deref(), deny)?;
        // Focus files stay in a map the file cap cuts.
        let keep = request
            .focus_files
            .iter()
            .filter_map(|e| focus_rel(&root, &request.root, e.trim()))
            .collect();
        let (candidates, scan_truncated) = walk::walk(&root, &target, deny, &keep, MAX_SCAN_FILES);

        if let Some(dir) = &self.config.disk_dir
            && self.lock().first_visit(&root)
        {
            let saved = cache::load(dir, &root);
            let mut cache = self.lock();
            for (path, stamp, tags) in saved {
                cache.seed(path, stamp, tags);
            }
        }
        let mut tags: Vec<Option<cache::Tags>> = {
            let mut cache = self.lock();
            candidates
                .iter()
                .map(|c| cache.get(&c.abs, c.stamp))
                .collect()
        };
        let misses: Vec<usize> = (0..candidates.len())
            .filter(|&i| tags[i].is_none())
            .collect();
        let reader = read::Reader::open(&root).map_err(|e| RepoMapError::Io(e.to_string()))?;
        let parsed = parse_all(&reader, &candidates, &misses, self.config.threads);
        {
            let mut cache = self.lock();
            for (i, outcome) in misses.iter().zip(&parsed) {
                if let Outcome::Tags(parsed) = outcome {
                    cache.insert(
                        candidates[*i].abs.clone(),
                        candidates[*i].stamp,
                        parsed.clone(),
                    );
                }
            }
        }
        let entries = apply_outcomes(&candidates, &mut tags, &misses, parsed);
        if !misses.is_empty()
            && let Some(dir) = &self.config.disk_dir
        {
            // A walk of the whole root replaces the saved set (deleted files drop out); a scoped or
            // truncated one only updates what it saw (a file past the cap keeps its saved tags).
            let keep: Box<dyn Fn(&str) -> bool> = if scan_truncated {
                Box::new(|_| true)
            } else if scope == "." {
                Box::new(|_| false)
            } else {
                let prefix = format!("{scope}/");
                let scope = scope.clone();
                Box::new(move |rel| rel != scope && !rel.starts_with(&prefix))
            };
            cache::store(dir, &root, entries, &*keep);
        }

        // Files the map reads, in walk order, up to [MAX_TOTAL_DEFS] definitions.
        let mut scan_truncated = scan_truncated;
        let mut defs = 0usize;
        let mut files: Vec<(&walk::Candidate, Arc<FileTags>)> = Vec::new();
        for (c, t) in candidates.iter().zip(tags) {
            let Some(t) = t.flatten() else {
                continue;
            };
            defs += t.defs.len();
            if defs > MAX_TOTAL_DEFS {
                scan_truncated = true;
                break;
            }
            files.push((c, t));
        }
        let (focus, unmatched_focus_files) =
            resolve_focus(&root, &request.root, &request.focus_files, &files);
        let rank_files: Vec<rank::RankFile<'_>> = files
            .iter()
            .enumerate()
            .map(|(i, (c, t))| rank::RankFile {
                rel: &c.rel,
                tags: t,
                focus: focus.contains(&i),
            })
            .collect();
        let items = rank::rank(&rank_files, &request.focus_idents, request.exclude_unranked);

        let render_files: Vec<render::RenderFile<'_>> = files
            .iter()
            .map(|(c, t)| render::RenderFile {
                rel: &c.rel,
                tags: t,
            })
            .collect();
        let packed = render::pack(&render_files, &items, budget, request.max_files);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Ok(RepoMap {
            scope,
            map: packed.text,
            tokens: packed.tokens,
            budget_tokens: budget,
            files_scanned: count(files.len()),
            files_with_symbols: count(files.iter().filter(|(_, t)| !t.defs.is_empty()).count()),
            files_shown: packed.files,
            symbols_shown: packed.symbols,
            truncated: packed.truncated,
            scan_truncated,
            unmatched_focus_files,
            cache: CacheStats {
                hits: count(candidates.len() - misses.len()),
                misses: count(misses.len()),
            },
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, cache::TagCache> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The checked budget of `request`.
fn validate(request: &RepoMapRequest) -> Result<u32, RepoMapError> {
    let invalid = |m: String| Err(RepoMapError::InvalidRequest(m));
    let budget = request.budget_tokens.unwrap_or(DEFAULT_BUDGET_TOKENS);
    if !(MIN_BUDGET_TOKENS..=MAX_BUDGET_TOKENS).contains(&budget) {
        return invalid(format!(
            "budgetTokens must be {MIN_BUDGET_TOKENS}..={MAX_BUDGET_TOKENS}"
        ));
    }
    if request
        .max_files
        .is_some_and(|m| !(1..=MAX_FILES_LIMIT).contains(&m))
    {
        return invalid(format!("maxFiles must be 1..={MAX_FILES_LIMIT}"));
    }
    for (field, list) in [
        ("focusFiles", &request.focus_files),
        ("focusIdents", &request.focus_idents),
    ] {
        if list.len() > MAX_FOCUS_ENTRIES {
            return invalid(format!("{field} takes at most {MAX_FOCUS_ENTRIES} entries"));
        }
        if list
            .iter()
            .any(|e| e.len() > MAX_PATH_BYTES || e.contains('\0'))
        {
            return invalid(format!("{field} has an entry that is too long or not text"));
        }
    }
    if let Some(path) = &request.path
        && (path.len() > MAX_PATH_BYTES || path.contains('\0'))
    {
        return invalid("path is too long or not text".into());
    }
    Ok(budget)
}

/// `.` and `..` folded without touching the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The canonical folder or file `path` names under `root` (canonical; `given` is the root as the
/// caller spelled it) and its root-relative scope. Refused: anything outside the root (also through
/// a symlink), a sensitive component, anything `deny` refuses on the way down.
fn resolve_target(
    root: &Path,
    given: &Path,
    path: Option<&str>,
    deny: &DenyFn,
) -> Result<(PathBuf, String), RepoMapError> {
    let Some(raw) = path.map(str::trim).filter(|p| !p.is_empty() && *p != ".") else {
        return Ok((root.to_path_buf(), ".".into()));
    };
    let requested = Path::new(raw);
    if matches!(raw.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
        || requested.components().any(|c| {
            matches!(
                c,
                Component::Prefix(p)
                    if matches!(
                        p.kind(),
                        std::path::Prefix::UNC(..)
                            | std::path::Prefix::VerbatimUNC(..)
                            | std::path::Prefix::DeviceNS(..)
                    )
            )
        })
    {
        return Err(RepoMapError::OutsideRoot);
    }
    let joined = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let folded = lexical(&joined);
    let inside = folded.starts_with(root) || folded.starts_with(lexical(given));
    let real = match std::fs::canonicalize(&joined) {
        Ok(real) => real,
        Err(_) if !inside => return Err(RepoMapError::OutsideRoot),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let named = folded
                .strip_prefix(root)
                .or_else(|_| folded.strip_prefix(lexical(given)));
            if named.is_ok_and(|rel| {
                rel.components()
                    .any(|c| walk::sensitive_name(&c.as_os_str().to_string_lossy()))
            }) {
                return Err(RepoMapError::SensitivePath);
            }
            return Err(RepoMapError::NotFound);
        }
        Err(e) => return Err(RepoMapError::Io(e.to_string())),
    };
    let Ok(rel) = real.strip_prefix(root) else {
        return Err(RepoMapError::OutsideRoot);
    };
    if rel
        .components()
        .any(|c| walk::sensitive_name(&c.as_os_str().to_string_lossy()))
    {
        return Err(RepoMapError::SensitivePath);
    }
    // The caller's policy, for every folder on the way down and the target itself.
    let mut current = root.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    for (i, part) in parts.iter().enumerate() {
        current.push(part.as_os_str());
        let is_dir = i + 1 < parts.len() || real.is_dir();
        if deny(&current, is_dir) {
            return Err(RepoMapError::SensitivePath);
        }
    }
    let scope = rel_string(rel);
    Ok((real, if scope.is_empty() { ".".into() } else { scope }))
}

/// The root-relative path a focus entry names, resolved lexically: a path outside the root is
/// never looked up.
fn focus_rel(root: &Path, given: &Path, entry: &str) -> Option<String> {
    let path = Path::new(entry);
    if path.is_absolute() {
        let folded = lexical(path);
        return folded
            .strip_prefix(root)
            .or_else(|_| folded.strip_prefix(lexical(given)))
            .map(rel_string)
            .ok();
    }
    let folded = lexical(&Path::new("/").join(path));
    let escapes = path
        .components()
        .scan(0i32, |depth, c| {
            *depth += match c {
                Component::ParentDir => -1,
                Component::Normal(_) => 1,
                _ => 0,
            };
            Some(*depth)
        })
        .any(|depth| depth < 0);
    (!escapes)
        .then(|| folded.strip_prefix("/").map(rel_string).ok())
        .flatten()
}

/// Indexes (into `files`) of the focus files, and the entries that name no mapped file.
fn resolve_focus(
    root: &Path,
    given: &Path,
    entries: &[String],
    files: &[(&walk::Candidate, Arc<FileTags>)],
) -> (std::collections::HashSet<usize>, Vec<String>) {
    let mut focus = std::collections::HashSet::new();
    let mut unmatched = Vec::new();
    for entry in entries.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        let rel = focus_rel(root, given, entry);
        match rel.and_then(|rel| files.iter().position(|(c, _)| c.rel == rel)) {
            Some(index) => {
                focus.insert(index);
            }
            None => unmatched.push(entry.to_owned()),
        }
    }
    (focus, unmatched)
}

/// Puts the read outcomes into \`tags\` and returns the entries the disk cache saves.
fn apply_outcomes(
    candidates: &[walk::Candidate],
    tags: &mut [Option<cache::Tags>],
    misses: &[usize],
    parsed: Vec<Outcome>,
) -> Vec<(String, walk::Stamp, cache::Tags)> {
    let mut skipped = vec![false; candidates.len()];
    for (i, outcome) in misses.iter().zip(parsed) {
        tags[*i] = Some(match outcome {
            Outcome::Tags(parsed) => parsed,
            Outcome::Skip => {
                skipped[*i] = true;
                None
            }
        });
    }
    // A skipped read is not saved as unreadable: the next start reads that file again.
    candidates
        .iter()
        .zip(tags.iter())
        .zip(skipped)
        .filter(|(_, skipped)| !skipped)
        .map(|((c, t), _)| (c.rel.clone(), c.stamp, t.clone().flatten()))
        .collect()
}

/// What reading one file gave.
#[derive(Debug)]
enum Outcome {
    /// Its tags (`None`: a file the map does not read: binary, minified), cached.
    Tags(cache::Tags),
    /// Moved or relinked since the walk: not mapped now and not cached.
    Skip,
}

/// Reads (through `reader`, never following a link) and extracts the files at `indexes` on up to
/// `threads` threads, in `indexes` order.
fn parse_all(
    reader: &read::Reader,
    candidates: &[walk::Candidate],
    indexes: &[usize],
    threads: usize,
) -> Vec<Outcome> {
    let parse = |c: &walk::Candidate| -> Outcome {
        let Some(bytes) = reader.read(c) else {
            return Outcome::Skip;
        };
        if walk::unreadable(&bytes) {
            return Outcome::Tags(None);
        }
        Outcome::Tags(Some(Arc::new(extract::extract_lang(c.lang, &bytes))))
    };
    let threads = threads.clamp(1, 16).min(indexes.len().div_ceil(8)).max(1);
    if threads == 1 {
        return indexes.iter().map(|i| parse(&candidates[*i])).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut results: Vec<(usize, Outcome)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(index) = indexes.get(at) else {
                            break;
                        };
                        done.push((at, parse(&candidates[*index])));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect()
    });
    results.sort_by_key(|(at, _)| *at);
    // A worker that panicked left its files out: they are skipped (not cached) this time.
    let mut out = Vec::with_capacity(indexes.len());
    let mut results = results.into_iter().peekable();
    for at in 0..indexes.len() {
        match results.next_if(|(done, _)| *done == at) {
            Some((_, outcome)) => out.push(outcome),
            None => out.push(Outcome::Skip),
        }
    }
    out
}

/// A root-relative path with forward slashes.
fn rel_string(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod outcome_tests {
    use super::*;

    fn candidate(rel: &str) -> walk::Candidate {
        walk::Candidate {
            abs: PathBuf::from("/r").join(rel),
            rel: rel.into(),
            lang: Lang::Rust,
            stamp: walk::Stamp {
                mtime_ns: 1,
                size: 1,
            },
            identity: None,
        }
    }

    /// A read skipped for a moved or relinked file is not saved: after a restart the file is read
    /// again instead of staying hidden as unreadable (review round 2 P2).
    #[test]
    fn a_skipped_read_never_reaches_the_disk_cache() {
        let candidates = [candidate("a.rs"), candidate("b.rs"), candidate("c.rs")];
        let cached = Some(Arc::new(FileTags::default()));
        let mut tags = vec![Some(cached.clone()), None, None];
        let entries = apply_outcomes(
            &candidates,
            &mut tags,
            &[1, 2],
            vec![Outcome::Skip, Outcome::Tags(None)],
        );
        let saved: Vec<(&str, bool)> = entries
            .iter()
            .map(|(rel, _, t)| (rel.as_str(), t.is_some()))
            .collect();
        assert_eq!(saved, vec![("a.rs", true), ("c.rs", false)]);
        assert!(
            tags.iter().all(Option::is_some),
            "every file has an outcome this call"
        );
    }

    #[test]
    fn root_itself_is_checked_against_sensitive_names_and_deny_even_when_path_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let hg = dir.path().join(".hg");
        std::fs::create_dir_all(&hg).unwrap();
        std::fs::write(hg.join("a.rs"), "pub fn hidden() {}\n").unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.rs"), "pub fn visible() {}\n").unwrap();

        let mapper = RepoMapper::new(RepoMapConfig::default());
        let allow_all: DenyFn = Arc::new(|_: &Path, _| false);
        assert!(matches!(
            mapper.map(
                &RepoMapRequest {
                    root: hg,
                    ..RepoMapRequest::default()
                },
                &allow_all,
            ),
            Err(RepoMapError::SensitivePath)
        ));

        let deny_repo: DenyFn =
            Arc::new(|p: &Path, is_dir: bool| is_dir && p.file_name().is_some_and(|n| n == "repo"));
        assert!(matches!(
            mapper.map(
                &RepoMapRequest {
                    root: repo.clone(),
                    ..RepoMapRequest::default()
                },
                &deny_repo,
            ),
            Err(RepoMapError::SensitivePath)
        ));
        for unc in [r"\\attacker\share\x", "//attacker/share/x", r"/\attacker\x"] {
            assert!(
                matches!(
                    mapper.map(
                        &RepoMapRequest {
                            root: repo.clone(),
                            path: Some(unc.into()),
                            ..RepoMapRequest::default()
                        },
                        &allow_all,
                    ),
                    Err(RepoMapError::OutsideRoot)
                ),
                "UNC path {unc} must be refused lexically"
            );
        }
    }
}

#[cfg(all(test, unix))]
mod race_tests {
    use super::*;

    /// A folder swapped for a link between the walk and the read never leads outside the root,
    /// and nothing read that way is cached (review P1).
    #[test]
    fn a_folder_swapped_for_a_link_after_the_walk_is_not_read_or_cached() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("ws").canonicalize().unwrap_or_else(|_| {
            std::fs::create_dir_all(outer.path().join("ws")).unwrap();
            outer.path().join("ws").canonicalize().unwrap()
        });
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn inside() {}\n").unwrap();
        std::fs::write(root.join("top.rs"), "pub fn top_inside() {}\n").unwrap();
        let outside = outer.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("lib.rs"),
            "pub fn outside_secret_function() {}\n",
        )
        .unwrap();
        std::fs::write(outside.join("top.rs"), "pub fn outside_top_function() {}\n").unwrap();

        let deny: DenyFn = Arc::new(|_: &Path, _| false);
        let (candidates, _) = walk::walk(&root, &root, &deny, &Default::default(), MAX_SCAN_FILES);
        assert_eq!(candidates.len(), 2);
        // The swap: the folder becomes a link to the outside, the file a link to an outside file.
        std::fs::rename(root.join("src"), outer.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("src")).unwrap();
        std::fs::remove_file(root.join("top.rs")).unwrap();
        std::os::unix::fs::symlink(outside.join("top.rs"), root.join("top.rs")).unwrap();

        let indexes: Vec<usize> = (0..candidates.len()).collect();
        let reader = read::Reader::open(&root).unwrap();
        let parsed = parse_all(&reader, &candidates, &indexes, 2);
        assert!(
            parsed.iter().all(|o| matches!(o, Outcome::Skip)),
            "read through a link: {parsed:?}"
        );
        // The map itself never shows or caches the outside definitions.
        let mapper = RepoMapper::new(RepoMapConfig::default());
        let map = mapper
            .map(
                &RepoMapRequest {
                    root: root.clone(),
                    ..RepoMapRequest::default()
                },
                &deny,
            )
            .unwrap();
        assert!(!map.map.contains("outside"), "{}", map.map);
    }
}
