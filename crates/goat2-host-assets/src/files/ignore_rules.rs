//! Which listed entries git ignores, without running git.
//!
//! GOAT v1 asked `git check-ignore -z --stdin` in chunks of 1,000 paths for every folder listing
//! (`apps/server/src/workspace/WorkspaceEntries.ts:563-626` @ 916b5ccc1b2). PRD `part3/files.md` 4 has
//! the host read the ignore files itself (the `ignore` crate, ripgrep's gitignore matcher) so a
//! listing spawns no process. To give the same answers as `check-ignore` this module follows git's
//! rules: per-folder `.gitignore` files (deepest decides first, last match within a file wins),
//! then `$GIT_COMMON_DIR/info/exclude`, then `core.excludesFile` (settings asked of git, cached 10 s);
//! braces are literal (git's wildmatch has none); a symlinked `.gitignore` is not followed; a path under an ignored folder is
//! ignored; a path the index tracks (or a folder holding tracked paths) is never reported, as
//! `check-ignore` without `--no-index` does; a submodule is classified by its own repository (v1
//! switched `gitRoot` when git answered 128, :585-590); nothing is labelled beyond a symbolic link
//! (git refuses, v1 :555-556). Where the index cannot be read exactly (split or sparse indexes) the
//! listing asks git with v1's own call ([git_check_ignore]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use goat2_engine_api::spawn_guard::ProcessTree;
use goat2_host_kit::coalesce::BlockingCoalescer;
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// Ignore files and indexes kept between listings; each is re-read when its size or mtime moves.
const CACHE_MAX: usize = 4096;

#[derive(Clone, PartialEq, Eq)]
struct Stamp(Option<SystemTime>, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp(meta.modified().ok(), meta.len()))
}

/// A repository's working folder, git dir and settings.
#[derive(Debug, Clone)]
pub(crate) struct Repo {
    /// Canonical working folder.
    pub workdir: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub ignore_case: bool,
    pub hash_len: usize,
    /// The repository's own `core.excludesFile` (overrides the user's).
    pub excludes_file: Option<PathBuf>,
}

/// `.git` is a folder, or a file `gitdir: <path>` (linked worktrees, submodules).
fn git_dir_of(workdir: &Path) -> Option<PathBuf> {
    let dot = workdir.join(".git");
    // Git follows a .git that is a symbolic link (to a folder, or to a "gitdir:" file).
    let meta = std::fs::metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    if !meta.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    let path = Path::new(target);
    let dir = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workdir.join(path)
    };
    dir.is_dir().then_some(dir)
}

/// Bytes a git child may print before it is stopped (v1 VcsProcess `maxOutputBytes` 16 MiB).
pub(super) const GIT_OUTPUT_MAX: usize = 16 * 1024 * 1024;
/// How long a git child may run (v1 `timeoutMs: 10_000`).
const GIT_TIMEOUT: Duration = Duration::from_secs(10);

thread_local! {
    /// When all git reads of the work on this thread must be over ([with_git_deadline]).
    static GIT_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Runs `work` (blocking, on this thread) with one limit over all its git reads: each still has
/// its own, and none runs past `limit` from now.
pub(super) fn with_git_deadline<T>(limit: Duration, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            GIT_DEADLINE.set(self.0);
        }
    }
    let _restore = Restore(GIT_DEADLINE.replace(Some(Instant::now() + limit)));
    work()
}

/// One git read's limit under `workdir`: longer when every file is read across the WSL bridge.
fn git_timeout(workdir: Option<&Path>) -> Duration {
    if workdir.is_some_and(goat2_host_kit::wsl::slow_git_path) {
        goat2_host_kit::wsl::CROSS_MOUNT_GIT_TIMEOUT
    } else {
        GIT_TIMEOUT
    }
}

/// Why a git read gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadFailure {
    /// It ran past its limit and was stopped.
    TimedOut,
    /// It could not run, printed too much or was ended by a signal.
    Failed,
}

