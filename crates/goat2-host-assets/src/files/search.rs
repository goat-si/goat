//! Workspace search (lane P3-F slice 4): file and folder names, and text inside files, for the
//! Files tab and MCP `workspace.search` (P5-M). Ported from GOAT v1
//! `apps/server/src/workspace/WorkspaceSearchIndex.ts` @ 916b5ccc1b2 (limits :48-56, `search`
//! :690-704, `searchContents` :706-793) and `workspaceContentMatchRanges.ts` (UTF-16 match
//! ranges, whole-word post-filter). v1 kept a fff index per workspace; the host walks the workspace
//! per request with the same bounds (25,000 entries, 15 s scan, 250 ms content budget), folder by
//! folder through the Files listing itself (lane P3-F slice 1), so search sees exactly what the tree
//! shows: the same ignore answers (a tracked file is never ignored), links listed only when their
//! target is inside the workspace and outside .git, with the target's kind. fff's fuzzy scoring is not ported: names match when every query word appears in
//! the path in order, best first (name, then path, then scattered letters).
//!
//! Name search through [EntryIndexes] keeps the walked list per workspace, as v1 kept one fff index
//! per workspace in its finder cache (`workspaceSearchFinderCache.ts`: 16 workspaces, 15 idle
//! minutes). v1's index followed the disk through fff's own watcher; here the list is walked again
//! once it is older than [INDEX_FRESH_FOR] or the host wrote a file in that workspace. Content search
//! walks per request: it reads files through the root it holds, so its listing must come from that
//! same root.
//!
//! Every answer stays under [limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES] of serialized entries or
//! matches and says `truncated` past it.
//!
//! All calls touch the disk: run them on a blocking thread.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::project_search::{
    ProjectContentMatch, ProjectContentMatchRange, ProjectEntry, ProjectEntryKind,
    ProjectEntryKindKnown, ProjectSearchContentsInput, ProjectSearchContentsResult,
    ProjectSearchEntriesInput, ProjectSearchEntriesResult,
};
use goat2_contracts::{AgentSurfaceErrorCode, CommandError, WorkspaceEntryKind, limits};

use super::ignore_rules::IgnoreCache;
use super::{list, paths};

/// v1 `WORKSPACE_INDEX_MAX_ENTRIES` (:50): the most entries one search looks at.
pub const INDEX_MAX_ENTRIES: usize = 25_000;
/// GOAT 2: most UTF-16 units of `regexFallbackError` (the regex library's message repeats the pattern).
pub const REGEX_ERROR_MAX_UTF16: usize = 1024;
/// v1 `FINDER_CAPACITY` (workspaceSearchFinderCache.ts:16): most workspaces with a kept index.
pub const INDEX_CACHE_CAPACITY: usize = 16;
/// v1 `FINDER_IDLE_TTL` / `WORKSPACE_INDEX_IDLE_TTL` (workspaceSearchFinderCache.ts:17,
/// WorkspaceSearchIndex.ts:54): a kept index unused this long is dropped.
pub const INDEX_IDLE_TTL: Duration = Duration::from_secs(15 * 60);
/// GOAT 2 (v1's index followed the disk through fff's watcher): a kept index is reused this long,
/// so the searches of one burst of typing walk the workspace once.
pub const INDEX_FRESH_FOR: Duration = Duration::from_secs(2);
/// v1 `WORKSPACE_INDEX_SCAN_TIMEOUT` (:52-53).
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(15);
/// v1 `CONTENT_SEARCH_TIME_BUDGET_MS` (:55).
pub const CONTENT_TIME_BUDGET: Duration = Duration::from_millis(250);
/// v1 `CONTENT_SEARCH_MAX_MATCHES_PER_FILE` (:56).
pub const CONTENT_MAX_MATCHES_PER_FILE: usize = 100;
/// fff's `lineContent` cap (WorkspaceSearchIndex.ts:772 comment): matches past it carry no range.
const LINE_CONTENT_MAX_CHARS: usize = 512;
/// Content search reads at most this much of one file (v1's read cap).
const CONTENT_FILE_MAX_BYTES: u64 = 1024 * 1024;
/// v1 `PROJECT_FAVICON_EXTENSIONS` (packages/shared/src/projectFavicon.ts:6-11 over
/// mediaPreview.ts:22-36): the image kinds `imageOnly` keeps.
const IMAGE_EXTENSIONS: &[&str] = &[
    ".avif", ".bmp", ".gif", ".ico", ".jpeg", ".jpg", ".png", ".svg", ".tif", ".tiff", ".webp",
    ".icns",
];

