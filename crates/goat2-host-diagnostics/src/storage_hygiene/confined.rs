//! Removes one stale entry through handles on its verified folder: moved aside, checked whole, and only
//! then unlinked. Anything unexpected puts it back.

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::time::Instant;
use std::time::{Duration, SystemTime};

#[cfg(unix)]
use super::{MAX_HYGIENE_ENTRIES, MAX_HYGIENE_VERIFY_TIMEOUT};
#[cfg(unix)]
use crate::storage_breakdown::is_protected_artifact_name;

#[cfg(unix)]
const MAX_HYGIENE_UNLINK_DEPTH: usize = 9;

#[cfg(all(test, unix))]
pub(super) type PreRenameHook = Box<dyn FnMut(&Path, &str)>;

#[cfg(all(test, unix))]
pub(super) type PostRenameHook = Box<dyn FnMut(&Path, &str, &str)>;

#[cfg(all(test, unix))]
thread_local! {
    pub(super) static TEST_PRE_RENAME_HOOK: std::cell::RefCell<Option<PreRenameHook>> =
        std::cell::RefCell::new(None);
    pub(super) static TEST_POST_RENAME_HOOK: std::cell::RefCell<Option<PostRenameHook>> =
        std::cell::RefCell::new(None);
}

#[cfg(unix)]
fn map_cleanup_outcome(outcome: crate::storage_breakdown::CleanupOutcome) -> &'static str {
    use crate::storage_breakdown::CleanupOutcome;
    match outcome {
        CleanupOutcome::SkippedMissing => "skipped_missing",
        CleanupOutcome::Failed => "failed",
        CleanupOutcome::RefusedUnsupportedPlatform => "refused_unsupported_platform",
        _ => "refused_unsafe",
    }
}

#[cfg(unix)]
fn map_hygiene_open_error(err: io::Error) -> (&'static str, String) {
    let (outcome, reason) = crate::storage_breakdown::unix_cleanup::map_open_error(err);
    (map_cleanup_outcome(outcome), reason)
}

#[cfg(unix)]
fn unix_mtime_system_time(st: &libc::stat) -> Result<SystemTime, (&'static str, String)> {
    unix_system_time(st.st_mtime, st.st_mtime_nsec, "mtime")
}

#[cfg(unix)]
fn unix_ctime_system_time(st: &libc::stat) -> Result<SystemTime, (&'static str, String)> {
    unix_system_time(st.st_ctime, st.st_ctime_nsec, "ctime")
}

/// The time of a stat stamp; one before the epoch or with impossible nanoseconds is refused.
#[cfg(unix)]
fn unix_system_time(
    secs: impl TryInto<u64>,
    nsecs: impl TryInto<u32>,
    label: &str,
) -> Result<SystemTime, (&'static str, String)> {
    match (secs.try_into(), nsecs.try_into()) {
        (Ok(secs), Ok(nsecs)) if nsecs < 1_000_000_000 => {
            Ok(SystemTime::UNIX_EPOCH + Duration::new(secs, nsecs))
        }
        _ => Err((
            "refused_unsafe",
            format!("entry has invalid or pre-epoch {label} (fail-closed)"),
        )),
    }
}