/// Shared by metadata queries, check-ignore and the isolated status read. Never inherit
/// another repository, injected command-line config or an external diff from the host.
pub(super) fn read_command(workdir: &Path) -> std::process::Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut command = std::process::Command::new("git");
    command.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_EXTERNAL_DIFF",
    ] {
        command.env_remove(name);
    }
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    command
        .current_dir(workdir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-pager", "--no-optional-locks"])
        .args(["-c", "core.fsmonitor=false", "-c", hooks])
        // Never a repository laid out in the folder itself, which a sandboxed program can make.
        .args(["-c", "safe.bareRepository=explicit"])
        .args(["-c", "core.sshCommand=", "-c", "protocol.ext.allow=never"])
        .args(["-c", "core.pager=cat", "-c", "diff.external="]);
    command
}

pub(super) fn run_git(
    workdir: &Path,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> Option<(i32, Vec<u8>)> {
    run_read(read_command(workdir).args(args), stdin)
}

/// Bound all reads to [git_timeout] and 16 MiB. No retry with a less restrictive command.
pub(super) fn run_read(
    command: &mut std::process::Command,
    stdin: Option<Vec<u8>>,
) -> Option<(i32, Vec<u8>)> {
    let limit = git_timeout(command.get_current_dir());
    run_read_within(command, stdin, limit).ok()
}

/// [run_read] with its own limit, telling a read that ran out of time from one that failed.
pub(super) fn run_read_within(
    command: &mut std::process::Command,
    stdin: Option<Vec<u8>>,
    limit: Duration,
) -> Result<(i32, Vec<u8>), ReadFailure> {
    let limit = GIT_DEADLINE.get().map_or(limit, |end| {
        limit.min(end.saturating_duration_since(Instant::now()))
    });
    if limit.is_zero() {
        return Err(ReadFailure::TimedOut);
    }
    let failed = || ReadFailure::Failed;
    use std::process::Stdio;
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(test)]
    super::git_probe::starting(command);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard); the stdin
    // writer and the reads run outside it.
    let (child, tree) = ProcessTree::spawn_std(command, |command| {
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
    })
    .map_err(|_| failed())?;
    finish_read(child, &tree, stdin, limit)
}

/// Feeds and reads a started git, and stops it at `limit`. Whatever git started ends with it: a
/// read leaves nothing running on purpose, and a process holding the output would hold the reader.
pub(super) fn finish_read(
    mut child: std::process::Child,
    tree: &ProcessTree,
    stdin: Option<Vec<u8>>,
    limit: Duration,
) -> Result<(i32, Vec<u8>), ReadFailure> {
    use std::io::{Read, Write};
    let failed = || ReadFailure::Failed;
    let writer = match (stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        })),
        _ => None,
    };
    let mut stdout = child.stdout.take().ok_or_else(failed)?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break Some(out),
                Ok(n) if out.len() + n > GIT_OUTPUT_MAX => break None,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
    });
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit && !reader.is_finished() => {
                std::thread::sleep(Duration::from_millis(2))
            }
            Ok(None) if reader.is_finished() => {
                // Output closed (or over the cap): give the process a moment to exit, then stop it.
                std::thread::sleep(Duration::from_millis(2));
                if started.elapsed() >= limit {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
            other => {
                timed_out = other.is_ok();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    tree.close();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let out = reader.join().ok().flatten();
    if timed_out {
        return Err(ReadFailure::TimedOut);
    }
    let code = status.and_then(|status| status.code());
    code.zip(out).ok_or_else(failed)
}

/// The repository settings this module needs, asked of git itself so includes, `GIT_CONFIG_GLOBAL`,
/// `extensions.worktreeConfig` and every other config rule apply exactly as for `check-ignore`.
#[derive(Debug, Clone)]
pub(super) struct Settings {
    ignore_case: bool,
    hash_len: usize,
    excludes_file: Option<PathBuf>,
}

/// How long a repository's settings are trusted before git is asked again.
const SETTINGS_TTL: Duration = Duration::from_secs(10);

/// [SETTINGS_TTL], unless a test set another time for `folder`.
fn kept_for(folder: &Path) -> Duration {
    #[cfg(test)]
    if let Some(lifetime) = super::git_probe::lifetime(folder) {
        return lifetime;
    }
    let _ = folder;
    SETTINGS_TTL
}

fn home() -> Option<PathBuf> {
    goat2_engine_api::home::home_dir()
}

fn query_settings(workdir: &Path) -> Option<Settings> {
    let text = |args: &[&str]| -> Option<Option<String>> {
        let (code, out) = run_git(workdir, args, None)?;
        match code {
            0 => Some(Some(
                String::from_utf8_lossy(&out)
                    .trim_end_matches(['\0', '\n'])
                    .to_owned(),
            )),
            1 => Some(None),
            _ => None,
        }
    };
    let ignore_case = text(&["config", "-z", "--type=bool", "--get", "core.ignorecase"])?
        .as_deref()
        == Some("true");
    let excludes_file = match text(&["config", "-z", "--type=path", "--get", "core.excludesfile"])?
    {
        // Set to nothing: git reads no excludes file at all.
        Some(path) if path.is_empty() => None,
        Some(path) => {
            let path = PathBuf::from(path);
            Some(if path.is_absolute() {
                path
            } else {
                workdir.join(path)
            })
        }
        // Unset: git's default, $XDG_CONFIG_HOME/git/ignore, else ~/.config/git/ignore.
        None => std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".config")))
            .map(|x| x.join("git").join("ignore")),
    };
    let sha256 = text(&["rev-parse", "--show-object-format"])
        .flatten()
        .as_deref()
        == Some("sha256");
    Some(Settings {
        ignore_case,
        hash_len: if sha256 { 32 } else { 20 },
        excludes_file,
    })
}

