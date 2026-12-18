//! A native fingerprint for the PR sync sweep's local revision probe ([super::ForgeHost::discovery_revision]).
//!
//! The sweep (goat2-host-core `pr_sync.rs` `periodic_plan`, once a minute) reads HEAD and its upstream
//! for each repository it picks with `git rev-parse --verify HEAD` and `git rev-parse --verify @{upstream}`.
//! On Windows every one of those is three processes: Git for Windows' `cmd\git.exe` launcher, the git it
//! starts, and the hidden console host `CREATE_NO_WINDOW` gives each console child. An idle host was
//! measured spawning them in pairs every two minutes with nothing in the repository changing.
//!
//! Before git runs, this hashes the contents of every file both answers are read from: the worktree's
//! `.git` (a folder, or a `gitdir:` file and the linked worktree's `commondir`), `HEAD`, `packed-refs`,
//! every loose ref under the repository's `refs` (and a linked worktree's own `refs`), and the config
//! files (revision_config.rs). Contents, never timestamps: a loose ref keeps its length when it
//! moves, and a coarse file system clock (FAT, HFS+) could hide two updates in one tick. The caller
//! takes the fingerprint again after git answered and keeps the answer only when both are equal; it
//! is then reused while the fingerprint stays the same, for at most [MAX_AGE].
//!
//! Anything the hash does not follow makes it give up, and git runs as before: a reftable repository,
//! environment variables that move the repository, its config or its refs, a `.git` that is not a
//! complete repository, HEAD or a loose ref naming something outside `refs/`, a link or a special file
//! where a repository file or folder is read, a repository config with an include, or more entries or
//! bytes than the caps.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

#[path = "revision_config.rs"]
mod config;

/// More directory entries than this under the hashed `refs` folders and the probe runs git.
pub(super) const MAX_REFS: usize = 4096;
/// More bytes read than this (all files together) and the probe runs git.
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Repositories remembered at once; the least recently used one is forgotten first.
pub(super) const REVISION_CACHE_CAPACITY: usize = 256;
/// A kept answer is read again from git after this long whatever the fingerprint says, so a config
/// source git reads that is not hashed (a file a global or system config includes, a system config
/// compiled into an unusual place) cannot keep an old answer for longer.
pub(super) const MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// Variables that make git read another repository, other refs or config the hash does not follow.
const ENV_THAT_MOVES_REFS: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_REF_FORMAT",
];

/// Whether git's error for `rev-parse --verify @{upstream}` (run with `LC_ALL=C`) is one of its answers
/// that HEAD has no upstream to resolve, which the same files always give: none configured, one not
/// stored as a remote-tracking ref, one whose ref does not exist, or no branch. Each message is matched
/// whole, so a path or name inside another error cannot pass for one. Anything else (a config git
/// could not read, a crash) is not.
pub(super) fn says_no_upstream(stderr: &str) -> bool {
    let mut lines = stderr.lines().filter(|line| !line.trim().is_empty());
    let (Some(line), None) = (lines.next(), lines.next()) else {
        return false;
    };
    let quoted = |rest: &str| rest.len() >= 2 && rest.starts_with('\'') && rest.ends_with('\'');
    line == "fatal: Needed a single revision"
        || line == "fatal: HEAD does not point to a branch"
        || line
            .strip_prefix("fatal: no upstream configured for branch ")
            .is_some_and(quoted)
        || line
            .strip_prefix("fatal: no such branch: ")
            .is_some_and(quoted)
        || line
            .strip_prefix("fatal: upstream branch ")
            .and_then(|rest| rest.strip_suffix(" not stored as a remote-tracking branch"))
            .is_some_and(quoted)
}

/// SHA-256 of the files HEAD and its upstream are read from.
pub(super) type Fingerprint = [u8; 32];

/// The revision answer `discovery_revision` gives: HEAD and, when one is set, its upstream.
pub(super) type Revision = (String, Option<String>);

/// The running hash and what it may still read.
struct Reader {
    hash: Sha256,
    entries: usize,
    bytes: u64,
}

impl Reader {
    fn label(&mut self, label: &[u8], path: &Path) {
        let text = path.as_os_str().to_string_lossy();
        self.hash.update(label);
        self.hash.update((text.len() as u64).to_le_bytes());
        self.hash.update(text.as_bytes());
    }

    /// Hashes the regular file at `path` under `label`: Some(Some(contents)) when read, Some(None) when
    /// it does not exist (hashed too), None when it is a link or not a regular file, cannot be read, or
    /// the byte cap is passed.
    fn file(&mut self, label: &[u8], path: &Path) -> Option<Option<Vec<u8>>> {
        self.read(label, path, false)
    }

    /// [Self::file] for a config file, which may be a link to a regular file (dotfile managers link
    /// `~/.gitconfig`).
    fn config_file(&mut self, label: &[u8], path: &Path) -> Option<Option<Vec<u8>>> {
        self.read(label, path, true)
    }

    fn read(&mut self, label: &[u8], path: &Path, follow_links: bool) -> Option<Option<Vec<u8>>> {
        self.label(label, path);
        let meta = if follow_links {
            std::fs::metadata(path)
        } else {
            std::fs::symlink_metadata(path)
        };
        let file_type = match meta {
            Ok(meta) => meta.file_type(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.hash.update(u64::MAX.to_le_bytes());
                return Some(None);
            }
            Err(_) => return None,
        };
        if !file_type.is_file() {
            return None;
        }
        let left = MAX_BYTES.checked_sub(self.bytes)?;
        let mut contents = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(left + 1)
            .read_to_end(&mut contents)
            .ok()?;
        self.bytes += contents.len() as u64;
        if self.bytes > MAX_BYTES {
            return None;
        }
        self.hash.update((contents.len() as u64).to_le_bytes());
        self.hash.update(&contents);
        Some(Some(contents))
    }

