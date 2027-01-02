//! Fail-closed path confinement, symlink rejection, git/lock/PID guards, and bounded tree scan
//! helpers backing [`super::disk_gc`].

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use goat2_host_kit::safe_delete::validate_safe_delete_path_with_home;

use super::disk_gc::{DiskGcEnv, DiskGcOutcome};

const MAX_GITFILE_BYTES: usize = 4096;
const MAX_PIDFILE_BYTES: usize = 64;

pub(super) struct CandidateScan {
    pub bytes: u64,
    pub newest_mtime: Option<SystemTime>,
}

pub(super) fn validate_scan_root(
    root: &Path,
    home_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<Option<PathBuf>, (DiskGcOutcome, String)> {
    let meta = match fs::symlink_metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err((
                DiskGcOutcome::RefusedUnsafeRoot,
                format!("cannot inspect scan root: {err}"),
            ));
        }
    };
    if is_symlink_or_reparse(&meta) {
        return Err((
            DiskGcOutcome::RefusedSymlink,
            "scan root must not be a symlink or reparse point".to_owned(),
        ));
    }
    if !meta.is_dir() {
        return Err((
            DiskGcOutcome::RefusedUnsafeRoot,
            "scan root must be a directory".to_owned(),
        ));
    }
    let canon = fs::canonicalize(root).map_err(|err| {
        (
            DiskGcOutcome::RefusedUnsafeRoot,
            format!("cannot canonicalize scan root: {err}"),
        )
    })?;
    if canon.parent().is_none() {
        return Err((
            DiskGcOutcome::RefusedUnsafeRoot,
            "refusing filesystem root as GC scan root".to_owned(),
        ));
    }

    let canon_home = home_dir.map(|h| fs::canonicalize(h).unwrap_or_else(|_| h.to_path_buf()));
    if let Err(err) = validate_safe_delete_path_with_home(&canon, canon_home.as_deref()) {
        return Err((
            DiskGcOutcome::RefusedUnsafeRoot,
            format!("unsafe GC scan root rejected: {err}"),
        ));
    }
    if let Some(ref home) = canon_home
        && (&canon == home || home.starts_with(&canon))
    {
        return Err((
            DiskGcOutcome::RefusedUnsafeRoot,
            "refusing home directory or ancestor as GC scan root".to_owned(),
        ));
    }
    if let Some(data) = data_dir {
        let canon_data = fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
        if canon == canon_data || canon_data.starts_with(&canon) {
            return Err((
                DiskGcOutcome::RefusedUnsafeRoot,
                "refusing live GOAT data directory or ancestor as GC scan root".to_owned(),
            ));
        }
        if let Ok(rel) = canon.strip_prefix(&canon_data) {
            let allowed = rel
                .components()
                .next()
                .and_then(|c| c.as_os_str().to_str())
                .is_some_and(|seg| {
                    matches!(
                        seg,
                        "worktrees" | "tmp" | "temp" | "scratch" | "cache" | "caches"
                    )
                });
            if !allowed {
                return Err((
                    DiskGcOutcome::RefusedUnsafeRoot,
                    "refusing sensitive subdirectory inside live GOAT data directory".to_owned(),
                ));
            }
        }
    }
    if fs::symlink_metadata(canon.join("cards.sqlite")).is_ok()
        || fs::symlink_metadata(canon.join("host.json")).is_ok()
    {
        return Err((
            DiskGcOutcome::RefusedUnsafeRoot,
            "refusing directory containing live GOAT host state (cards.sqlite / host.json)"
                .to_owned(),
        ));
    }
    Ok(Some(canon))
}

pub(super) fn verify_confined_non_symlink(
    raw_root: &Path,
    canon_root: &Path,
    candidate: &Path,
    home_dir: Option<&Path>,
) -> Result<PathBuf, (DiskGcOutcome, String)> {
    let rel = candidate
        .strip_prefix(canon_root)
        .or_else(|_| candidate.strip_prefix(raw_root))
        .map_err(|_| {
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "candidate path is outside configured root".to_owned(),
            )
        })?;
    if rel.as_os_str().is_empty() {
        return Err((
            DiskGcOutcome::RefusedOutsideRoot,
            "refusing to target scan root itself".to_owned(),
        ));
    }

    let mut cursor = canon_root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                cursor.push(part);
                let meta = fs::symlink_metadata(&cursor).map_err(|err| {
                    (
                        DiskGcOutcome::RefusedOutsideRoot,
                        format!("cannot stat path component '{}': {err}", cursor.display()),
                    )
                })?;
                if is_symlink_or_reparse(&meta) {
                    return Err((
                        DiskGcOutcome::RefusedSymlink,
                        format!("refusing symlink component '{}'", cursor.display()),
                    ));
                }
            }
            _ => {
                return Err((
                    DiskGcOutcome::RefusedOutsideRoot,
                    "candidate path contains non-normal component".to_owned(),
                ));
            }
        }
    }

    let canon_candidate = fs::canonicalize(&cursor).map_err(|err| {
        (
            DiskGcOutcome::RefusedOutsideRoot,
            format!("cannot canonicalize candidate: {err}"),
        )
    })?;
    if canon_candidate == canon_root || !canon_candidate.starts_with(canon_root) {
        return Err((
            DiskGcOutcome::RefusedOutsideRoot,
            "canonical candidate escapes configured root".to_owned(),
        ));
    }
    let canon_home = home_dir.map(|h| fs::canonicalize(h).unwrap_or_else(|_| h.to_path_buf()));
    validate_safe_delete_path_with_home(&canon_candidate, canon_home.as_deref()).map_err(
        |err| {
            (
                DiskGcOutcome::RefusedUnsafeRoot,
                format!("unsafe candidate path rejected: {err}"),
            )
        },
    )?;
    Ok(canon_candidate)
}