/// Stamps of the config files git reads by default; a change in any asks git again at once.
fn config_stamps(workdir: &Path) -> Vec<Option<Stamp>> {
    let mut files = Vec::new();
    if let Some(git_dir) = git_dir_of(workdir) {
        let common = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|t| {
                let p = PathBuf::from(t.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            })
            .unwrap_or_else(|| git_dir.clone());
        files.push(common.join("config"));
        files.push(git_dir.join("config.worktree"));
    }
    if let Some(global) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        files.push(PathBuf::from(global));
    }
    if let Some(home) = home() {
        files.push(home.join(".gitconfig"));
        files.push(home.join(".config").join("git").join("config"));
    }
    files.iter().map(|f| stamp(f)).collect()
}

type CachedSettings = (Instant, Vec<Option<Stamp>>, Option<Settings>);

/// Listings that find nothing cached for a repository or a folder share one question to git.
pub(super) static SETTINGS_READS: LazyLock<BlockingCoalescer<PathBuf, Option<Settings>>> =
    LazyLock::new(Default::default);
pub(super) static TOP_READS: LazyLock<BlockingCoalescer<PathBuf, Option<PathBuf>>> =
    LazyLock::new(Default::default);

static SETTINGS: LazyLock<Mutex<HashMap<PathBuf, CachedSettings>>> =
    LazyLock::new(Default::default);

/// The settings kept for `workdir`, while they are fresh and its config files are unchanged.
fn kept_settings(workdir: &Path, stamps: &[Option<Stamp>]) -> Option<Option<Settings>> {
    let kept = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let (at, seen, settings) = kept.get(workdir)?;
    (at.elapsed() < kept_for(workdir) && seen == stamps).then(|| settings.clone())
}

fn settings(workdir: &Path) -> Option<Settings> {
    if let Some(kept) = kept_settings(workdir, &config_stamps(workdir)) {
        return kept;
    }
    // The listing before this one in the queue may have asked git already.
    SETTINGS_READS.run_blocking(workdir.to_path_buf(), || {
        let stamps = config_stamps(workdir);
        kept_settings(workdir, &stamps).unwrap_or_else(|| ask_settings(workdir, stamps))
    })
}

fn ask_settings(workdir: &Path, stamps: Vec<Option<Stamp>>) -> Option<Settings> {
    let fresh = query_settings(workdir);
    let mut map = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 256 {
        map.clear();
    }
    map.insert(
        workdir.to_path_buf(),
        (Instant::now(), stamps, fresh.clone()),
    );
    fresh
}