    /// Hashes every loose ref under `root` (names and contents, in name order). A missing `root` is
    /// hashed as missing; a link, a special file or more than [MAX_REFS] entries is None.
    fn ref_tree(&mut self, root: &Path) -> Option<()> {
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && dir == root => {
                    self.label(b"no-ref-dir", &dir);
                    continue;
                }
                Err(_) => return None,
            };
            let mut files = Vec::new();
            let mut dirs = Vec::new();
            for entry in entries {
                self.entries += 1;
                if self.entries > MAX_REFS {
                    return None;
                }
                let entry = entry.ok()?;
                // DirEntry::file_type does not follow links (junctions included on Windows).
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    dirs.push(entry.path());
                } else if kind.is_file() {
                    files.push(entry.path());
                } else {
                    return None;
                }
            }
            files.sort();
            for path in files {
                let contents = self.file(b"ref", &path)??;
                if !ref_is_followed(&contents) {
                    return None;
                }
            }
            dirs.sort();
            // Reversed so the stack visits sub-folders in name order.
            stack.extend(dirs.into_iter().rev());
        }
        Some(())
    }
}

/// Whether `path` is a real folder (not a link).
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// What HEAD or a loose ref may hold for the hash to follow it: a symbolic ref into `refs/` (whose
/// target is hashed too), or an object id.
fn ref_is_followed(contents: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(contents) else {
        return false;
    };
    let text = text.trim_end();
    match text.strip_prefix("ref:") {
        Some(target) => target.trim().starts_with("refs/"),
        None => matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit()),
    }
}

/// The fingerprint of the repository `cwd` is in, or None when the probe must run git.
pub(super) fn fingerprint(cwd: &Path) -> Option<Fingerprint> {
    if ENV_THAT_MOVES_REFS
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return None;
    }
    // git walks up from the physical folder, so links in `cwd` are resolved first.
    let cwd = std::fs::canonicalize(cwd).ok()?;
    let mut reader = Reader {
        hash: Sha256::new(),
        entries: 0,
        bytes: 0,
    };
    let mut found = None;
    for dir in cwd.ancestors() {
        let candidate = dir.join(".git");
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                found = Some((candidate, meta.file_type()));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    let (dot_git, kind) = found?;
    let git_dir = if kind.is_dir() {
        reader.label(b"dot-git", &dot_git);
        dot_git.clone()
    } else if kind.is_file() {
        let text = reader.file(b"gitdir-file", &dot_git)??;
        let text = String::from_utf8(text).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        dot_git.parent()?.join(target)
    } else {
        return None;
    };
    // A `.git` git would not take for a repository (it walks on past it): not followed here.
    let head = reader.file(b"head", &git_dir.join("HEAD"))??;
    if !ref_is_followed(&head) {
        return None;
    }
    let common_dir = match reader.file(b"commondir", &git_dir.join("commondir"))? {
        Some(text) => git_dir.join(String::from_utf8(text).ok()?.trim()),
        None => git_dir.clone(),
    };
    reader.label(b"git-dir", &git_dir);
    reader.label(b"common-dir", &common_dir);
    if !is_real_dir(&common_dir.join("objects")) || !is_real_dir(&common_dir.join("refs")) {
        return None;
    }
    if std::fs::symlink_metadata(common_dir.join("reftable")).is_ok() {
        return None;
    }
    config::hash_sources(&mut reader, &common_dir, &git_dir)?;
    reader.file(b"packed-refs", &common_dir.join("packed-refs"))?;
    reader.ref_tree(&common_dir.join("refs"))?;
    if git_dir != common_dir {
        // A linked worktree's own refs (refs/worktree, refs/bisect, refs/rewritten).
        reader.ref_tree(&git_dir.join("refs"))?;
    }
    Some(reader.hash.finalize().into())
}

struct CachedRevision {
    fingerprint: Fingerprint,
    revision: Revision,
    expires: Instant,
    used: u64,
}

/// The last revision answer per working folder, with the fingerprint taken around it.
#[derive(Default)]
pub(super) struct RevisionCache {
    entries: HashMap<PathBuf, CachedRevision>,
    uses: u64,
}

impl RevisionCache {
    fn next_use(&mut self) -> u64 {
        self.uses += 1;
        self.uses
    }

    /// The answer kept for `cwd` when it was read under this same fingerprint less than [MAX_AGE] ago.
    pub(super) fn get(&mut self, cwd: &Path, fingerprint: &Fingerprint) -> Option<Revision> {
        let used = self.next_use();
        let entry = self.entries.get_mut(cwd)?;
        if entry.fingerprint != *fingerprint || Instant::now() >= entry.expires {
            return None;
        }
        entry.used = used;
        Some(entry.revision.clone())
    }

    /// Keeps `revision` for `cwd`: git read it while the repository had `fingerprint` before and after.
    pub(super) fn put(&mut self, cwd: &Path, fingerprint: Fingerprint, revision: Revision) {
        if self.entries.len() >= REVISION_CACHE_CAPACITY
            && !self.entries.contains_key(cwd)
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(path, _)| path.clone())
        {
            self.entries.remove(&oldest);
        }
        let used = self.next_use();
        self.entries.insert(
            cwd.to_path_buf(),
            CachedRevision {
                fingerprint,
                revision,
                expires: Instant::now() + MAX_AGE,
                used,
            },
        );
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Makes every kept answer expire now, as if [MAX_AGE] had passed (tests).
    #[cfg(test)]
    pub(super) fn expire_all(&mut self) {
        let now = Instant::now();
        for entry in self.entries.values_mut() {
            entry.expires = now;
        }
    }
}

#[cfg(test)]
pub(super) use config::include_or_ref_storage;