pub(super) fn validate_artifact_relative_path(
    rel: &Path,
) -> Result<Vec<String>, (DiskGcOutcome, String)> {
    if rel.as_os_str().is_empty() || rel.is_absolute() {
        return Err((
            DiskGcOutcome::RefusedProtectedContent,
            "artifact path must be a non-empty relative path".to_owned(),
        ));
    }
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let Some(s) = seg.to_str() else {
                    return Err((
                        DiskGcOutcome::RefusedProtectedContent,
                        "artifact path contains non-UTF-8 segment".to_owned(),
                    ));
                };
                if s.is_empty() || s == ".git" || is_protected_host_name(s) {
                    return Err((
                        DiskGcOutcome::RefusedProtectedContent,
                        format!("artifact path references protected segment '{s}'"),
                    ));
                }
                parts.push(s.to_owned());
            }
            _ => {
                return Err((
                    DiskGcOutcome::RefusedOutsideRoot,
                    "artifact path cannot contain '.', '..', or root segments".to_owned(),
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err((
            DiskGcOutcome::RefusedProtectedContent,
            "artifact path cannot be empty".to_owned(),
        ));
    }
    Ok(parts)
}

pub(super) fn resolve_relative_non_symlink(
    base: &Path,
    parts: &[String],
) -> Result<Option<PathBuf>, (DiskGcOutcome, String)> {
    let mut cursor = base.to_path_buf();
    for (idx, part) in parts.iter().enumerate() {
        cursor.push(part);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err((
                        DiskGcOutcome::RefusedSymlink,
                        format!("refusing symlink at '{}'", cursor.display()),
                    ));
                }
                if idx + 1 < parts.len() && !meta.is_dir() {
                    return Ok(None);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err((
                    DiskGcOutcome::Failed,
                    format!("cannot inspect '{}': {err}", cursor.display()),
                ));
            }
        }
    }
    Ok(Some(cursor))
}

pub(super) fn verify_git_worktree_safe(
    worktree: &Path,
    env: &dyn DiskGcEnv,
) -> Result<(), (DiskGcOutcome, String)> {
    let dot_git = worktree.join(".git");
    let meta = fs::symlink_metadata(&dot_git).map_err(|_| {
        (
            DiskGcOutcome::RefusedNotWorktree,
            "missing .git marker in worktree".to_owned(),
        )
    })?;
    if is_symlink_or_reparse(&meta) {
        return Err((
            DiskGcOutcome::RefusedSymlink,
            "refusing worktree with symlinked .git".to_owned(),
        ));
    }

    if meta.is_dir() {
        if fs::symlink_metadata(dot_git.join("index.lock")).is_ok() {
            return Err((
                DiskGcOutcome::RefusedLiveLock,
                "active git index.lock present".to_owned(),
            ));
        }
    } else if meta.is_file() {
        let gitdir = parse_gitdir_file(&dot_git, worktree)?;
        if fs::symlink_metadata(gitdir.join("index.lock")).is_ok() {
            return Err((
                DiskGcOutcome::RefusedLiveLock,
                "active linked gitdir index.lock present".to_owned(),
            ));
        }
    } else {
        return Err((
            DiskGcOutcome::RefusedNotWorktree,
            "unsupported .git entry type".to_owned(),
        ));
    }

    check_dir_locks_and_pids(worktree, env)?;

    match env.is_git_worktree_dirty(worktree) {
        Ok(false) => Ok(()),
        Ok(true) => Err((
            DiskGcOutcome::RefusedDirtyWorktree,
            "worktree has uncommitted or untracked changes".to_owned(),
        )),
        Err(err) => Err((
            DiskGcOutcome::RefusedDirtyWorktree,
            format!("refusing worktree because git cleanliness could not be verified: {err}"),
        )),
    }
}