impl Repo {
    /// `None` when there is no repository here or git cannot answer for it (v1: no labels without git).
    pub(crate) fn open(workdir: &Path) -> Option<Self> {
        let git_dir = git_dir_of(workdir)?;
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|t| {
                let p = PathBuf::from(t.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            })
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| git_dir.clone());
        let settings = settings(workdir)?;
        Some(Self {
            workdir: workdir.to_path_buf(),
            git_dir,
            common_dir,
            ignore_case: settings.ignore_case,
            hash_len: settings.hash_len,
            excludes_file: settings.excludes_file,
        })
    }

    /// Git's own discovery (`rev-parse --show-toplevel` from `start`), so `GIT_CEILING_DIRECTORIES`,
    /// filesystem boundaries and safe.directory decide exactly as for `check-ignore`.
    /// Cached per folder for 10 s; `None` without a repository or without git (v1: no labels).
    pub(crate) fn discover(start: &Path) -> Option<Self> {
        let top = kept_top(start).unwrap_or_else(|| {
            TOP_READS.run_blocking(start.to_path_buf(), || {
                kept_top(start).unwrap_or_else(|| ask_top(start))
            })
        });
        Self::open(&top?)
    }
}

type CachedTop = (Instant, Option<PathBuf>);
static TOPS: LazyLock<Mutex<HashMap<PathBuf, CachedTop>>> = LazyLock::new(Default::default);

/// The top folder kept for `start` while it is fresh (`Some(None)`: no repository).
fn kept_top(start: &Path) -> Option<Option<PathBuf>> {
    let kept = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    let (at, top) = kept.get(start)?;
    (at.elapsed() < kept_for(start)).then(|| top.clone())
}

fn ask_top(start: &Path) -> Option<PathBuf> {
    let top = run_git(start, &["rev-parse", "--show-toplevel"], None)
        .filter(|(code, _)| *code == 0)
        .map(|(_, out)| {
            String::from_utf8_lossy(&out)
                .trim_end_matches(['\n', '\r'])
                .to_owned()
        })
        .filter(|top| !top.is_empty())
        .and_then(|top| std::fs::canonicalize(top).ok());
    let mut map = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 256 {
        map.clear();
    }
    map.insert(start.to_path_buf(), (Instant::now(), top.clone()));
    top
}

/// The paths of a git index (`DIRC` versions 2-4), sorted as git stores them.
#[derive(Debug, Default)]
pub(crate) struct Index {
    paths: Vec<Vec<u8>>,
    gitlinks: std::collections::HashSet<Vec<u8>>,
}

