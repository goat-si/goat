//! A native fingerprint for the PR sync sweep's local revision probe ([super::ForgeHost::discovery_revision]).
//!
//! The sweep (goat2-host-core `pr_sync.rs` `periodic_plan`, once a minute) reads HEAD and its upstream
//! for each repository it picks with `git rev-parse --verify HEAD` and `git rev-parse --verify @{upstream}`.
//! On Windows every one of those is three processes: Git for Windows' `cmd\git.exe` launcher, the git it
//! starts, and the hidden console host `CREATE_NO_WINDOW` gives each console child. An idle host was
//! measured spawning them in pairs every two minutes with nothing in the repository changing.
//!
//! Before git runs, this hashes the contents of every file both answers are read from: the worktree's
//! `.git` (a folder, or a `gitdir:` file and the linked worktree's `commondir`), `HEAD`, the
//! repository's `config` and `config.worktree`, `packed-refs`, and every loose ref under `refs/heads`
//! and `refs/remotes`. Contents, never timestamps: a loose ref keeps its length when it moves, and a
//! coarse file system clock (FAT, HFS+) could hide two updates in one tick. When the hash matches the
//! one taken before the last answer, that answer still holds and no process starts.
//!
//! Anything the hash does not follow makes it give up, and git runs as before: a reftable repository,
//! an `include` in the repository's config, environment variables that move the repository, its
//! config or its refs, a `.git` that is not a repository, or more refs or bytes than the caps.
//! Config outside the repository (global or system) is not read: an upstream is set per branch in the
//! repository's own config.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};

/// More loose refs than this and the probe runs git.
pub(super) const MAX_REFS: usize = 4096;
/// More bytes read than this (all files together) and the probe runs git.
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Repositories remembered at once; the least recently used one is forgotten first.
pub(super) const REVISION_CACHE_CAPACITY: usize = 256;

/// Variables that make git read another repository, other refs or other config than the files hashed.
const ENV_THAT_MOVES_REFS: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_REF_FORMAT",
];

/// SHA-256 of the files HEAD and its upstream are read from.
pub(super) type Fingerprint = [u8; 32];

/// The revision answer `discovery_revision` gives: HEAD and, when one is set, its upstream.
pub(super) type Revision = (String, Option<String>);

struct Budget {
    refs: usize,
    bytes: u64,
}

/// The fingerprint of the repository `cwd` is in, or None when the probe must run git.
pub(super) fn fingerprint(cwd: &Path) -> Option<Fingerprint> {
    if ENV_THAT_MOVES_REFS
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return None;
    }
    let mut hash = Sha256::new();
    let mut budget = Budget { refs: 0, bytes: 0 };
    let dot_git = cwd
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_ok())?;
    hash_path(&mut hash, b"dot-git", &dot_git);
    let git_dir = if std::fs::metadata(&dot_git).ok()?.is_dir() {
        dot_git.clone()
    } else {
        let text = read_small(&mut hash, &mut budget, b"gitdir-file", &dot_git)?.ok()?;
        let text = String::from_utf8(text).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        dot_git.parent()?.join(target)
    };
    // git walks on past a `.git` that is not a repository; then the answer is not read from here.
    if !git_dir.join("HEAD").is_file() {
        return None;
    }
    let common_dir = match read_small(
        &mut hash,
        &mut budget,
        b"commondir",
        &git_dir.join("commondir"),
    )? {
        Ok(text) => git_dir.join(String::from_utf8(text).ok()?.trim()),
        Err(()) => git_dir.clone(),
    };
    hash_path(&mut hash, b"git-dir", &git_dir);
    hash_path(&mut hash, b"common-dir", &common_dir);
    if std::fs::symlink_metadata(common_dir.join("reftable")).is_ok() {
        return None;
    }
    for (label, path) in [
        (&b"config"[..], common_dir.join("config")),
        (&b"config-worktree"[..], git_dir.join("config.worktree")),
    ] {
        if let Ok(text) = read_small(&mut hash, &mut budget, label, &path)? {
            let lower = String::from_utf8_lossy(&text).to_ascii_lowercase();
            if lower.contains("[include") || lower.contains("refstorage") {
                return None;
            }
        }
    }
    read_small(&mut hash, &mut budget, b"head", &git_dir.join("HEAD"))?.ok()?;
    // A repository without packed-refs is fine: its absence is hashed.
    let _packed = read_small(
        &mut hash,
        &mut budget,
        b"packed-refs",
        &common_dir.join("packed-refs"),
    )?;
    for namespace in ["heads", "remotes"] {
        hash_ref_tree(
            &mut hash,
            &mut budget,
            &common_dir.join("refs").join(namespace),
        )?;
    }
    Some(hash.finalize().into())
}