fn parse_gitdir_file(dot_git: &Path, worktree: &Path) -> Result<PathBuf, (DiskGcOutcome, String)> {
    let mut file = fs::File::open(dot_git).map_err(|err| {
        (
            DiskGcOutcome::RefusedNotWorktree,
            format!("cannot read .git file: {err}"),
        )
    })?;
    let mut buf = Vec::new();
    file.by_ref()
        .take((MAX_GITFILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| {
            (
                DiskGcOutcome::RefusedNotWorktree,
                format!("cannot read .git file: {err}"),
            )
        })?;
    if buf.len() > MAX_GITFILE_BYTES {
        return Err((
            DiskGcOutcome::RefusedNotWorktree,
            ".git file exceeds maximum expected size".to_owned(),
        ));
    }
    let text = String::from_utf8(buf).map_err(|_| {
        (
            DiskGcOutcome::RefusedNotWorktree,
            ".git file is not valid UTF-8".to_owned(),
        )
    })?;
    let raw_target = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                DiskGcOutcome::RefusedNotWorktree,
                "malformed .git gitdir pointer".to_owned(),
            )
        })?;
    let target = PathBuf::from(raw_target);
    Ok(if target.is_absolute() {
        target
    } else {
        worktree.join(target)
    })
}

pub(super) fn check_dir_locks_and_pids(
    dir: &Path,
    env: &dyn DiskGcEnv,
) -> Result<(), (DiskGcOutcome, String)> {
    let meta = fs::symlink_metadata(dir).map_err(|err| {
        (
            DiskGcOutcome::Failed,
            format!("cannot stat directory '{}': {err}", dir.display()),
        )
    })?;
    if !meta.is_dir() {
        return Ok(());
    }
    let entries = sorted_dir_entries(dir).map_err(|err| {
        (
            DiskGcOutcome::Failed,
            format!("cannot list '{}': {err}", dir.display()),
        )
    })?;
    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        check_entry_lock_or_pid(&path, name, env)?;
    }
    Ok(())
}

fn check_entry_lock_or_pid(
    path: &Path,
    name: &str,
    env: &dyn DiskGcEnv,
) -> Result<(), (DiskGcOutcome, String)> {
    let lower = name.to_ascii_lowercase();
    if lower == ".pid" || lower.ends_with(".pid") {
        let pid = read_pid_file(path).map_err(|reason| (DiskGcOutcome::RefusedLivePid, reason))?;
        if env.is_pid_alive(pid) {
            return Err((
                DiskGcOutcome::RefusedLivePid,
                format!("live PID {pid} referenced by '{name}'"),
            ));
        }
        return Ok(());
    }
    if lower == ".cargo-lock" {
        if env.is_file_locked(path) {
            return Err((
                DiskGcOutcome::RefusedLiveLock,
                "active Cargo lock held on '.cargo-lock'".to_owned(),
            ));
        }
        return Ok(());
    }
    if lower == ".lock" || lower.ends_with(".lock") {
        return Err((
            DiskGcOutcome::RefusedLiveLock,
            format!("lock file '{name}' present (fail-closed)"),
        ));
    }
    Ok(())
}

fn read_pid_file(path: &Path) -> Result<u32, String> {
    let meta = fs::symlink_metadata(path).map_err(|err| format!("cannot stat PID file: {err}"))?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err("PID marker is not a regular file (fail-closed)".to_owned());
    }
    let mut file = fs::File::open(path).map_err(|err| format!("cannot open PID file: {err}"))?;
    let mut buf = Vec::new();
    file.by_ref()
        .take((MAX_PIDFILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("cannot read PID file: {err}"))?;
    if buf.len() > MAX_PIDFILE_BYTES {
        return Err("PID file exceeds expected size (fail-closed)".to_owned());
    }
    let text =
        String::from_utf8(buf).map_err(|_| "PID file is not UTF-8 (fail-closed)".to_owned())?;
    let token = text
        .split_whitespace()
        .next()
        .ok_or_else(|| "empty PID file (fail-closed)".to_owned())?;
    token
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0)
        .ok_or_else(|| format!("unparseable PID '{token}' (fail-closed)"))
}