/// v1 `ProjectEntriesFailure` tags a search can end with (project.ts:381-390).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFailure {
    RootNotFound,
    RootNotDirectory,
    RootStatFailed,
    ScanTimedOut,
    SearchFailed,
    /// The workspace is inside the host's own data folder (outside its managed worktrees).
    OutsideRoot,
}

impl SearchFailure {
    pub fn tag(self) -> &'static str {
        match self {
            Self::RootNotFound => "workspace_root_not_found",
            Self::RootNotDirectory => "workspace_root_not_directory",
            Self::RootStatFailed => "workspace_root_stat_failed",
            Self::ScanTimedOut => "search_index_scan_timed_out",
            Self::SearchFailed => "search_index_search_failed",
            Self::OutsideRoot => "workspace_path_outside_root",
        }
    }

    pub fn to_command_error(self) -> CommandError {
        let (code, message) = match self {
            Self::RootNotFound => (
                AgentSurfaceErrorCode::NotFound,
                "The workspace does not exist.",
            ),
            Self::RootNotDirectory => (
                AgentSurfaceErrorCode::FailedPrecondition,
                "The workspace is not a folder.",
            ),
            Self::RootStatFailed => (
                AgentSurfaceErrorCode::Internal,
                "The workspace could not be read.",
            ),
            Self::ScanTimedOut => (
                AgentSurfaceErrorCode::Timeout,
                "Searching the workspace took too long.",
            ),
            Self::SearchFailed => (AgentSurfaceErrorCode::Internal, "The search failed."),
            Self::OutsideRoot => (
                AgentSurfaceErrorCode::FailedPrecondition,
                "The workspace is inside the host's own data.",
            ),
        };
        CommandError {
            code,
            reason: self.tag().to_owned(),
            message: message.to_owned(),
            retryable: matches!(self, Self::ScanTimedOut),
            details: None,
        }
    }
}

/// The canonical root (normalized like the Files listing), or its v1 failure tag.
fn root_of(cwd: &str) -> Result<PathBuf, SearchFailure> {
    let root = paths::normalize_root(cwd).map_err(|e| match e {
        paths::FilesError::RootNotFound(_) => SearchFailure::RootNotFound,
        paths::FilesError::RootNotDirectory(_) => SearchFailure::RootNotDirectory,
        _ => SearchFailure::RootStatFailed,
    })?;
    std::fs::canonicalize(&root).map_err(|_| SearchFailure::RootStatFailed)
}

/// One walked entry: its `/`-joined path under the root and whether it is a folder.
struct Walked {
    path: String,
    dir: bool,
    absolute: PathBuf,
}

/// Every entry the Files listing shows and git does not ignore, folder by folder in path order, at
/// most [INDEX_MAX_ENTRIES]. The flag says the walk is incomplete: it stopped at that bound, or a
/// folder could not be listed (the answer then says so instead of looking complete).
fn walk(
    cache: &IgnoreCache,
    cwd: &str,
    root: &Path,
    held: Option<&list::HeldRoot>,
    excluded: Option<&Excluded>,
    deadline: Instant,
) -> Result<(Vec<Walked>, bool), SearchFailure> {
    let mut out = Vec::new();
    let mut incomplete = false;
    let mut folders = std::collections::VecDeque::from([String::new()]);
    while let Some(folder) = folders.pop_front() {
        if Instant::now() > deadline {
            return Err(SearchFailure::ScanTimedOut);
        }
        let Ok(listing) = list::list_held(cache, cwd, &folder, held) else {
            incomplete = true;
            continue;
        };
        for entry in listing.entries {
            if entry.ignored == Some(true) {
                continue;
            }
            if out.len() == INDEX_MAX_ENTRIES {
                return Ok((out, true));
            }
            let dir = entry.kind == WorkspaceEntryKind::Directory;
            // The host's data folder is never walked into, under any name (P5-M review); a folder
            // that cannot be resolved is left out and the answer says it may be incomplete.
            if dir && let Some(excluded) = excluded {
                match std::fs::canonicalize(root.join(&entry.path)) {
                    Ok(real) if excluded.is(&real) => continue,
                    Ok(_) => {}
                    Err(_) => {
                        incomplete = true;
                        continue;
                    }
                }
            }
            if dir {
                folders.push_back(entry.path.clone());
            }
            out.push(Walked {
                absolute: root.join(&entry.path),
                path: entry.path,
                dir,
            });
        }
    }
    Ok((out, incomplete))
}