impl Index {
    /// `None` for a format this reader cannot answer exactly from (an unknown version, a split index whose
    /// entries live in a shared file, a sparse index with folder entries): the caller then asks git.
    pub(crate) fn parse(data: &[u8], hash_len: usize) -> Option<Self> {
        if data.len() < 12 || &data[..4] != b"DIRC" {
            return None;
        }
        let version = u32::from_be_bytes(data[4..8].try_into().ok()?);
        if !(2..=4).contains(&version) {
            return None;
        }
        let count = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
        let fixed = 40 + hash_len + 2;
        let mut at = 12;
        let mut index = Index::default();
        index.paths.reserve(count.min(1 << 20));
        let mut previous: Vec<u8> = Vec::new();
        for _ in 0..count {
            let start = at;
            let head = data.get(at..at + fixed)?;
            let mode = u32::from_be_bytes(head[24..28].try_into().ok()?);
            let flags = u16::from_be_bytes(head[fixed - 2..fixed].try_into().ok()?);
            at += fixed;
            if version >= 3 && flags & 0x4000 != 0 {
                at += 2;
            }
            let path = if version == 4 {
                // Prefix compression: a varint of bytes to drop from the previous path, then the rest.
                let mut strip: usize = 0;
                let mut byte = *data.get(at)?;
                at += 1;
                strip = (strip << 7) | usize::from(byte & 0x7f);
                while byte & 0x80 != 0 {
                    byte = *data.get(at)?;
                    at += 1;
                    strip = ((strip + 1) << 7) | usize::from(byte & 0x7f);
                }
                let end = at + data.get(at..)?.iter().position(|b| *b == 0)?;
                let keep = previous.len().checked_sub(strip)?;
                let mut path = previous[..keep].to_vec();
                path.extend_from_slice(&data[at..end]);
                at = end + 1;
                path
            } else {
                let end = at + data.get(at..)?.iter().position(|b| *b == 0)?;
                let path = data[at..end].to_vec();
                // Entries are padded with NULs to a multiple of 8 bytes.
                at = start + ((end - start + 8) & !7);
                path
            };
            // A sparse index folds untracked-in-cone folders into one folder entry.
            if mode & 0o170000 == 0o040000 {
                return None;
            }
            if mode & 0o170000 == 0o160000 {
                index.gitlinks.insert(path.clone());
            }
            previous.clone_from(&path);
            index.paths.push(path);
        }
        // A split index keeps most entries in a shared file; a sparse one marks itself with `sdir`.
        let mut ext = at;
        while ext + 8 <= data.len().saturating_sub(hash_len) {
            let sig = &data[ext..ext + 4];
            let len = u32::from_be_bytes(data[ext + 4..ext + 8].try_into().ok()?) as usize;
            if sig == b"link" || sig == b"sdir" {
                return None;
            }
            ext += 8 + len;
        }
        index.paths.sort_unstable();
        Some(index)
    }

    /// The path itself is tracked, or a folder holding tracked paths (`check-ignore`'s "seen").
    pub(crate) fn tracks(&self, path: &str) -> bool {
        let p = path.as_bytes();
        if self.paths.binary_search_by(|e| e.as_slice().cmp(p)).is_ok() {
            return true;
        }
        let mut prefix = p.to_vec();
        prefix.push(b'/');
        let at = self
            .paths
            .partition_point(|e| e.as_slice() < prefix.as_slice());
        self.paths.get(at).is_some_and(|e| e.starts_with(&prefix))
    }

    pub(crate) fn is_gitlink(&self, path: &str) -> bool {
        self.gitlinks.contains(path.as_bytes())
    }
}

