//! Pre-invocation Git admin-file safety guard.
//!
//! Before spawning host-side `git` or reading worktree pointer files, opens `.git`, `HEAD`,
//! `commondir`, `config`, `config.worktree`, and `info/exclude` with
//! `O_RDONLY | O_NONBLOCK | O_NOCTTY`, verifies each present file is a regular file within its
//! byte cap via `fstat` (rejecting FIFOs, sockets, and devices without blocking), and traces Unix
//! symlinks component-by-component rejecting `/proc` and `/dev/fd` chains.

use std::io::{self, Error, ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Maximum size for small Git pointer files (`.git`, `HEAD`, `commondir`, `gitdir`).
pub const MAX_ADMIN_POINTER_BYTES: u64 = 64 * 1024;
/// Maximum size for Git config/exclude admin files (`config`, `config.worktree`, `info/exclude`).
pub const MAX_ADMIN_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum symlink hops followed while tracing a Unix path component-by-component.
#[cfg(unix)]
const MAX_SYMLINK_HOPS: usize = 40;

#[cfg(unix)]
fn is_forbidden_proc_or_dev_fd(path: &Path) -> bool {
    let raw = path.to_string_lossy().to_ascii_lowercase();
    let stripped = raw
        .strip_prefix("/system/volumes/data")
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .unwrap_or(&raw);
    let stripped = stripped
        .strip_prefix("/private")
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .unwrap_or(stripped);
    ["/proc", "/dev/fd", "/.vol", "/.nofollow"]
        .iter()
        .any(|prefix| {
            stripped == *prefix
                || stripped
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Trace `path` component-by-component on Unix, following symlinks up to `MAX_SYMLINK_HOPS` and
/// failing closed if any component or symlink target traverses `/proc` or `/dev/fd`.
pub fn trace_unix_symlinks_reject_proc_devfd(path: &Path) -> io::Result<()> {
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::path::Component;

        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let mut current = PathBuf::from("/");
        let mut remaining: Vec<OsString> = abs
            .components()
            .rev()
            .filter_map(|comp| match comp {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some(OsString::from("..")),
                Component::CurDir | Component::RootDir | Component::Prefix(_) => None,
            })
            .collect();
        let mut hops = 0usize;

        while let Some(part) = remaining.pop() {
            if part == ".." {
                current.pop();
                if is_forbidden_proc_or_dev_fd(&current) {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "git admin path traverses forbidden /proc or /dev/fd target",
                    ));
                }
                continue;
            }
            current.push(&part);
            if is_forbidden_proc_or_dev_fd(&current) {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "git admin path traverses forbidden /proc or /dev/fd target",
                ));
            }
            match std::fs::read_link(&current) {
                Ok(target) => {
                    hops += 1;
                    if hops > MAX_SYMLINK_HOPS {
                        return Err(Error::new(
                            ErrorKind::InvalidData,
                            "git admin path symlink depth exceeded",
                        ));
                    }
                    if target.is_absolute() {
                        current = PathBuf::from("/");
                    } else {
                        current.pop();
                    }
                    for comp in target.components().rev() {
                        match comp {
                            Component::Normal(name) => remaining.push(name.to_os_string()),
                            Component::ParentDir => remaining.push(OsString::from("..")),
                            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                        }
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::InvalidInput | ErrorKind::NotFound | ErrorKind::NotADirectory
                    ) => {}
                Err(err) => return Err(err),
            }
        }
        if is_forbidden_proc_or_dev_fd(&current) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "git admin path traverses forbidden /proc or /dev/fd target",
            ));
        }
        Ok(())
    }
}

/// Open a Git admin file non-blockingly (`O_RDONLY | O_NONBLOCK | O_NOCTTY` on Unix) and verify
/// via `fstat` that it is a regular file within `max_bytes`. Returns `Ok(None)` when absent.
pub fn open_regular_admin_file(path: &Path, max_bytes: u64) -> io::Result<Option<std::fs::File>> {
    trace_unix_symlinks_reject_proc_devfd(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(err) if err.raw_os_error() == Some(libc::ENOTDIR) => return Ok(None),
        #[cfg(unix)]
        Err(err) if err.raw_os_error() == Some(libc::ENXIO) => {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("git admin file {} is not a regular file", path.display()),
            ));
        }
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("git admin file {} is not a regular file", path.display()),
        ));
    }
    if meta.len() > max_bytes {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "git admin file {} exceeds {} byte cap",
                path.display(),
                max_bytes
            ),
        ));
    }
    Ok(Some(file))
}