/// A glob word (v1 fff reads `*`, `?` and `{a,b}` as a glob, WorkspaceSearchIndex.ts:693-702): matched
/// against the whole path when it has a `/`, else against the name. `**` crosses folders, and `**/`
/// also matches no folder at all, so `**/*.rs` finds `main.rs` at the root.
fn glob_word(word: &str) -> Option<regex::Regex> {
    if !word.contains(['*', '?', '{']) {
        return None;
    }
    let mut out = String::from("^");
    let mut chars = word.chars().peekable();
    let mut braces = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                    out.push_str("(?:.*/)?");
                } else {
                    out.push_str(".*");
                }
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '{' => {
                braces += 1;
                out.push_str("(?:");
            }
            '}' if braces > 0 => {
                braces -= 1;
                out.push(')');
            }
            ',' if braces > 0 => out.push('|'),
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    if braces > 0 {
        return None;
    }
    out.push('$');
    regex::RegexBuilder::new(&out)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .ok()
}

/// One query word, a glob compiled once per query (review on 2a5a534cc).
enum Word {
    Glob {
        pattern: regex::Regex,
        whole_path: bool,
    },
    Plain(String),
}

fn words_of(query: &str) -> Vec<Word> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(|word| match glob_word(word) {
            Some(pattern) => Word::Glob {
                pattern,
                whole_path: word.contains('/'),
            },
            None => Word::Plain(word.to_owned()),
        })
        .collect()
}

/// How well `path` matches `words` (lower is better), or `None` when a word is missing: a word in
/// the file name beats one elsewhere in the path, which beats its letters scattered in order; a glob
/// word must match.
fn name_score(path: &str, words: &[Word]) -> Option<(u32, usize)> {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let mut score = 0;
    for word in words {
        let word = match word {
            Word::Glob {
                pattern,
                whole_path,
            } => {
                if !pattern.is_match(if *whole_path { &lower } else { name }) {
                    return None;
                }
                score += 1;
                continue;
            }
            Word::Plain(word) => word,
        };
        score += if name.starts_with(word.as_str()) {
            0
        } else if name.contains(word.as_str()) {
            1
        } else if lower.contains(word.as_str()) {
            2
        } else {
            let mut letters = lower.chars();
            if !word.chars().all(|c| letters.any(|l| l == c)) {
                return None;
            }
            3
        };
    }
    Some((score, path.len()))
}

/// v1 `search` (:690-704): names (and folders) matching the query, best first.
/// The host's data folder a search leaves out: its canonical path, and on Unix its identity (device and
/// inode), so a case- or normalization-insensitive volume cannot reach it under another spelling
/// (review on 9facea0f3, as read_anchored).
pub(crate) struct Excluded {
    path: PathBuf,
    id: Option<(u64, u64)>,
}

#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}
#[cfg(not(unix))]
fn identity(_: &Path) -> Option<(u64, u64)> {
    // Windows canonical paths carry the names' real case, so the path compare suffices there.
    None
}

impl Excluded {
    /// `folder` (resolved) is the data folder or inside it, by path or by identity.
    fn is(&self, folder: &Path) -> bool {
        folder.starts_with(&self.path) || (self.id.is_some() && identity(folder) == self.id)
    }

