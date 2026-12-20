//! Non-destructive temporary `GIT_INDEX_FILE` copy isolation.
//!
//! [`IsolatedGitIndex`] resolves a repository or linked worktree's real Git index path (safely
//! parsing worktree `.git` `gitdir:` pointers), copies it into a private `0600` file inside a
//! private `0700` temporary directory while preserving mtime from the open file descriptor, and
//! exposes `GIT_INDEX_FILE=<temp>` for read-only or staging Git probes (`git status`, `git diff`,
//! `git ls-files`, `git write-tree`) without contending on `.git/index.lock` or mutating the
//! live index. Dropping the guard removes the temporary index, any `.lock` file, and the temp
//! directory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Maximum accepted size of a linked worktree `.git` pointer file.
const MAX_GITDIR_FILE_BYTES: usize = 8 * 1024;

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
        opts.custom_flags(libc::O_NOFOLLOW);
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
/// Dropping this guard removes the temporary index file, any `.lock` file git may have created
/// beside it, and the private temporary directory.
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
        let index_path = temp_dir.join("index");

        match open_read_nofollow(&source_index) {
            Ok(mut src) => {
                // Read metadata from the open descriptor (fstat) to avoid stat-vs-copy TOCTOU
                // when git atomically renames index.lock -> index.
                let meta = match src.metadata() {
                    Ok(m) if m.is_file() => m,
                    Ok(_) => {
                        let _ = fs::remove_dir_all(&temp_dir);
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "git index path is not a regular file",
                        ));
                    }
                    Err(err) => {
                        let _ = fs::remove_dir_all(&temp_dir);
                        return Err(err);
                    }
                };
                let copy_res = (|| -> io::Result<()> {
                    let mut dst = create_private_index_file(&index_path)?;
                    io::copy(&mut src, &mut dst)?;
                    if let Ok(mtime) = meta.modified() {
                        let _ = dst.set_modified(mtime);
                    }
                    Ok(())
                })();
                if let Err(err) = copy_res {
                    let _ = fs::remove_file(&index_path);
                    let _ = fs::remove_dir_all(&temp_dir);
                    return Err(err);
                }
                Ok(Self {
                    temp_dir,
                    index_path,
                    source_existed: true,
                })
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Unborn repository with no `.git/index` yet: keep `index_path` uncreated inside
                // the private `0700` dir so Git treats `GIT_INDEX_FILE` as an empty unborn index
                // instead of failing on a 0-byte file.
                Ok(Self {
                    temp_dir,
                    index_path,
                    source_existed: false,
                })
            }
            Err(err) => {
                let _ = fs::remove_dir_all(&temp_dir);
                Err(err)
            }
        }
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
        let _ = fs::remove_file(&self.index_path);
        let mut lock_name = self.index_path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let _ = fs::remove_file(PathBuf::from(lock_name));
        let _ = fs::remove_dir(&self.temp_dir);
    }
}

#[cfg(test)]
#[path = "isolated_index_tests.rs"]
mod tests;
