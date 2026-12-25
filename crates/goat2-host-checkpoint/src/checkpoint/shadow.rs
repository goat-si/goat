//! Private git folders for project folders that are no git repository (#5909).
//!
//! Checkpoints, turn diffs and their patches are git commits in the thread's own repository. A first project made in a
//! plain folder had none, so an agent's edit there left no reviewable diff. Such a folder, when it is small
//! ([MAX_FILES], [MAX_BYTES], heavy build and dependency folders left out), gets a git folder of its own under the
//! host's data folder (`checkpoints/shadow/<sha256 of the path>`): every [Git] call whose working folder is inside
//! it runs with `GIT_DIR` set to that folder and `GIT_WORK_TREE` to the project, so the person's folder never gains
//! a `.git` and the checkpoint code is the same as for a repository. Restores stay off there (restore_ops.rs): they
//! would rewrite files of a folder that has no history of its own to recover from.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use sha2::{Digest, Sha256};

use super::git::Git;

/// Most files a folder may hold to get a private git folder.
const MAX_FILES: usize = 5_000;
/// Most bytes those files may hold together.
const MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Most directory entries the size check reads before it gives up.
const MAX_ENTRIES: usize = 20_000;
/// Folders a checkpoint leaves out (and the size check skips): dependencies, build output, caches.
const SKIPPED_DIRS: [&str; 15] = [
    ".git",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "target",
    "dist",
    "build",
    ".next",
    ".cache",
    ".gradle",
    "Pods",
    "DerivedData",
    ".tox",
    ".mypy_cache",
];

/// (project folder, its private git folder), for every attached folder.
static SHADOWS: LazyLock<Mutex<Vec<(PathBuf, PathBuf)>>> = LazyLock::new(|| Mutex::new(Vec::new()));
/// Folders found too big for a private git folder, not walked again until the host restarts.
static TOO_BIG: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

fn shadows() -> MutexGuard<'static, Vec<(PathBuf, PathBuf)>> {
    SHADOWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The project folder holding `cwd` and its private git folder, when one is attached and no folder between them is
/// a repository of its own: a real repository inside a plain folder keeps its own `.git` (GOAT 1 picks the store
/// from the resolved repository root).
pub(crate) fn lookup(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let found = shadows()
        .iter()
        .filter(|(root, _)| cwd.starts_with(root))
        .max_by_key(|(root, _)| root.as_os_str().len())
        .cloned()?;
    let nested_repo = cwd
        .ancestors()
        .take_while(|dir| *dir != found.0)
        .any(|dir| dir.join(".git").exists());
    (!nested_repo).then_some(found)
}

/// Whether `cwd` is in a folder checkpointed through a private git folder.
pub(crate) fn is_shadowed(cwd: &Path) -> bool {
    lookup(cwd).is_some()
}

fn register(root: &Path, git_dir: PathBuf) {
    // Git names the folder by its real path (`rev-parse --show-toplevel`), so that path is attached too.
    let real = std::fs::canonicalize(root).ok().filter(|real| real != root);
    let mut list = shadows();
    list.retain(|(r, _)| r != root && Some(r) != real.as_ref());
    if let Some(real) = real {
        list.push((real, git_dir.clone()));
    }
    list.push((root.to_path_buf(), git_dir));
}

/// Stops using the private git folder of `root` (it became a repository of its own).
pub(crate) fn detach(root: &Path) {
    let real = std::fs::canonicalize(root).ok();
    shadows().retain(|(r, _)| r != root && Some(r) != real.as_ref());
}

/// Where the private git folder of `root` lives under the host's data folder.
pub(crate) fn dir_for(data_dir: &Path, root: &Path) -> PathBuf {
    // The real path, so two spellings of one folder share it.
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let digest = Sha256::digest(real.as_os_str().as_encoded_bytes());
    let name: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    data_dir.join("checkpoints").join("shadow").join(name)
}

/// Whether an earlier run made a private git folder for `root`.
pub(crate) fn exists(data_dir: &Path, root: &Path) -> bool {
    dir_for(data_dir, root).join("HEAD").is_file()
}