    /// `real` (resolved, under `root`) lies inside the data folder: by path, or a folder between the root
    /// and it is the data folder.
    fn holds(&self, root: &Path, real: &Path) -> bool {
        real.starts_with(&self.path)
            || (self.id.is_some()
                && real
                    .ancestors()
                    .take_while(|a| *a != root && a.starts_with(root))
                    .any(|a| identity(a) == self.id))
    }
}

/// The host's data folder to leave out of a search of `root` (canonical), as reads leave it out
/// (P5-M review): a configured folder that cannot be resolved fails the search, and a root inside it
/// is refused unless the root is inside one of its managed worktrees, which a walk down never leaves.
/// Inside is decided by path and by identity of the root's folders.
fn excluded_dir(internal: Option<&Path>, root: &Path) -> Result<Option<Excluded>, SearchFailure> {
    let Some(internal) = internal else {
        return Ok(None);
    };
    let path = std::fs::canonicalize(internal).map_err(|_| SearchFailure::SearchFailed)?;
    let excluded = Excluded {
        id: identity(&path),
        path,
    };
    let worktrees = excluded.path.join(super::file_io::MANAGED_WORKTREES);
    let worktrees_id = identity(&worktrees);
    let in_data = root.starts_with(&excluded.path)
        || (excluded.id.is_some() && root.ancestors().any(|a| identity(a) == excluded.id));
    if !in_data {
        return Ok(Some(excluded));
    }
    // Inside a managed worktree the walk never reaches the rest of the data folder (no "..", links
    // out of the workspace are not listed), and every file there is under the data folder by path.
    let in_worktrees = root.starts_with(&worktrees)
        || (worktrees_id.is_some() && root.ancestors().any(|a| identity(a) == worktrees_id));
    if in_worktrees {
        return Ok(None);
    }
    Err(SearchFailure::OutsideRoot)
}

pub fn search_entries(
    cache: &IgnoreCache,
    input: &ProjectSearchEntriesInput,
) -> Result<ProjectSearchEntriesResult, SearchFailure> {
    search_entries_excluding(cache, input, None)
}

/// [search_entries] leaving out `internal`, the host's data folder (see [excluded_dir]).
pub fn search_entries_excluding(
    cache: &IgnoreCache,
    input: &ProjectSearchEntriesInput,
    internal: Option<&Path>,
) -> Result<ProjectSearchEntriesResult, SearchFailure> {
    let root = root_of(input.cwd.as_str())?;
    let excluded = excluded_dir(internal, &root)?;
    let (walked, walk_truncated) = walk(
        cache,
        input.cwd.as_str(),
        &root,
        None,
        excluded.as_ref(),
        Instant::now() + SCAN_TIMEOUT,
    )?;
    Ok(rank_entries(&walked, walk_truncated, input))
}

/// [search_entries_excluding] over the workspace's kept index ([EntryIndexes]), walked again only
/// when it is stale (the client frame `workspace_search_entries`).
pub fn search_entries_indexed(
    cache: &IgnoreCache,
    indexes: &EntryIndexes,
    input: &ProjectSearchEntriesInput,
    internal: Option<&Path>,
) -> Result<ProjectSearchEntriesResult, SearchFailure> {
    let root = root_of(input.cwd.as_str())?;
    let excluded = excluded_dir(internal, &root)?;
    let (walked, walk_truncated) = indexes.get(&root, internal, || {
        walk(
            cache,
            input.cwd.as_str(),
            &root,
            None,
            excluded.as_ref(),
            Instant::now() + SCAN_TIMEOUT,
        )
    })?;
    Ok(rank_entries(&walked, walk_truncated, input))
}