fn hash_path(hash: &mut Sha256, label: &[u8], path: &Path) {
    let text = path.as_os_str().to_string_lossy();
    hash.update(label);
    hash.update((text.len() as u64).to_le_bytes());
    hash.update(text.as_bytes());
}

/// Hashes `path`'s contents under `label`. Some(Ok(contents)) when it was read, Some(Err(())) when it
/// does not exist (that is hashed too), None when it cannot be read or the byte cap is passed.
fn read_small(
    hash: &mut Sha256,
    budget: &mut Budget,
    label: &[u8],
    path: &Path,
) -> Option<Result<Vec<u8>, ()>> {
    hash.update(label);
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            hash.update(u64::MAX.to_le_bytes());
            return Some(Err(()));
        }
        Err(_) => return None,
    };
    let left = MAX_BYTES.checked_sub(budget.bytes)?;
    let mut contents = Vec::new();
    file.take(left + 1).read_to_end(&mut contents).ok()?;
    budget.bytes += contents.len() as u64;
    if budget.bytes > MAX_BYTES {
        return None;
    }
    hash.update((contents.len() as u64).to_le_bytes());
    hash.update(&contents);
    Some(Ok(contents))
}

/// Hashes every loose ref under `root` (names and contents, in name order). A missing `root` is hashed
/// as missing.
fn hash_ref_tree(hash: &mut Sha256, budget: &mut Budget, root: &Path) -> Option<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                hash_path(hash, b"no-ref-dir", &dir);
                continue;
            }
            Err(_) => return None,
        };
        let mut paths: Vec<PathBuf> = entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()
            .ok()?;
        paths.sort();
        let mut dirs = Vec::new();
        for path in paths {
            if std::fs::metadata(&path).ok()?.is_dir() {
                dirs.push(path);
                continue;
            }
            budget.refs += 1;
            if budget.refs > MAX_REFS {
                return None;
            }
            hash_path(hash, b"ref", &path);
            read_small(hash, budget, b"ref-contents", &path)?.ok()?;
        }
        // Reversed so the stack visits sub-folders in name order.
        stack.extend(dirs.into_iter().rev());
    }
    Some(())
}

struct CachedRevision {
    fingerprint: Fingerprint,
    revision: Revision,
    used: Instant,
}

/// The last revision answer per working folder, with the fingerprint taken before it was read.
#[derive(Default)]
pub(super) struct RevisionCache {
    entries: HashMap<PathBuf, CachedRevision>,
}

impl RevisionCache {
    /// The answer kept for `cwd` when it was read under this same fingerprint.
    pub(super) fn get(&mut self, cwd: &Path, fingerprint: &Fingerprint) -> Option<Revision> {
        let entry = self.entries.get_mut(cwd)?;
        if entry.fingerprint != *fingerprint {
            return None;
        }
        entry.used = Instant::now();
        Some(entry.revision.clone())
    }

    /// Keeps `revision`, read after `fingerprint` was taken, for `cwd`.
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
        self.entries.insert(
            cwd.to_path_buf(),
            CachedRevision {
                fingerprint,
                revision,
                used: Instant::now(),
            },
        );
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}