#[cfg(unix)]
fn verify_strictly_stale(
    stamp: SystemTime,
    cutoff: Duration,
    now: SystemTime,
    label: &str,
) -> Result<(), (&'static str, String)> {
    let Ok(age) = now.duration_since(stamp) else {
        return Err((
            "refused_unsafe",
            format!("refusing entry with future {label} timestamp (fail-closed)"),
        ));
    };
    if age <= cutoff {
        return Err((
            "refused_unsafe",
            format!("refusing active or fresh entry ({label} age <= cutoff)"),
        ));
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn verify_node_staleness(
    depth: usize,
    node_mtime: SystemTime,
    node_ctime: SystemTime,
    pre_rename_ctime: SystemTime,
    cutoff: Duration,
    now: SystemTime,
) -> Result<(), (&'static str, String)> {
    verify_strictly_stale(node_mtime, cutoff, now, "mtime")?;
    if depth == 0 {
        // POSIX `renameat` updates `st_ctime` of the quarantined root inode itself to current
        // wall-clock time; verify `pre_rename_ctime` at depth 0 and live `st_ctime` on descendants.
        verify_strictly_stale(pre_rename_ctime, cutoff, now, "pre-quarantine ctime")?;
    } else {
        verify_strictly_stale(node_ctime, cutoff, now, "ctime")?;
    }
    Ok(())
}

#[cfg(unix)]
struct HygieneVerifyContext<'a> {
    boundary: &'a crate::storage_breakdown::unix::MountBoundary,
    cutoff: Duration,
    now: SystemTime,
    pre_rename_ctime: SystemTime,
}

#[cfg(unix)]
struct HygieneVerifyState {
    visited: usize,
    bytes: u64,
    deadline: Instant,
}

#[cfg(unix)]
fn verify_hygiene_subtree_confined(
    parent_fd: libc::c_int,
    name: &std::ffi::CStr,
    ctx: &HygieneVerifyContext<'_>,
    depth: usize,
    state: &mut HygieneVerifyState,
) -> Result<(), (&'static str, String)> {
    use crate::storage_breakdown::unix::{
        fstat_fd, open_confined, read_dir_entries, stat_child_confined,
    };
    use crate::storage_breakdown::unix_cleanup::check_flock_unlocked;
    use std::os::fd::AsRawFd;

    if depth > MAX_HYGIENE_UNLINK_DEPTH {
        return Err((
            "refused_unsafe",
            format!("target exceeds max hygiene depth ({MAX_HYGIENE_UNLINK_DEPTH})"),
        ));
    }
    if state.visited >= MAX_HYGIENE_ENTRIES || Instant::now() >= state.deadline {
        return Err((
            "refused_unsafe",
            "post-quarantine verification hit entry or time cap (fail-closed)".to_owned(),
        ));
    }
    state.visited += 1;

    let st = stat_child_confined(parent_fd, name, ctx.boundary).map_err(map_hygiene_open_error)?;
    let ftype = st.st_mode & libc::S_IFMT;
    if ftype == libc::S_IFLNK {
        return Err((
            "refused_unsafe",
            "refusing symlink inside quarantined hygiene target".to_owned(),
        ));
    }
    if ftype != libc::S_IFREG && ftype != libc::S_IFDIR {
        return Err((
            "refused_unsafe",
            "refusing special file inside quarantined hygiene target".to_owned(),
        ));
    }

    let mtime = unix_mtime_system_time(&st)?;
    let ctime = unix_ctime_system_time(&st)?;
    verify_node_staleness(
        depth,
        mtime,
        ctime,
        ctx.pre_rename_ctime,
        ctx.cutoff,
        ctx.now,
    )?;

    check_flock_unlocked(parent_fd, name, &st, ctx.boundary)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;

    if ftype == libc::S_IFREG {
        state.bytes = state.bytes.saturating_add(st.st_size.max(0) as u64);
        return Ok(());
    }

    let dir_fd = open_confined(
        parent_fd,
        name,
        libc::O_RDONLY | libc::O_DIRECTORY,
        ctx.boundary,
    )
    .map_err(map_hygiene_open_error)?;
    let opened_st = fstat_fd(dir_fd.as_raw_fd())
        .map_err(|e| ("failed", format!("fstat quarantined dir failed: {e}")))?;
    if opened_st.st_ino != st.st_ino || opened_st.st_dev != ctx.boundary.device {
        return Err((
            "refused_unsafe",
            "quarantined directory identity changed during verification (TOCTOU detected)"
                .to_owned(),
        ));
    }

    let children = read_dir_entries(dir_fd.as_raw_fd()).map_err(|e| {
        (
            "refused_unsafe",
            format!("readdir failed (fail-closed): {e}"),
        )
    })?;
    for child in children {
        let child_str = child.to_string_lossy();
        if is_protected_artifact_name(&child_str) {
            return Err((
                "refused_unsafe",
                format!("refusing directory containing protected artifact '{child_str}'"),
            ));
        }
        verify_hygiene_subtree_confined(dir_fd.as_raw_fd(), &child, ctx, depth + 1, state)?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn remove_entry_confined(
    _validated_cache_root: &Path,
    _sub_name: &str,
    _validated_sub_root: &Path,
    _entry_name: &str,
    _cutoff: Duration,
    _now: SystemTime,
) -> Result<u64, (&'static str, String)> {
    Err((
        "refused_unsupported_platform",
        "dirfd-confined reclaim is only supported on Unix; remove manually after review".to_owned(),
    ))
}

#[cfg(unix)]
pub(super) fn remove_entry_confined(
    validated_cache_root: &Path,
    sub_name: &str,
    validated_sub_root: &Path,
    entry_name: &str,
    cutoff: Duration,
    now: SystemTime,
) -> Result<u64, (&'static str, String)> {
    use crate::storage_breakdown::unix::{
        fstat_fd, open_confined, open_verified_root, stat_child_confined,
    };
    use crate::storage_breakdown::unix_cleanup::{
        check_flock_unlocked, restore_quarantined_non_destructively, unlink_confined_tree,
    };
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    if entry_name.is_empty()
        || entry_name == "."
        || entry_name == ".."
        || entry_name.contains('/')
        || entry_name.contains('\0')
        || is_protected_artifact_name(entry_name)
    {
        return Err((
            "refused_unsafe",
            "invalid or protected entry name".to_owned(),
        ));
    }

    let sub_c = CString::new(sub_name.as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid sub-root name".to_owned()))?;
    let name_c = CString::new(entry_name.as_bytes())
        .map_err(|_| ("refused_unsafe", "invalid entry name".to_owned()))?;

    // Open cache_root verified against canonicalize (st_dev, st_ino) + macOS fstatfs MountIdentity.
    let (cache_fd, boundary, opened_canon) = open_verified_root(validated_cache_root)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;
    if opened_canon != validated_cache_root {
        return Err((
            "refused_unsafe",
            "cache root canonical path changed during open (TOCTOU detected)".to_owned(),
        ));
    }

    // Descend into `scratch` / `derived` via open_confined (Linux openat2 RESOLVE_NO_XDEV |
    // RESOLVE_NO_SYMLINKS without downgrade; macOS O_NOFOLLOW + fstatfs MountIdentity).
    let sub_fd = match open_confined(
        cache_fd.as_raw_fd(),
        &sub_c,
        libc::O_RDONLY | libc::O_DIRECTORY,
        &boundary,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            if e.raw_os_error() == Some(libc::ENOTDIR)
                && let Ok(st) = stat_child_confined(cache_fd.as_raw_fd(), &sub_c, &boundary)
                && (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
            {
                return Err((
                    "refused_unsafe",
                    format!("refusing symlink sub-root '{sub_name}'"),
                ));
            }
            return Err(map_hygiene_open_error(e));
        }
    };

    let sub_meta = fs::symlink_metadata(validated_sub_root).map_err(|e| {
        (
            "refused_unsafe",
            format!("cannot stat validated sub-root: {e}"),
        )
    })?;
    let opened_sub_st = fstat_fd(sub_fd.as_raw_fd())
        .map_err(|e| ("refused_unsafe", format!("fstat sub-root failed: {e}")))?;
    if opened_sub_st.st_dev as u64 != sub_meta.dev()
        || opened_sub_st.st_ino as u64 != sub_meta.ino()
    {
        return Err((
            "refused_unsafe",
            "sub-root identity changed during open (TOCTOU detected)".to_owned(),
        ));
    }

    // Pre-quarantine confined stat: rejects symlinks, cross-device/bind mounts, special files,
    // and unavailable openat2 before touching the entry.
    let pre_st = stat_child_confined(sub_fd.as_raw_fd(), &name_c, &boundary)
        .map_err(map_hygiene_open_error)?;
    let pre_ftype = pre_st.st_mode & libc::S_IFMT;
    if pre_ftype == libc::S_IFLNK {
        return Err((
            "refused_unsafe",
            "refusing to delete symlink entry".to_owned(),
        ));
    }
    if pre_ftype != libc::S_IFREG && pre_ftype != libc::S_IFDIR {
        return Err((
            "refused_unsafe",
            "refusing to delete special file entry".to_owned(),
        ));
    }

    let pre_mtime = unix_mtime_system_time(&pre_st)?;
    let pre_ctime = unix_ctime_system_time(&pre_st)?;
    verify_strictly_stale(pre_mtime, cutoff, now, "pre-quarantine mtime")?;
    verify_strictly_stale(pre_ctime, cutoff, now, "pre-quarantine ctime")?;

    // Best-effort pre-quarantine flock check avoids briefly displacing an actively flocked leaf
    // (authoritative recursive flock check also runs post-quarantine).
    check_flock_unlocked(sub_fd.as_raw_fd(), &name_c, &pre_st, &boundary)
        .map_err(|(outcome, reason)| (map_cleanup_outcome(outcome), reason))?;

    #[cfg(test)]
    TEST_PRE_RENAME_HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(validated_sub_root, entry_name);
        }
    });

    // Quarantine inside the exact same verified sub_fd via renameat before verification & unlink.
    let quarantine = format!(
        ".goat2-reclaim-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let quarantine_c = CString::new(quarantine.as_bytes())
        .map_err(|_| ("failed", "quarantine name error".to_owned()))?;
    // SAFETY: `sub_fd` is an open verified directory fd and both names are NUL-terminated.
    if unsafe {
        libc::renameat(
            sub_fd.as_raw_fd(),
            name_c.as_ptr(),
            sub_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
        )
    } != 0
    {
        let err = io::Error::last_os_error();
        let outcome = if err.kind() == io::ErrorKind::NotFound {
            "skipped_missing"
        } else {
            "failed"
        };
        return Err((outcome, format!("quarantine rename failed: {err}")));
    }

    #[cfg(test)]
    TEST_POST_RENAME_HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(validated_sub_root, entry_name, &quarantine);
        }
    });

    // Determine the quarantined entry's true directory bit via fstatat(AT_SYMLINK_NOFOLLOW) so
    // non-destructive restore uses the right primitive even if `stat_child_confined` returns ELOOP/EXDEV.
    // SAFETY: `libc::stat` is plain-old-data and zero-initialization is valid before `fstatat`.
    let mut raw_q_st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `sub_fd` is a valid open directory fd, `quarantine_c` is NUL-terminated, and
    // `raw_q_st` is a valid out-pointer.
    let q_is_dir = if unsafe {
        libc::fstatat(
            sub_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
            &mut raw_q_st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        (raw_q_st.st_mode & libc::S_IFMT) == libc::S_IFDIR
    } else {
        pre_ftype == libc::S_IFDIR
    };

    // Post-quarantine full dirfd verification before ANY unlink.
    let verify_result = (|| -> Result<u64, (&'static str, String)> {
        let q_st = stat_child_confined(sub_fd.as_raw_fd(), &quarantine_c, &boundary)
            .map_err(map_hygiene_open_error)?;
        let q_ftype = q_st.st_mode & libc::S_IFMT;
        if q_st.st_dev != pre_st.st_dev || q_st.st_ino != pre_st.st_ino || q_ftype != pre_ftype {
            return Err((
                "refused_unsafe",
                "entry identity changed before quarantine rename (TOCTOU detected)".to_owned(),
            ));
        }

        let ctx = HygieneVerifyContext {
            boundary: &boundary,
            cutoff,
            now,
            pre_rename_ctime: pre_ctime,
        };
        let mut state = HygieneVerifyState {
            visited: 0,
            bytes: 0,
            deadline: Instant::now() + MAX_HYGIENE_VERIFY_TIMEOUT,
        };
        verify_hygiene_subtree_confined(sub_fd.as_raw_fd(), &quarantine_c, &ctx, 0, &mut state)?;
        Ok(state.bytes)
    })();

    let verified_bytes = match verify_result {
        Ok(bytes) => bytes,
        Err((outcome, mut reason)) => {
            if let Some(preserved) = restore_quarantined_non_destructively(
                sub_fd.as_raw_fd(),
                &quarantine_c,
                &name_c,
                q_is_dir,
            ) {
                reason.push_str(&format!(
                    " (original path occupied; preserved quarantined entry as '{preserved}')"
                ));
            }
            return Err((outcome, reason));
        }
    };

    // Only unlink bottom-up via confined unlinkat AFTER post-quarantine verification succeeds.
    unlink_confined_tree(
        sub_fd.as_raw_fd(),
        &quarantine_c,
        &boundary,
        0,
        MAX_HYGIENE_UNLINK_DEPTH,
    )
    .map_err(|err| ("failed", err))?;

    Ok(verified_bytes)
}