/// The walked entries matching `input`, best first, at most `limit` and
/// [limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES] of serialized entries.
fn rank_entries(
    walked: &[Walked],
    walk_truncated: bool,
    input: &ProjectSearchEntriesInput,
) -> ProjectSearchEntriesResult {
    let candidates: Vec<&Walked> = walked
        .iter()
        .filter(|w| match input.kind {
            Some(ProjectEntryKindKnown::File) => !w.dir,
            Some(ProjectEntryKindKnown::Directory) => w.dir,
            None => true,
        })
        .filter(|w| {
            !input.image_only.unwrap_or(false) || {
                let lower = w.path.to_lowercase();
                !w.dir && IMAGE_EXTENSIONS.iter().any(|e| lower.ends_with(e))
            }
        })
        .collect();
    let matching = |query: &str| -> Vec<((u32, usize), &Walked)> {
        let words = words_of(query);
        candidates
            .iter()
            .filter_map(|w| name_score(&w.path, &words).map(|score| (score, *w)))
            .collect()
    };
    // v1 drops "[" (fff reads it as a glob with no escape); fuzzy matching still finds "[id]".
    // "{" is dropped only when the query finds nothing as a glob (v1 :694-701), so "*.{ts,tsx}"
    // keeps working and "a{b}" still finds its literal name.
    let query = input.query.replace('[', "");
    let mut matched = matching(&query);
    if matched.is_empty() && query.contains('{') {
        matched = matching(&query.replace('{', ""));
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
    let limit = input.limit as usize;
    let mut truncated = walk_truncated || matched.len() > limit;
    let mut budget = Budget::default();
    let mut entries = Vec::new();
    for (_, w) in matched.into_iter().take(limit) {
        let Ok(path) = goat2_contracts::ProjectText::parse(&w.path) else {
            continue;
        };
        let entry = ProjectEntry {
            path,
            kind: if w.dir {
                ProjectEntryKind::Directory
            } else {
                ProjectEntryKind::File
            },
            ignored: None,
        };
        if !budget.take(&entry) {
            truncated = true;
            break;
        }
        entries.push(entry);
    }
    ProjectSearchEntriesResult { entries, truncated }
}

/// Serialized bytes of one answer's entries or matches, at most
/// [limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES].
#[derive(Default)]
pub(crate) struct Budget(usize);

impl Budget {
    /// Counts `item` (plus its separator) and says whether it still fits.
    pub(crate) fn take(&mut self, item: &impl serde::Serialize) -> bool {
        let size = serde_json::to_vec(item).map_or(usize::MAX, |v| v.len()) + 1;
        match self.0.checked_add(size) {
            Some(total) if total <= limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES => {
                self.0 = total;
                true
            }
            _ => false,
        }
    }
}

/// Kept name indexes, one per workspace (v1's finder cache, see the module docs). The map's lock is
/// held only to find a slot; a walk holds just its own workspace's slot, so a slow workspace never
/// stalls searches of another, and searches of one workspace during its walk wait for that walk
/// instead of walking again.
pub struct EntryIndexes {
    slots: std::sync::Mutex<std::collections::HashMap<IndexKey, (std::sync::Arc<Slot>, Instant)>>,
    fresh_for: Duration,
}

impl Default for EntryIndexes {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            fresh_for: INDEX_FRESH_FOR,
        }
    }
}

/// A workspace's canonical root and the data folder left out of it.
type IndexKey = (PathBuf, Option<PathBuf>);

#[derive(Default)]
struct Slot {
    index: std::sync::Mutex<Option<Kept>>,
    /// Set by a write in the workspace: the next search walks again.
    stale: std::sync::atomic::AtomicBool,
}

