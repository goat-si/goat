//! Non-destructive temporary `GIT_INDEX_FILE` copy isolation.
//!
//! [`IsolatedGitIndex`] resolves a repository or linked worktree's real Git index path (safely
//! parsing worktree `.git` `gitdir:` pointers), copies it into a private `0600` file inside a
//! private `0700` temporary directory while preserving mtime from the open file descriptor, and
//! exposes `GIT_INDEX_FILE=<temp>` for read-only or staging Git probes (`git status`, `git diff`,
//! `git ls-files`, `git write-tree`) without contending on `.git/index.lock` or mutating the
//! live index. A split index keeps most entries in a `sharedindex.<oid>` file beside it; that file
//! is copied too, so the copy stays readable after git prunes the live one. Dropping the guard
//! removes the private directory with everything in it.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "split_index.rs"]
mod split_index;

/// Maximum accepted size of a linked worktree `.git` pointer file.
const MAX_GITDIR_FILE_BYTES: usize = 8 * 1024;

/// Git options for a command that writes the isolated index. With `core.splitIndex` on, git writes
/// a new `sharedindex.*` file into the live git directory, and prunes old ones there, whatever
/// `GIT_INDEX_FILE` says.
pub const NO_SPLIT_INDEX: [&str; 4] = [
    "-c",
    "core.splitIndex=false",
    "-c",
    "splitIndex.sharedIndexExpire=never",
];

/// How long a copy waits for a git that holds `index.lock` before its one retry.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// Resolves the repository or linked worktree's index path from `repo_or_worktree/.git`.
///
/// Fails closed on symlinked `.git` entries, malformed `gitdir:` pointers, control characters,
/// or missing gitdir directories.
pub fn resolve_git_index_path(repo_or_worktree: &Path) -> io::Result<PathBuf> {
    let dot_git = repo_or_worktree.join(".git");
    let meta = fs::symlink_metadata(&dot_git)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing symlinked .git entry",
        ));
    }
    if meta.is_dir() {
        return Ok(dot_git.join("index"));
    }
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            ".git is neither a directory nor a regular file",
        ));
    }

    let mut file = open_read_nofollow(&dot_git)?;
    let mut raw = Vec::new();
    file.by_ref()
        .take((MAX_GITDIR_FILE_BYTES + 1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > MAX_GITDIR_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            ".git pointer file exceeds size cap",
        ));
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, ".git pointer is not UTF-8"))?;
    let first_line = text
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .trim();
    let target = first_line
        .strip_prefix("gitdir:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                ".git file is missing a valid gitdir: pointer",
            )
        })?;
    if target.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "gitdir pointer contains control characters",
        ));
    }

    let target_path = Path::new(target);
    let resolved_dir = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        repo_or_worktree.join(target_path)
    };
    let dir_meta = fs::symlink_metadata(&resolved_dir)?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "gitdir target is not a plain directory",
        ));
    }
    Ok(resolved_dir.join("index"))
}

fn open_read_nofollow(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Non-blocking so a FIFO in the file's place is refused by the caller, not waited on.
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        if fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to follow symlink",
            ));
        }
    }
    opts.open(path)
}

/// Opens a regular file without following a symlink. The metadata is the open descriptor's (fstat),
/// so git renaming `index.lock` over `index` in between cannot mix two files.
fn open_regular(path: &Path) -> io::Result<(File, Metadata)> {
    let file = open_read_nofollow(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "git index path is not a regular file",
        ));
    }
    Ok((file, meta))
}

/// Copies an open file into a new private `0600` file and keeps its modification time.
fn copy_private(mut src: File, meta: &Metadata, target: &Path) -> io::Result<()> {
    let mut dst = create_private_index_file(target)?;
    io::copy(&mut src, &mut dst)?;
    if let Ok(mtime) = meta.modified() {
        let _ = dst.set_modified(mtime);
    }
    Ok(())
}