/// A pattern line with `{` and `}` escaped: git's wildmatch has no brace alternation, the `ignore`
/// crate's glob does.
/// Inside a `[...]` class braces are already plain characters and stay as written. `None` for a line
/// with an unclosed `[`: git's wildmatch never matches such a pattern, so the line is skipped.
fn literal_braces(line: &str) -> Option<String> {
    let line = unescape_slashes(trim_trailing_spaces(line))?;
    let line = line.as_str();
    let mut out = String::with_capacity(line.len() + 4);
    let mut chars = line.chars().peekable();
    // A leading '!' negates the pattern; the pattern itself (and its first segment) starts after it.
    let pattern_start = usize::from(line.starts_with('!'));
    let mut in_class = false;
    let mut class_start = false;
    while let Some(c) = chars.next() {
        if in_class {
            out.push(c);
            match c {
                // A ']' first in the class (after an optional '!' or '^') is a member, not the end.
                '!' | '^' if class_start => continue,
                ']' if !class_start => in_class = false,
                // A POSIX class ([:digit:]) inside the brackets: its ']' does not end the outer class.
                '[' if chars.peek() == Some(&':') => {
                    let mut name = String::new();
                    for next in chars.by_ref() {
                        name.push(next);
                        if name.len() > 1 && name.ends_with(":]") {
                            break;
                        }
                    }
                    out.push_str(&name);
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                _ => {}
            }
            class_start = false;
            continue;
        }
        match c {
            '\\' => {
                out.push(c);
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '[' => {
                out.push(c);
                in_class = true;
                class_start = true;
            }
            '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            // git's wildmatch: a run of asterisks that is a whole path segment is "**" (any folders),
            // however long (x/***/a matches x/a); any other run is a plain "*".
            '*' => {
                let mut run = 1;
                while chars.peek() == Some(&'*') {
                    chars.next();
                    run += 1;
                }
                let segment = (out.len() == pattern_start || out.ends_with('/'))
                    && matches!(chars.peek(), None | Some('/'));
                out.push_str(if run >= 2 && segment { "**" } else { "*" });
            }
            _ => out.push(c),
        }
    }
    (!in_class).then_some(out)
}

/// `\/` is a plain `/` to git's wildmatch (and to its anchoring, which looks for any '/'), so it is
/// written as one before "**" segments are read. After a whole "**" segment git's wildmatch still
/// recurses but skips its zero-folder case (that one tests for a bare '/'), so `x/**\/a.tmp` matches
/// `x/y/a.tmp` and deeper but not `x/a.tmp`: written `x/*/**/a.tmp`. Other escapes stay.
/// `None` for a line ending in `\/`: git strips that '/' as a folder-only mark and keeps a pattern
/// ending in a lone backslash, which matches nothing (`foo\/` ignores no `foo`), so it is skipped.
/// `None` too for a pattern starting with `\/`: git anchors only on a bare leading '/', so it then
/// wants a path starting with '/', which a relative path never is (`\/foo` ignores no `foo`).
fn unescape_slashes(line: &str) -> Option<String> {
    let pattern_start = usize::from(line.starts_with('!'));
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('/') if chars.peek().is_none() => return None,
            Some('/') if out.len() == pattern_start => return None,
            Some('/') => {
                let segment_start = out.rfind('/').map_or(pattern_start, |slash| slash + 1);
                let segment = &out[segment_start.max(pattern_start)..];
                if segment.len() >= 2 && segment.chars().all(|c| c == '*') {
                    out.truncate(segment_start.max(pattern_start));
                    out.push_str("*/**");
                }
                out.push('/');
            }
            // An escaped backslash right before the final folder mark (`foo\\/`, a folder "foo\"): the
            // `ignore` crate strips the mark together with one backslash and drops the line, so the
            // backslash is written as a one-character class instead.
            Some('\\')
                if {
                    let mut ahead = chars.clone();
                    ahead.next() == Some('/') && ahead.next().is_none()
                } =>
            {
                out.push_str("[\\\\]");
            }
            Some(next) => {
                out.push(c);
                out.push(next);
            }
            None => out.push(c),
        }
    }
    Some(out)
}

/// git's `trim_trailing_spaces` (dir.c): trailing spaces go unless escaped with a backslash, before
/// the pattern is read (so `x/** ` ends in a whole "**" segment).
fn trim_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut last_space = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' => {
                last_space.get_or_insert(i);
            }
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    return line;
                }
                last_space = None;
            }
            _ => last_space = None,
        }
        i += 1;
    }
    last_space.map_or(line, |end| &line[..end])
}

/// What the index can tell about tracked paths.
#[derive(Clone)]
pub(crate) enum IndexState {
    /// No index file: nothing is tracked.
    Missing,
    Exact(Arc<Index>),
    /// A format this reader cannot answer exactly from; ask git.
    Unknown,
}

type IgnoreKey = (PathBuf, PathBuf, bool);
type CachedIgnore = (Option<Stamp>, Option<Arc<Gitignore>>);
type CachedIndex = (Stamp, IndexState);

/// Shared caches of parsed ignore files and indexes.
#[derive(Default)]
pub struct IgnoreCache {
    files: Mutex<HashMap<IgnoreKey, CachedIgnore>>,
    indexes: Mutex<HashMap<PathBuf, CachedIndex>>,
}