struct Kept {
    walked: std::sync::Arc<Vec<Walked>>,
    truncated: bool,
    built: Instant,
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl EntryIndexes {
    /// The kept walk of `root`, or a new one from `walk` when there is none, it is older than
    /// [INDEX_FRESH_FOR], or a write marked it stale. A failed walk keeps nothing.
    fn get(
        &self,
        root: &Path,
        internal: Option<&Path>,
        walk: impl FnOnce() -> Result<(Vec<Walked>, bool), SearchFailure>,
    ) -> Result<(std::sync::Arc<Vec<Walked>>, bool), SearchFailure> {
        let slot = self.slot((root.to_path_buf(), internal.map(Path::to_path_buf)));
        let mut kept = lock(&slot.index);
        let stale = slot.stale.swap(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(k) = kept.as_ref()
            && !stale
            && k.built.elapsed() < self.fresh_for
        {
            return Ok((k.walked.clone(), k.truncated));
        }
        *kept = None;
        let (walked, truncated) = walk()?;
        let walked = std::sync::Arc::new(walked);
        *kept = Some(Kept {
            walked: walked.clone(),
            truncated,
            built: Instant::now(),
        });
        Ok((walked, truncated))
    }

    /// The slot for `key`, made when missing: idle slots go first, then the least recently used
    /// one when [INDEX_CACHE_CAPACITY] is reached.
    fn slot(&self, key: IndexKey) -> std::sync::Arc<Slot> {
        let now = Instant::now();
        let mut slots = lock(&self.slots);
        slots.retain(|_, (_, used)| now.duration_since(*used) < INDEX_IDLE_TTL);
        if !slots.contains_key(&key)
            && slots.len() >= INDEX_CACHE_CAPACITY
            && let Some(oldest) = slots
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
        {
            slots.remove(&oldest);
        }
        let (slot, used) = slots
            .entry(key)
            .or_insert_with(|| (std::sync::Arc::default(), now));
        *used = now;
        slot.clone()
    }

    /// The host wrote a file under `root` (canonical): every kept index that may list it walks
    /// again on its next search (v1 refreshed its index after its own writes,
    /// WorkspaceEntries.ts:203-238).
    pub fn written(&self, root: &Path) {
        for ((kept_root, _), (slot, _)) in lock(&self.slots).iter() {
            if root.starts_with(kept_root) || kept_root.starts_with(root) {
                slot.stale.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    /// Kept indexes reused for `fresh_for` (tests, so a loaded machine cannot cross the window).
    #[cfg(test)]
    pub fn with_fresh_for(fresh_for: Duration) -> Self {
        Self {
            slots: Default::default(),
            fresh_for,
        }
    }

    /// Workspaces with a kept slot (tests).
    #[cfg(test)]
    pub fn kept(&self) -> usize {
        lock(&self.slots).len()
    }
}

/// The pattern for a content search (v1 `buildContentSearchQuery` :248-258 and the whole-word
/// prefilter :731-734): a literal is escaped; without `caseSensitive` it matches any case. An
/// invalid regular expression is searched literally and its error reported (v1
/// `regexFallbackError`, :757-762).
fn content_pattern(
    input: &ProjectSearchContentsInput,
) -> Result<(regex::Regex, Option<String>), SearchFailure> {
    let build = |source: &str| {
        regex::RegexBuilder::new(source)
            .case_insensitive(!input.case_sensitive)
            .size_limit(1 << 20)
            .build()
    };
    let literal = || build(&regex::escape(&input.query)).map_err(|_| SearchFailure::SearchFailed);
    if !input.use_regex {
        return Ok((literal()?, None));
    }
    match build(&input.query) {
        Ok(pattern) => Ok((pattern, None)),
        Err(e) => Ok((
            literal()?,
            Some(cap_utf16(&e.to_string(), REGEX_ERROR_MAX_UTF16)),
        )),
    }
}

/// v1 `WORD_CHARACTER` (workspaceContentMatchRanges.ts:1): a Unicode letter, mark or number, or `_`.
fn is_word(c: Option<char>) -> bool {
    static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let word = WORD.get_or_init(|| regex::Regex::new(r"^[\p{L}\p{M}\p{N}_]$").expect("word class"));
    c.is_some_and(|c| word.is_match(c.encode_utf8(&mut [0; 4])))
}

/// v1 `isWholeWordRange` (workspaceContentMatchRanges.ts:31-48) on byte offsets of `line`.
fn is_whole_word(line: &str, start: usize, end: usize) -> bool {
    if end <= start {
        return false;
    }
    let before = line[..start].chars().next_back();
    let first = line[start..].chars().next();
    let last = line[..end].chars().next_back();
    let after = line[end..].chars().next();
    let left = start == 0 || !is_word(before) || !is_word(first);
    let right = end >= line.len() || !is_word(after) || !is_word(last);
    left && right
}

/// `text` cut to at most `max` UTF-16 units, at a character boundary.
fn cap_utf16(text: &str, max: usize) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}

fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

/// v1 `searchContents` (:706-793): lines matching the query, at most `limit`, within the time
/// budget; ranges are UTF-16 offsets in `lineContent` (v1 `mapContentMatchRanges`).
pub fn search_contents(
    cache: &IgnoreCache,
    input: &ProjectSearchContentsInput,
) -> Result<ProjectSearchContentsResult, SearchFailure> {
    search_contents_excluding(cache, input, None)
}

/// [search_contents] leaving out `internal`, the host's data folder (see [excluded_dir]): never
/// walked into, and no file whose real path is inside it is read.
pub fn search_contents_excluding(
    cache: &IgnoreCache,
    input: &ProjectSearchContentsInput,
    internal: Option<&Path>,
) -> Result<ProjectSearchContentsResult, SearchFailure> {
    let started = Instant::now();
    // The root held once for the whole search, before anything else touches it (reviews on
    // 0b8e879b3, 4bce109aa, a33658bed and c3bc2a110): the named path is opened first, it and the
    // resolved path walked from `/` without links must be the same folder, every read goes to that
    // folder, and the walk must still have listed it. A failed hold is then told apart (missing,
    // not a folder) for its v1 tag.
    #[cfg(unix)]
    let (root, held) = {
        let named = paths::lexical_root(input.cwd.as_str()).ok_or(SearchFailure::RootStatFailed)?;
        match super::anchored::hold_root(&named) {
            Ok(held) => held,
            Err(_) => {
                root_of(input.cwd.as_str())?;
                return Err(SearchFailure::RootStatFailed);
            }
        }
    };
    #[cfg(not(unix))]
    let (root, held) = (root_of(input.cwd.as_str())?, ());
    // The walk lists every folder through the same held root the reads use (P5-M review follow-up).
    #[cfg(unix)]
    let held: list::HeldRoot = (root.clone(), held);
    let excluded = excluded_dir(internal, &root)?;
    let (walked, walk_truncated) = walk(
        cache,
        input.cwd.as_str(),
        &root,
        Some(&held),
        excluded.as_ref(),
        started + SCAN_TIMEOUT,
    )?;
    #[cfg(unix)]
    let held = held.1;
    #[cfg(unix)]
    if !super::anchored::open_root(&root)
        .and_then(|now| super::anchored::same_folder(&now, &held))
        .unwrap_or(false)
    {
        return Err(SearchFailure::RootStatFailed);
    }
    let (pattern, regex_fallback_error) = content_pattern(input)?;
    let deadline = Instant::now() + CONTENT_TIME_BUDGET;
    let limit = input.limit as usize;
    let mut matches = Vec::new();
    let mut budget = Budget::default();
    let mut stopped_early = walk_truncated;
    'files: for file in walked.iter().filter(|w| !w.dir) {
        if Instant::now() > deadline {
            stopped_early = true;
            break;
        }
        let text = match read_text(&root, &held, excluded.as_ref(), &file.absolute) {
            Ok(Some((text, cut))) => {
                // Bytes past the read cap were not searched (review on 2a5a534cc).
                stopped_early |= cut;
                text
            }
            Ok(None) => continue,
            // A file that could not be read or vanished since the walk: the answer says it may be
            // incomplete.
            Err(()) => {
                stopped_early = true;
                continue;
            }
        };
        let mut in_file = 0;
        for (index, line) in text.lines().enumerate() {
            // The budget holds inside a file too (review on 486e0179c).
            if Instant::now() > deadline {
                stopped_early = true;
                break 'files;
            }
            let shown_end = line
                .char_indices()
                .nth(LINE_CONTENT_MAX_CHARS)
                .map_or(line.len(), |(i, _)| i);
            let shown = &line[..shown_end];
            let ranges: Vec<ProjectContentMatchRange> = pattern
                .find_iter(line)
                .filter(|m| m.end() <= shown_end && m.end() > m.start())
                .filter(|m| !input.whole_word || is_whole_word(line, m.start(), m.end()))
                .map(|m| ProjectContentMatchRange {
                    start: utf16_len(&line[..m.start()]),
                    end: utf16_len(&line[..m.end()]),
                })
                .collect();
            // Past the shown part a hit has no range; whole words cannot be checked there (v1 :772).
            let hit = !ranges.is_empty() || (!input.whole_word && pattern.is_match(line));
            if !hit {
                continue;
            }
            // A hit past the per-file cap is left out, and the answer says so (review on 2a5a534cc).
            if in_file == CONTENT_MAX_MATCHES_PER_FILE {
                stopped_early = true;
                break;
            }
            let Ok(path) = goat2_contracts::ProjectText::parse(&file.path) else {
                continue;
            };
            let found = ProjectContentMatch {
                path,
                line_number: index as u64 + 1,
                line_content: shown.to_owned(),
                match_ranges: ranges,
            };
            if !budget.take(&found) {
                stopped_early = true;
                break 'files;
            }
            matches.push(found);
            in_file += 1;
            if matches.len() > limit {
                break 'files;
            }
        }
    }
    let truncated = stopped_early || matches.len() > limit;
    matches.truncate(limit);
    Ok(ProjectSearchContentsResult {
        matches,
        truncated,
        regex_fallback_error,
    })
}

/// A file's text for searching: the first [CONTENT_FILE_MAX_BYTES], skipped when binary (a NUL),
/// decoded lossily like a read of an unsupported encoding.
/// The listing already dropped links that leave the workspace; the file is resolved again here, at
/// read time, and read only when it is inside the workspace and outside `.git` (a link swapped in
/// since the listing cannot point the read elsewhere). On Unix the resolved path is then opened from
/// the root's descriptor one name at a time without following links ([super::anchored]), so an
/// ancestor swapped for a link after the check fails the open instead of reading outside (review on
/// 2a5a534cc). Other platforms open the resolved path and check it is still the opened file.
/// `Ok(None)`: not a regular file, or binary. `Err`: it could not be read, or vanished since the
/// walk (the answer then says it may be incomplete). The flag is set when the file is longer than
/// what was read, so a match past the cap may be missing.
fn read_text(
    root: &Path,
    #[cfg(unix)] held: &std::os::fd::OwnedFd,
    #[cfg(not(unix))] _held: &(),
    excluded: Option<&Excluded>,
    path: &Path,
) -> Result<Option<(String, bool)>, ()> {
    use std::io::Read;
    let real = std::fs::canonicalize(path).map_err(|_| ())?;
    // A link into the host's data folder is never read through. A file reached without a link sits
    // in folders the walk already checked; one reached through a link has its folders checked here.
    if let Some(excluded) = excluded
        && real != path
        && excluded.holds(root, &real)
    {
        return Ok(None);
    }
    let Some(relative) = real.strip_prefix(root).ok().map(Path::to_path_buf) else {
        return Ok(None);
    };
    if relative.as_os_str().is_empty() || relative.components().any(|c| c.as_os_str() == ".git") {
        return Ok(None);
    }
    #[cfg(unix)]
    let file = super::anchored::open_file_in(held, &relative).map_err(|_| ())?;
    #[cfg(not(unix))]
    let file = std::fs::File::open(&real).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() {
        return Ok(None);
    }
    #[cfg(not(unix))]
    if !same_file(&opened, &real) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(CONTENT_FILE_MAX_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.contains(&0) {
        return Ok(None);
    }
    let cut = opened.len() > bytes.len() as u64;
    Ok(Some((String::from_utf8_lossy(&bytes).into_owned(), cut)))
}

/// The opened file is still the one at its canonical path (nothing swapped in between).
#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, real: &Path) -> bool {
    std::fs::symlink_metadata(real).is_ok_and(|now| now.is_file())
}

#[cfg(test)]
mod pattern_limit_tests {
    use super::*;

    #[test]
    fn oversized_literal_returns_search_failure() {
        let root = tempfile::tempdir().unwrap();
        let mut input: ProjectSearchContentsInput = serde_json::from_value(serde_json::json!({
            "cwd": root.path().to_str().unwrap(),
            "query": "a",
            "limit": 1,
            "caseSensitive": false,
            "wholeWord": false,
            "useRegex": false
        }))
        .unwrap();
        input.query = "a".repeat(1_100_000);
        assert!(matches!(
            search_contents(&IgnoreCache::default(), &input),
            Err(SearchFailure::SearchFailed)
        ));
    }
}