/// Waits (at most [LOCK_WAIT]) while another git holds `index.lock` beside `source_index`.
fn wait_for_index_lock(source_index: &Path) {
    let lock = source_index.with_file_name("index.lock");
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    while fs::symlink_metadata(&lock).is_ok() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn create_private_temp_dir(parent: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(parent)?;
    for _ in 0..16 {
        let candidate = parent.join(format!("goat2-git-idx-{}", uuid::Uuid::new_v4().simple()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique isolated git index directory",
    ))
}

fn create_private_index_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// RAII guard owning an isolated private `0600` copy of a Git repository/worktree index.
///
/// Dropping this guard removes the private temporary directory it created: the index copy, the
/// shared index copy of a split index, and any `.lock` file git left beside them.
#[derive(Debug)]
pub struct IsolatedGitIndex {
    temp_dir: PathBuf,
    index_path: PathBuf,
    source_existed: bool,
}

impl IsolatedGitIndex {
    /// Creates an isolated copy of `repo_or_worktree`'s Git index inside `std::env::temp_dir()`.
    pub fn for_repo(repo_or_worktree: &Path) -> io::Result<Self> {
        Self::for_repo_in(repo_or_worktree, &std::env::temp_dir())
    }

    /// Creates an isolated copy of `repo_or_worktree`'s Git index inside `scratch_parent`.
    pub fn for_repo_in(repo_or_worktree: &Path, scratch_parent: &Path) -> io::Result<Self> {
        let source_index = resolve_git_index_path(repo_or_worktree)?;
        let temp_dir = create_private_temp_dir(scratch_parent)?;
        // Owns the directory from here on, so every early return below removes it.
        let mut isolated = Self {
            index_path: temp_dir.join("index"),
            temp_dir,
            source_existed: false,
        };
        isolated.source_existed = match isolated.write_copy(&source_index) {
            // The index named a shared index that is gone: git replaced the pair in between.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                wait_for_index_lock(&source_index);
                match fs::remove_file(&isolated.index_path) {
                    Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                    _ => isolated.write_copy(&source_index)?,
                }
            }
            copied => copied?,
        };
        Ok(isolated)
    }

    /// Copies the live index, and the shared index a split index names, into the private directory.
    /// Returns whether the repository has an index. `NotFound` means the shared index is missing.
    fn write_copy(&self, source_index: &Path) -> io::Result<bool> {
        let (src, meta) = match open_regular(source_index) {
            Ok(opened) => opened,
            // Unborn repository with no `.git/index` yet: keep `index_path` uncreated inside
            // the private `0700` dir so Git treats `GIT_INDEX_FILE` as an empty unborn index
            // instead of failing on a 0-byte file.
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        copy_private(src, &meta, &self.index_path)?;
        let Some(name) = split_index::shared_index_name(&self.index_path, source_index)? else {
            return Ok(true);
        };
        let (shared, meta) = open_regular(&source_index.with_file_name(&name))
            .map_err(|err| io::Error::new(err.kind(), format!("shared git index {name}: {err}")))?;
        copy_private(shared, &meta, &self.temp_dir.join(&name))?;
        Ok(true)
    }

    /// Async wrapper running [`Self::for_repo`] on Tokio's blocking pool so copying large indexes
    /// never stalls async worker threads.
    pub async fn for_repo_async(repo_or_worktree: PathBuf) -> io::Result<Self> {
        tokio::task::spawn_blocking(move || Self::for_repo(&repo_or_worktree))
            .await
            .map_err(|e| io::Error::other(format!("isolated git index join error: {e}")))?
    }

    /// Plain filesystem path of the isolated temporary index file (stripped of Windows verbatim
    /// `\\?\` prefix so Git accepts it on every platform).
    pub fn path(&self) -> PathBuf {
        goat2_engine_api::verbatim::plain_path(&self.index_path).into_owned()
    }

    /// Whether the source repository already had an on-disk `.git/index` file.
    pub fn source_existed(&self) -> bool {
        self.source_existed
    }

    /// Returns `("GIT_INDEX_FILE", <temp path>)` ready for `GitOptions::env`.
    pub fn env_pair(&self) -> (String, String) {
        (
            "GIT_INDEX_FILE".to_owned(),
            self.path().to_string_lossy().into_owned(),
        )
    }

    /// Appends `GIT_INDEX_FILE=<temp>` to `env`.
    pub fn apply_to_env(&self, env: &mut Vec<(String, String)>) {
        env.push(self.env_pair());
    }
}

impl Drop for IsolatedGitIndex {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

#[cfg(test)]
#[path = "isolated_index_tests.rs"]
mod tests;
