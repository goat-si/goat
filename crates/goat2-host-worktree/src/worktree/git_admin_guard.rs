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

/// Extract the `gitdir:` target matching Git's `read_gitfile_gently`: starts with `gitdir:`,
/// strips leading ASCII spaces/tabs after the prefix, strips trailing CR/LF, preserves trailing
/// spaces, and rejects embedded newlines.
fn parse_gitdir_line(contents: &str) -> Option<&str> {
    let stripped = contents.trim_end_matches(['\r', '\n']);
    if stripped.contains(['\n', '\r', '\0']) {
        return None;
    }
    let rest = stripped.strip_prefix("gitdir:")?;
    let path = rest.trim_start_matches([' ', '\t']);
    (!path.is_empty()).then_some(path)
}

/// Matches Git's `validate_headref`: a symbolic ref (`ref: ...`) or a 40/64-char hex object ID.
fn is_valid_git_head_contents(contents: &str) -> bool {
    let Some(first_line) = contents.lines().next() else {
        return false;
    };
    let line = first_line.trim_end_matches('\r');
    if let Some(rest) = line.strip_prefix("ref:") {
        let target = rest.trim_start_matches([' ', '\t']);
        return !target.is_empty() && !target.contains('\0');
    }
    let trimmed = line.trim();
    matches!(trimmed.len(), 40 | 64) && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Read `HEAD` safely for repository detection. Returns `Ok(None)` when absent or when `HEAD` is
/// an ordinary directory (e.g. a project folder named `HEAD/` or `head/` on case-insensitive
/// filesystems), while still refusing FIFOs, sockets, devices, oversized files, and forbidden
/// `/proc` or `/dev/fd` symlinks.
fn read_head_for_repo_probe(head_path: &Path) -> io::Result<Option<String>> {
    trace_unix_symlinks_reject_proc_devfd(head_path)?;
    let Ok(sym_meta) = std::fs::symlink_metadata(head_path) else {
        return Ok(None);
    };
    if sym_meta.file_type().is_dir()
        || (sym_meta.file_type().is_symlink()
            && std::fs::metadata(head_path).is_ok_and(|m| m.is_dir()))
    {
        return Ok(None);
    }
    read_regular_admin_file(head_path, MAX_ADMIN_POINTER_BYTES)
}

/// Verify Git admin files inside `git_dir` and return whether `git_dir` qualifies as a valid Git
/// repository directory (valid `HEAD`, plus `objects` and `refs`/`reftable` resolved through
/// `commondir`).
///
/// When `is_bare_candidate` is `true`, `config`, `config.worktree`, and `info/exclude` are only
/// inspected after `git_dir` qualifies as a valid bare Git repository (so an ordinary working
/// tree containing files/folders named `HEAD` or `config/` is never refused).
fn verify_admin_dir_files(
    git_dir: &Path,
    follow_commondir: bool,
    is_bare_candidate: bool,
) -> io::Result<bool> {
    trace_unix_symlinks_reject_proc_devfd(git_dir)?;
    let head_text = read_head_for_repo_probe(&git_dir.join("HEAD"))?;
    let valid_head = head_text.as_deref().is_some_and(is_valid_git_head_contents);

    let commondir_path = git_dir.join("commondir");
    let commondir_text =
        if std::fs::symlink_metadata(&commondir_path).is_ok_and(|m| !m.file_type().is_dir()) {
            read_regular_admin_file(&commondir_path, MAX_ADMIN_POINTER_BYTES)?
        } else {
            None
        };

    let common_dir = if let Some(raw_common) = commondir_text.as_deref()
        && let Some(first_line) = raw_common.lines().next()
        && !first_line.trim_end_matches(['\r', '\n']).is_empty()
    {
        let resolved = resolve_git_pointer(git_dir, first_line)?;
        trace_unix_symlinks_reject_proc_devfd(&resolved)?;
        Some(resolved)
    } else {
        None
    };

    let obj_base = common_dir.as_deref().unwrap_or(git_dir);
    let has_objects = git_dir.join("objects").is_dir() || obj_base.join("objects").is_dir();
    let has_refs = git_dir.join("refs").is_dir()
        || obj_base.join("refs").is_dir()
        || git_dir.join("reftable").is_dir()
        || obj_base.join("reftable").is_dir();
    let is_valid_repo = valid_head && has_objects && has_refs;

    if !is_bare_candidate || is_valid_repo {
        let _ = open_regular_admin_file(&git_dir.join("config"), MAX_ADMIN_CONFIG_BYTES)?;
        let _ = open_regular_admin_file(&git_dir.join("config.worktree"), MAX_ADMIN_CONFIG_BYTES)?;
        let _ = open_regular_admin_file(
            &git_dir.join("info").join("exclude"),
            MAX_ADMIN_CONFIG_BYTES,
        )?;
        if follow_commondir && let Some(common) = common_dir.as_deref() {
            let _ = verify_admin_dir_files(common, false, false)?;
        }
    }

    Ok(is_valid_repo)
}

/// Verify Git admin files reachable from `cwd` (or `matched_bare_dir`, when `cwd` itself is the
/// authorized bare repository) before spawning host-side `git`.
pub fn verify_git_admin_files(cwd: &Path, matched_bare_dir: Option<&Path>) -> io::Result<()> {
    if let Some(bare) = matched_bare_dir
        && bare.exists()
    {
        let _ = verify_admin_dir_files(bare, true, false)?;
        return Ok(());
    }
    if !cwd.exists() {
        return Ok(());
    }
    trace_unix_symlinks_reject_proc_devfd(cwd)?;
    let search_start = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());

    for ancestor in search_start.ancestors() {
        // Match Git's discovery order: check `.git` first, then fall back to bare-repo probing.
        let dot_git = ancestor.join(".git");
        if std::fs::symlink_metadata(&dot_git).is_ok() {
            trace_unix_symlinks_reject_proc_devfd(&dot_git)?;
            if std::fs::metadata(&dot_git).is_ok_and(|meta| meta.is_dir()) {
                if verify_admin_dir_files(&dot_git, true, false)? {
                    return Ok(());
                }
            } else if let Some(contents) =
                read_regular_admin_file(&dot_git, MAX_ADMIN_POINTER_BYTES)?
                && let Some(raw_gitdir) = parse_gitdir_line(&contents)
            {
                let git_dir = resolve_git_pointer(ancestor, raw_gitdir)?;
                if verify_admin_dir_files(&git_dir, true, false)? {
                    return Ok(());
                }
            }
        }

        if std::fs::symlink_metadata(ancestor.join("HEAD")).is_ok()
            && verify_admin_dir_files(ancestor, true, true)?
        {
            return Ok(());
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

    fn init_minimal_git_dir(git_dir: &Path) {
        std::fs::create_dir_all(git_dir.join("objects")).unwrap();
        std::fs::create_dir_all(git_dir.join("refs")).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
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

        // Empty decoy `.git/` or garbage `HEAD` + `objects/` in a subfolder does not hide a FIFO
        // in the parent's `.git/`
        let nested = tempfile::tempdir().unwrap();
        let parent_git = nested.path().join(".git");
        init_minimal_git_dir(&parent_git);
        mkfifo(&parent_git.join("config"));
        let sub = nested.path().join("sub");
        std::fs::create_dir_all(sub.join(".git/objects")).unwrap();
        std::fs::write(sub.join(".git/HEAD"), "not-a-valid-head\n").unwrap();
        let err = verify_git_admin_files(&sub, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // Symlinked `cwd` into a repository subfolder checks the real parent repository
        let link_root = tempfile::tempdir().unwrap();
        let link_sub = link_root.path().join("link-to-sub");
        symlink(&sub, &link_sub).unwrap();
        let err = verify_git_admin_files(&link_sub, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        // Decoy `HEAD` + `objects/` in repo root does not hide a FIFO in `.git/config`
        let decoy_root = tempfile::tempdir().unwrap();
        init_minimal_git_dir(&decoy_root.path().join(".git"));
        mkfifo(&decoy_root.path().join(".git/config"));
        std::fs::create_dir_all(decoy_root.path().join("objects")).unwrap();
        std::fs::write(decoy_root.path().join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let err = verify_git_admin_files(decoy_root.path(), None).unwrap_err();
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
    fn allows_ordinary_repos_with_head_dir_or_head_file_and_config_dir() {
        // Normal repo containing a `HEAD/` directory at its root
        let repo_head_dir = tempfile::tempdir().unwrap();
        init_minimal_git_dir(&repo_head_dir.path().join(".git"));
        std::fs::create_dir_all(repo_head_dir.path().join("HEAD")).unwrap();
        verify_git_admin_files(repo_head_dir.path(), None)
            .expect("normal repo with HEAD/ directory must be allowed");

        // Normal repo containing a regular `HEAD` file and a `config/` directory at its root
        let repo_head_and_config_dir = tempfile::tempdir().unwrap();
        init_minimal_git_dir(&repo_head_and_config_dir.path().join(".git"));
        std::fs::write(repo_head_and_config_dir.path().join("HEAD"), "notes\n").unwrap();
        std::fs::create_dir_all(repo_head_and_config_dir.path().join("config")).unwrap();
        verify_git_admin_files(repo_head_and_config_dir.path(), None)
            .expect("normal repo with HEAD file and config/ directory must be allowed");

        // Non-repo folder with a `HEAD/` directory is also allowed
        let plain_head_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(plain_head_dir.path().join("HEAD")).unwrap();
        verify_git_admin_files(plain_head_dir.path(), None)
            .expect("non-repo directory with HEAD/ folder must be allowed");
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