/// Attaches the private git folder an earlier run made for `root` (a host restart forgets the attachment). The caller
/// knows `root` is no repository.
pub(crate) fn attach_existing(data_dir: &Path, root: &Path) -> bool {
    if is_shadowed(root) {
        return true;
    }
    if !exists(data_dir, root) {
        return false;
    }
    register(root, dir_for(data_dir, root));
    true
}

/// Attaches a private git folder to `root` (made on first use) while the folder is small enough; false otherwise
/// (a folder that grew past the budget is detached, so its private git folder stops growing). The caller knows
/// `root` is no repository.
pub(crate) async fn ensure(data_dir: &Path, root: &Path) -> bool {
    // The host's own data never goes into a project's checkpoints.
    if !root.is_absolute() || data_dir.starts_with(root) {
        return false;
    }
    if TOO_BIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(root)
    {
        return false;
    }
    let scan_root = root.to_path_buf();
    let small = tokio::task::spawn_blocking(move || within_budget(&scan_root))
        .await
        .unwrap_or(false);
    if !small {
        detach(root);
        TOO_BIG
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(root.to_path_buf());
        return false;
    }
    if attach_existing(data_dir, root) {
        return true;
    }
    let git_dir = dir_for(data_dir, root);
    match init(&git_dir).await {
        Ok(()) => {
            register(root, git_dir);
            true
        }
        Err(e) => {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", error = %e, "could not make a private checkpoint git folder");
            false
        }
    }
}

/// Makes the private git folder in a scratch folder beside it and moves it in place, so two runs that start at once
/// never see (or remove) a half-made one.
async fn init(git_dir: &Path) -> Result<(), String> {
    let parent = git_dir.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let made = parent.join(format!(".making-{}", uuid::Uuid::new_v4().simple()));
    let result = make(&made, git_dir).await;
    let _ = std::fs::remove_dir_all(&made);
    result
}

async fn make(made: &Path, git_dir: &Path) -> Result<(), String> {
    let parent = made.parent().ok_or("no parent folder")?;
    let dir = made.as_os_str().to_owned();
    // Behind the Vault fence git sees nothing of the folder above, so there it works in its own one, which has to exist.
    let is_fenced = goat2_engine_api::vault_fence::installed().is_some();
    if is_fenced {
        std::fs::create_dir(made).map_err(|e| e.to_string())?;
    }
    let work = if is_fenced { made } else { parent };
    Git::new(
        work,
        [
            OsString::from("init"),
            "--bare".into(),
            "--quiet".into(),
            dir.clone(),
        ],
    )
    .real_only()
    .private_folder(made)
    .run()
    .await
    .map_err(|e| e.to_string())?;
    for (key, value) in [("core.bare", "false"), ("core.autocrlf", "false")] {
        Git::new(
            work,
            [
                OsString::from("--git-dir"),
                dir.clone(),
                "config".into(),
                key.into(),
                value.into(),
            ],
        )
        .real_only()
        .private_folder(made)
        .run()
        .await
        .map_err(|e| e.to_string())?;
    }
    let exclude: String = SKIPPED_DIRS.iter().map(|d| format!("{d}/\n")).collect();
    let info = made.join("info");
    std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
    std::fs::write(info.join("exclude"), exclude).map_err(|e| e.to_string())?;
    match std::fs::rename(made, git_dir) {
        Ok(()) => Ok(()),
        // Another run made it first: use that one.
        Err(_) if git_dir.join("HEAD").is_file() => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether `root` holds at most [MAX_FILES] files and [MAX_BYTES] bytes outside [SKIPPED_DIRS], read without
/// following links and within [MAX_ENTRIES] entries.
fn within_budget(root: &Path) -> bool {
    let (mut files, mut bytes, mut entries) = (0usize, 0u64, 0usize);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            entries += 1;
            if entries > MAX_ENTRIES {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                if !SKIPPED_DIRS.iter().any(|s| name == *s) {
                    stack.push(entry.path());
                }
            } else if kind.is_file() {
                files += 1;
                bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                if files > MAX_FILES || bytes > MAX_BYTES {
                    return false;
                }
            }
        }
    }
    true
}