impl IgnoreCache {
    /// The ignore file at `file` applying to `dir`; `None` when it does not exist or is empty. Keyed
    /// by file, folder and case rule, re-read when the file's size or mtime moves.
    fn gitignore(&self, dir: &Path, file: &Path, ignore_case: bool) -> Option<Arc<Gitignore>> {
        let now = stamp(file);
        let key = (file.to_path_buf(), dir.to_path_buf(), ignore_case);
        // The lock covers only the map: reading and parsing happen outside it, so a slow disk under
        // one repository never holds up listings in another.
        {
            let files = self.files.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((seen, parsed)) = files.get(&key)
                && *seen == now
            {
                return parsed.clone();
            }
        }
        let parsed = now.as_ref().and_then(|_| {
            let bytes = std::fs::read(file).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            // git skips a UTF-8 byte order mark at the start of an ignore file.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let mut builder = GitignoreBuilder::new(dir);
            builder.case_insensitive(ignore_case).ok()?;
            for line in text.lines() {
                // A line that does not parse is skipped, as git skips it; the rest still applies.
                if let Some(line) = literal_braces(line) {
                    let _ = builder.add_line(Some(file.to_path_buf()), &line);
                }
            }
            let gi = builder.build().ok()?;
            (!gi.is_empty()).then(|| Arc::new(gi))
        });
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        if files.len() >= CACHE_MAX {
            files.clear();
        }
        files.insert(key, (now, parsed.clone()));
        parsed
    }

    /// The excludes file git uses for `repo` (`core.excludesFile`, else the XDG default).
    fn excludes(&self, repo: &Repo) -> Option<Arc<Gitignore>> {
        let file = repo.excludes_file.as_ref()?;
        self.gitignore(&repo.workdir, file, repo.ignore_case)
    }

    pub(crate) fn index(&self, repo: &Repo) -> IndexState {
        // Git then reads another index file than `.git/index`; let git answer (v1's call).
        if std::env::var_os("GIT_INDEX_FILE").is_some() {
            return IndexState::Unknown;
        }
        let file = repo.git_dir.join("index");
        let Some(now) = stamp(&file) else {
            return IndexState::Missing;
        };
        {
            let indexes = self.indexes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((seen, parsed)) = indexes.get(&file)
                && *seen == now
            {
                return parsed.clone();
            }
        }
        let parsed = match std::fs::read(&file)
            .ok()
            .and_then(|data| Index::parse(&data, repo.hash_len))
        {
            Some(index) => IndexState::Exact(Arc::new(index)),
            None => {
                tracing::debug!(index = %file.display(), "files: git index format not read here; asking git");
                IndexState::Unknown
            }
        };
        let mut indexes = self.indexes.lock().unwrap_or_else(|e| e.into_inner());
        if indexes.len() >= 64 {
            indexes.clear();
        }
        indexes.insert(file, (now, parsed.clone()));
        parsed
    }

    /// Ignore files for one folder level: `workdir/<segments[..depth]>/.gitignore`. Git does not follow
    /// a `.gitignore` that is a symbolic link (2.32+), so neither does this.
    fn level(
        &self,
        repo: &Repo,
        segments: &[&str],
        depth: usize,
    ) -> Option<(PathBuf, Arc<Gitignore>)> {
        let mut dir = repo.workdir.clone();
        for segment in &segments[..depth] {
            dir.push(segment);
        }
        let file = dir.join(".gitignore");
        if std::fs::symlink_metadata(&file)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
        let gi = self.gitignore(&dir, &file, repo.ignore_case)?;
        Some((dir, gi))
    }