pub(super) fn scan_candidate_tree(
    candidate: &Path,
    boundary_root: &Path,
    max_depth: usize,
    max_entries: usize,
    forbid_git_checkout: bool,
    env: &dyn DiskGcEnv,
) -> Result<CandidateScan, (DiskGcOutcome, String)> {
    let top_meta = fs::symlink_metadata(candidate).map_err(|err| {
        (
            DiskGcOutcome::Failed,
            format!("cannot stat candidate: {err}"),
        )
    })?;
    if is_symlink_or_reparse(&top_meta) {
        return Err((
            DiskGcOutcome::RefusedSymlink,
            "refusing symlink candidate".to_owned(),
        ));
    }

    let mut total_bytes = if top_meta.is_file() {
        top_meta.len()
    } else {
        0
    };
    let mut newest_mtime = top_meta.modified().ok();
    if !top_meta.is_dir() {
        return Ok(CandidateScan {
            bytes: total_bytes,
            newest_mtime,
        });
    }

    let mut visited = 0usize;
    let mut stack = vec![(candidate.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|err| {
            (
                DiskGcOutcome::Failed,
                format!("cannot read '{}': {err}", dir.display()),
            )
        })?;
        for entry in entries {
            visited += 1;
            if visited > max_entries {
                return Err((
                    DiskGcOutcome::RefusedScanLimitExceeded,
                    format!("candidate exceeds max scan entries ({max_entries})"),
                ));
            }
            let entry = entry.map_err(|err| {
                (
                    DiskGcOutcome::Failed,
                    format!("directory entry read failed: {err}"),
                )
            })?;
            let child = entry.path();
            let meta = fs::symlink_metadata(&child).map_err(|err| {
                (
                    DiskGcOutcome::Failed,
                    format!("cannot stat '{}': {err}", child.display()),
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if forbid_git_checkout && name == ".git" {
                return Err((
                    DiskGcOutcome::RefusedProtectedContent,
                    "refusing git checkout inside scratch root".to_owned(),
                ));
            }
            if is_protected_host_name(&name) {
                return Err((
                    DiskGcOutcome::RefusedProtectedContent,
                    format!("refusing candidate containing protected host file '{name}'"),
                ));
            }
            if is_symlink_or_reparse(&meta) {
                if symlink_escapes_root(&child, boundary_root) {
                    return Err((
                        DiskGcOutcome::RefusedSymlink,
                        format!("refusing symlink escaping root at '{}'", child.display()),
                    ));
                }
                continue;
            }
            check_entry_lock_or_pid(&child, &name, env)?;

            if let Ok(modified) = meta.modified() {
                newest_mtime = Some(newest_mtime.map_or(modified, |prev| prev.max(modified)));
            }
            if meta.is_dir() {
                if depth >= max_depth {
                    return Err((
                        DiskGcOutcome::RefusedScanLimitExceeded,
                        format!("candidate exceeds max scan depth ({max_depth})"),
                    ));
                }
                stack.push((child, depth + 1));
            } else if meta.is_file() {
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }

    Ok(CandidateScan {
        bytes: total_bytes,
        newest_mtime,
    })
}

fn symlink_escapes_root(link: &Path, boundary_root: &Path) -> bool {
    let Ok(target) = fs::read_link(link) else {
        return true;
    };
    let joined = if target.is_absolute() {
        target
    } else if let Some(parent) = link.parent() {
        parent.join(target)
    } else {
        return true;
    };
    match fs::canonicalize(&joined) {
        Ok(canon_target) => !canon_target.starts_with(boundary_root),
        Err(_) => !lexically_normalize(&joined).starts_with(boundary_root),
    }
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

pub(super) fn canonicalize_active_set(paths: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for path in paths {
        out.insert(lexically_normalize(path));
        if let Ok(canon) = fs::canonicalize(path) {
            out.insert(canon);
        }
    }
    out
}

pub(super) fn matches_active_worktree(candidate: &Path, active_set: &BTreeSet<PathBuf>) -> bool {
    if active_set.is_empty() {
        return false;
    }
    let normalized = lexically_normalize(candidate);
    active_set.iter().any(|active| {
        &normalized == active || normalized.starts_with(active) || active.starts_with(&normalized)
    })
}

fn is_protected_host_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "cards.sqlite"
            | "cards.sqlite-wal"
            | "cards.sqlite-shm"
            | "search.sqlite"
            | "search.sqlite-wal"
            | "search.sqlite-shm"
            | "host.json"
            | "goat.jsonl"
            | "card.json"
    )
}

pub(super) fn sorted_dir_entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    out.sort();
    Ok(out)
}

#[cfg(windows)]
pub(super) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
pub(super) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

pub(super) fn os_is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
            return true;
        };
        // SAFETY: `kill(pid, 0)` performs a signal-free process existence probe only.
        if unsafe { libc::kill(raw_pid, 0) } == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: `OpenProcess` + `GetExitCodeProcess` + `CloseHandle` inspect process liveness.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return io::Error::last_os_error().raw_os_error()
                    == Some(ERROR_ACCESS_DENIED as i32);
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            let _ = CloseHandle(handle);
            ok == 0 || exit_code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

#[cfg(unix)]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    match file {
        Ok(file) => {
            // SAFETY: `file` owns the valid descriptor for the duration of the non-blocking flock.
            let locked =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
            if !locked {
                // SAFETY: releases the temporary probe lock before closing.
                let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            }
            locked
        }
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

#[cfg(windows)]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    match fs::OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(_) => false,
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