/// Read a bounded regular Git admin file (`O_RDONLY | O_NONBLOCK | O_NOCTTY` + `fstat` verified).
pub fn read_regular_admin_file(path: &Path, max_bytes: u64) -> io::Result<Option<String>> {
    let Some(file) = open_regular_admin_file(path, max_bytes)? else {
        return Ok(None);
    };
    let mut text = String::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_string(&mut text)?;
    if text.len() as u64 > max_bytes {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "git admin file {} exceeds {} byte cap",
                path.display(),
                max_bytes
            ),
        ));
    }
    Ok(Some(text))
}

/// Resolve a gitdir/commondir line relative to `base`, stripping only trailing CR/LF (preserving
/// trailing spaces just as Git does).
fn resolve_git_pointer(base: &Path, raw: &str) -> io::Result<PathBuf> {
    let line = raw.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.contains('\0') {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "git admin pointer is empty or contains NUL",
        ));
    }
    let target = Path::new(line);
    Ok(if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    })
}

/// Extract the `gitdir:` target line preserving any trailing spaces (Git trims leading ASCII
/// spaces/tabs after `gitdir:` and strips only trailing `\r`/`\n`).
fn parse_gitdir_line(contents: &str) -> Option<&str> {
    let first = contents.lines().next()?;
    let rest = first.strip_prefix("gitdir:")?;
    let trimmed = rest
        .trim_start_matches([' ', '\t'])
        .trim_end_matches(['\r', '\n']);
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Verify Git admin files inside `git_dir` and return whether `git_dir` looks like a real Git
/// repository directory (`HEAD` present alongside `objects` or `commondir`).
fn verify_admin_dir_files(git_dir: &Path, follow_commondir: bool) -> io::Result<bool> {
    trace_unix_symlinks_reject_proc_devfd(git_dir)?;
    let has_head =
        open_regular_admin_file(&git_dir.join("HEAD"), MAX_ADMIN_POINTER_BYTES)?.is_some();
    let commondir_text =
        read_regular_admin_file(&git_dir.join("commondir"), MAX_ADMIN_POINTER_BYTES)?;
    let _ = open_regular_admin_file(&git_dir.join("config"), MAX_ADMIN_CONFIG_BYTES)?;
    let _ = open_regular_admin_file(&git_dir.join("config.worktree"), MAX_ADMIN_CONFIG_BYTES)?;
    let _ = open_regular_admin_file(
        &git_dir.join("info").join("exclude"),
        MAX_ADMIN_CONFIG_BYTES,
    )?;

    let has_commondir = commondir_text
        .as_deref()
        .and_then(|raw| raw.lines().next())
        .is_some_and(|line| !line.trim_end_matches(['\r', '\n']).is_empty());
    if follow_commondir
        && let Some(raw_common) = commondir_text
        && let Some(first_line) = raw_common.lines().next()
        && !first_line.trim_end_matches(['\r', '\n']).is_empty()
    {
        let common_dir = resolve_git_pointer(git_dir, first_line)?;
        let _ = verify_admin_dir_files(&common_dir, false)?;
    }

    let has_objects = git_dir.join("objects").is_dir();
    Ok(has_head && (has_objects || has_commondir))
}

/// Verify Git admin files reachable from `cwd` (or `matched_bare_dir`, when `cwd` itself is the
/// authorized bare repository) before spawning host-side `git`.
pub fn verify_git_admin_files(cwd: &Path, matched_bare_dir: Option<&Path>) -> io::Result<()> {
    if let Some(bare) = matched_bare_dir
        && bare.exists()
    {
        let _ = verify_admin_dir_files(bare, true)?;
        return Ok(());
    }
    if !cwd.exists() {
        return Ok(());
    }
    trace_unix_symlinks_reject_proc_devfd(cwd)?;
    let search_start = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());

    for ancestor in search_start.ancestors() {
        // Check a bare repository (or planted FIFO `HEAD`) directly in `ancestor`.
        if std::fs::symlink_metadata(ancestor.join("HEAD")).is_ok() {
            let is_bare_repo = verify_admin_dir_files(ancestor, true)?;
            if is_bare_repo {
                return Ok(());
            }
        }
        let dot_git = ancestor.join(".git");
        if std::fs::symlink_metadata(&dot_git).is_err() {
            continue;
        }
        trace_unix_symlinks_reject_proc_devfd(&dot_git)?;
        if std::fs::metadata(&dot_git).is_ok_and(|meta| meta.is_dir()) {
            let is_valid_repo = verify_admin_dir_files(&dot_git, true)?;
            if is_valid_repo {
                return Ok(());
            }
            // Empty or decoy `.git/` directory: Git keeps searching parent directories.
            continue;
        }
        let Some(contents) = read_regular_admin_file(&dot_git, MAX_ADMIN_POINTER_BYTES)? else {
            continue;
        };
        if let Some(raw_gitdir) = parse_gitdir_line(&contents) {
            let git_dir = resolve_git_pointer(ancestor, raw_gitdir)?;
            let is_valid_repo = verify_admin_dir_files(&git_dir, true)?;
            if is_valid_repo {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn mkfifo(path: &Path) {
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `c_path` is NUL-terminated and lives for the duration of the syscall.
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", io::Error::last_os_error());
    }

    #[test]
    fn rejects_fifos_in_git_admin_files_without_blocking() {
        // FIFO as `.git`
        let dir = tempfile::tempdir().unwrap();
        mkfifo(&dir.path().join(".git"));
        let err = verify_git_admin_files(dir.path(), None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // FIFO as bare `HEAD` directly in `cwd` (no `.git`)
        let bare = tempfile::tempdir().unwrap();
        mkfifo(&bare.path().join("HEAD"));
        let err = verify_git_admin_files(bare.path(), None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // Empty decoy `.git/` in a subfolder does not hide a FIFO in the parent's `.git/`
        let nested = tempfile::tempdir().unwrap();
        let parent_git = nested.path().join(".git");
        std::fs::create_dir_all(&parent_git).unwrap();
        mkfifo(&parent_git.join("config"));
        let sub = nested.path().join("sub");
        std::fs::create_dir_all(sub.join(".git")).unwrap();
        let err = verify_git_admin_files(&sub, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // Symlinked `cwd` into a repository subfolder checks the real parent repository
        let link_root = tempfile::tempdir().unwrap();
        let link_sub = link_root.path().join("link-to-sub");
        symlink(&sub, &link_sub).unwrap();
        let err = verify_git_admin_files(&link_sub, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // FIFO in each admin file inside `.git/`
        for rel in [
            "HEAD",
            "commondir",
            "config",
            "config.worktree",
            "info/exclude",
        ] {
            let repo = tempfile::tempdir().unwrap();
            let git_dir = repo.path().join(".git");
            std::fs::create_dir_all(git_dir.join("info")).unwrap();
            let target = git_dir.join(rel);
            mkfifo(&target);
            let err = verify_git_admin_files(repo.path(), None).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData, "missed FIFO at {rel}");
        }
    }

    #[test]
    fn rejects_proc_and_dev_fd_symlink_chains_and_preserves_trailing_space_gitdir() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();

        // Direct symlink to /proc/self/environ
        symlink("/proc/self/environ", git_dir.join("config")).unwrap();
        let err = verify_git_admin_files(dir.path(), None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        std::fs::remove_file(git_dir.join("config")).unwrap();

        // Multi-hop symlink chain entering /dev/fd
        symlink("/dev/fd", dir.path().join("fd_link")).unwrap();
        symlink(dir.path().join("fd_link").join("0"), git_dir.join("HEAD")).unwrap();
        let err = verify_git_admin_files(dir.path(), None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // `gitdir:` target with trailing space is preserved (not trimmed away)
        let space_dir = tempfile::tempdir().unwrap();
        let spaced_git = space_dir.path().join("backing ");
        std::fs::create_dir_all(&spaced_git).unwrap();
        mkfifo(&spaced_git.join("HEAD"));
        let wt = space_dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../backing \n").unwrap();
        let err = verify_git_admin_files(&wt, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn rejects_oversized_admin_file_via_fstat() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("HEAD");
        std::fs::write(&file, vec![b'a'; (MAX_ADMIN_POINTER_BYTES + 1) as usize]).unwrap();
        let err = open_regular_admin_file(&file, MAX_ADMIN_POINTER_BYTES).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}