    /// Classifies the children of the folder at `dir_segments` (relative to `repo.workdir`).
    /// `children`: (name, is a folder by lstat). Returns, per child, whether git ignores it, or `None`
    /// when the index cannot be read exactly (the caller then asks git, as v1 did).
    pub(crate) fn classify(
        &self,
        repo: &Repo,
        dir_segments: &[&str],
        children: &[(&str, bool)],
    ) -> Option<Vec<bool>> {
        // An explicit GIT_DIR / GIT_WORK_TREE puts the repository's metadata somewhere this module does
        // not look; let git answer, as v1 did.
        if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_WORK_TREE").is_some() {
            return None;
        }
        let index = match self.index(repo) {
            IndexState::Unknown => return None,
            IndexState::Missing => None,
            IndexState::Exact(ix) => Some(ix),
        };
        let exclude = self.gitignore(
            &repo.workdir,
            &repo.common_dir.join("info").join("exclude"),
            repo.ignore_case,
        );
        let user = self.excludes(repo);
        let mut levels: Vec<(PathBuf, Arc<Gitignore>)> = Vec::new();
        let decide = |levels: &[(PathBuf, Arc<Gitignore>)], rel: &Path, is_dir: bool| -> bool {
            for (dir, gi) in levels.iter().rev() {
                let local = rel
                    .strip_prefix(dir.strip_prefix(&repo.workdir).unwrap_or(Path::new("")))
                    .unwrap_or(rel);
                match gi.matched(local, is_dir) {
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                    Match::None => {}
                }
            }
            for gi in exclude.iter().chain(user.iter()) {
                match gi.matched(rel, is_dir) {
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                    Match::None => {}
                }
            }
            false
        };
        // A folder git ignores hides everything below it: nothing inside can be re-included.
        let mut ancestor_ignored = false;
        let mut rel = PathBuf::new();
        for depth in 0..dir_segments.len() {
            if let Some(level) = self.level(repo, dir_segments, depth) {
                levels.push(level);
            }
            rel.push(dir_segments[depth]);
            if decide(&levels, &rel, true) {
                ancestor_ignored = true;
                break;
            }
        }
        if !ancestor_ignored && let Some(level) = self.level(repo, dir_segments, dir_segments.len())
        {
            levels.push(level);
        }
        let prefix = dir_segments.join("/");
        Some(
            children
                .iter()
                .map(|(name, is_dir)| {
                    let ignored = ancestor_ignored || decide(&levels, &rel.join(name), *is_dir);
                    if !ignored {
                        return false;
                    }
                    let path = if prefix.is_empty() {
                        (*name).to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    !index.as_ref().is_some_and(|ix| ix.tracks(&path))
                })
                .collect(),
        )
    }
}

/// v1's own question (`WorkspaceEntries.ts:565-626`): `git check-ignore -z --stdin` in `workdir` for
/// `paths` relative to it, 1,000 at a time, with v1's 10 s and 16 MiB bounds. `None` when git is missing,
/// refuses (128, e.g. a path inside a submodule) or runs over its bounds (no labels, as v1).
pub(crate) fn git_check_ignore(workdir: &Path, paths: &[String]) -> Option<Vec<bool>> {
    let mut ignored = std::collections::HashSet::new();
    for chunk in paths.chunks(1000) {
        let input: Vec<u8> = chunk
            .iter()
            .flat_map(|p| format!("./{p}\0").into_bytes())
            .collect();
        let (code, out) = run_git(workdir, &["check-ignore", "-z", "--stdin"], Some(input))?;
        if !matches!(code, 0 | 1) {
            return None;
        }
        for path in String::from_utf8_lossy(&out)
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            ignored.insert(path.trim_start_matches("./").to_owned());
        }
    }
    Some(paths.iter().map(|p| ignored.contains(p)).collect())
}

#[cfg(all(test, unix))]
mod planted_repository_tests {
    use super::*;
    /// A folder a sandboxed program turned into a repository without `.git`: its config runs a command that
    /// leaves `ran` behind.
    #[cfg(unix)]
    fn planted_repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&["init", "-q", "--bare", "."]);
        for (key, value) in [
            ("core.bare", "false"),
            ("core.worktree", "."),
            ("core.fsmonitor", "touch ran; false"),
            (
                "remote.origin.url",
                "https://gitlab.example.test/team/repo.git",
            ),
        ] {
            git(&["--git-dir=.", "config", key, value]);
        }
        std::fs::write(dir.path().join("tracked"), "x").unwrap();
        git(&[
            "--git-dir=.",
            "-c",
            "core.fsmonitor=false",
            "add",
            "tracked",
        ]);
        assert!(!dir.path().join("ran").exists());
        dir
    }

    #[test]
    fn reads_refuse_a_planted_repository() {
        let dir = planted_repository();
        assert!(
            run_git(dir.path(), &["rev-parse", "--git-dir"], None)
                .is_none_or(|(code, _)| code != 0)
        );
        assert!(!dir.path().join("ran").exists());
    }
}
