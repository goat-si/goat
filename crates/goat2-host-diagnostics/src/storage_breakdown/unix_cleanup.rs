//! Unix TOCTOU-safe bounded cleanup built on `unix.rs` confined dirfd primitives.
//!
//! Quarantines the leaf via `renameat` inside `parent_fd`, re-validates the entire quarantined
//! subtree via confined dirfd traversal (including non-blocking `flock(LOCK_EX | LOCK_NB)` on
//! every regular file and directory), restores non-destructively (`linkat` / `renameat2` /
//! `renameatx_np` / `.storage-kept-*` fallback) on any pre-unlink refusal, and unlinks bottom-up
//! via `unlinkat`.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::AsRawFd;
#[cfg(test)]
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use super::unix::{
    MountBoundary, fstat_fd, open_confined, open_verified_root, read_dir_entries,
    stat_child_confined,
};
use super::{
    CleanupItemReport, CleanupOutcome, CleanupScope, RemainingBudget, StorageBreakdownService,
    is_protected_artifact_name, matches_active_thread_component, validate_external_cache_root,
};

struct VerifiedSubtree {
    bytes: u64,
    files: usize,
    dirs: usize,
}

pub(crate) fn check_flock_unlocked(
    parent_fd: libc::c_int,
    name: &CStr,
    expected_st: &libc::stat,
    boundary: &MountBoundary,
) -> Result<(), (CleanupOutcome, String)> {
    let fd = open_confined(parent_fd, name, libc::O_RDONLY | libc::O_NONBLOCK, boundary)
        .map_err(map_open_error)?;
    let opened_st = fstat_fd(fd.as_raw_fd()).map_err(|e| {
        (
            CleanupOutcome::Failed,
            format!("fstat for flock failed: {e}"),
        )
    })?;
    if opened_st.st_dev != expected_st.st_dev || opened_st.st_ino != expected_st.st_ino {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "entry identity changed before lock check (TOCTOU detected)".to_owned(),
        ));
    }
    // SAFETY: `fd` is a valid open descriptor on a verified regular file or directory.
    if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock {
            return Err((
                CleanupOutcome::RefusedActiveOrLocked,
                "refusing entry held by an active OS file lock (flock)".to_owned(),
            ));
        }
        return Err((
            CleanupOutcome::RefusedActiveOrLocked,
            format!("cannot verify lock status safely (fail-closed): {err}"),
        ));
    }
    // SAFETY: unlock before closing `fd`.
    unsafe {
        libc::flock(fd.as_raw_fd(), libc::LOCK_UN);
    }
    Ok(())
}

pub(crate) fn map_open_error(err: io::Error) -> (CleanupOutcome, String) {
    match err.raw_os_error() {
        Some(libc::ENOENT) => (
            CleanupOutcome::SkippedMissing,
            format!("target missing: {err}"),
        ),
        Some(libc::ELOOP) => (
            CleanupOutcome::RefusedSymlinkOrReparse,
            format!("refusing symlink encountered during confined traversal: {err}"),
        ),
        Some(libc::EXDEV) => (
            CleanupOutcome::RefusedCrossDeviceOrMount,
            format!("refusing cross-device or bind-mount boundary: {err}"),
        ),
        Some(libc::ENOSYS) | Some(libc::EPERM) => (
            CleanupOutcome::RefusedCrossDeviceOrMount,
            format!("kernel confined-open guard unavailable (fail-closed): {err}"),
        ),
        _ => (
            CleanupOutcome::Failed,
            format!("confined open failed: {err}"),
        ),
    }
}

fn verify_subtree_confined(
    parent_fd: libc::c_int,
    name: &CStr,
    boundary: &MountBoundary,
    budget: RemainingBudget,
    normalized_active: &BTreeSet<String>,
    depth: usize,
    acc: &mut VerifiedSubtree,
) -> Result<(), (CleanupOutcome, String)> {
    if depth > budget.max_depth {
        return Err((
            CleanupOutcome::SkippedBudgetExceeded,
            format!("target exceeds max_depth ({})", budget.max_depth),
        ));
    }
    let st = stat_child_confined(parent_fd, name, boundary).map_err(map_open_error)?;
    let ftype = st.st_mode & libc::S_IFMT;
    match ftype {
        libc::S_IFLNK => Err((
            CleanupOutcome::RefusedSymlinkOrReparse,
            "refusing symlink inside cleanup target".to_owned(),
        )),
        libc::S_IFREG => {
            check_flock_unlocked(parent_fd, name, &st, boundary)?;
            let size = st.st_size.max(0) as u64;
            acc.files = acc.files.saturating_add(1);
            acc.bytes = acc.bytes.saturating_add(size);
            let total_entries = acc.files.saturating_add(acc.dirs);
            if total_entries > budget.entries
                || acc.files > budget.files
                || acc.bytes > budget.bytes
            {
                return Err((
                    CleanupOutcome::SkippedBudgetExceeded,
                    "target exceeds bounded cleanup limits (max_entries/max_files/max_bytes)"
                        .to_owned(),
                ));
            }
            Ok(())
        }
        libc::S_IFDIR => {
            check_flock_unlocked(parent_fd, name, &st, boundary)?;
            acc.dirs = acc.dirs.saturating_add(1);
            if acc.files.saturating_add(acc.dirs) > budget.entries {
                return Err((
                    CleanupOutcome::SkippedBudgetExceeded,
                    "target exceeds bounded cleanup max_entries limit".to_owned(),
                ));
            }
            let dir_fd = open_confined(
                parent_fd,
                name,
                libc::O_RDONLY | libc::O_DIRECTORY,
                boundary,
            )
            .map_err(map_open_error)?;
            let opened_st = fstat_fd(dir_fd.as_raw_fd())
                .map_err(|e| (CleanupOutcome::Failed, format!("fstat dir failed: {e}")))?;
            if opened_st.st_ino != st.st_ino || opened_st.st_dev != boundary.device {
                return Err((
                    CleanupOutcome::RefusedOutsideBoundary,
                    "directory identity changed during verification".to_owned(),
                ));
            }
            let children = read_dir_entries(dir_fd.as_raw_fd())
                .map_err(|e| (CleanupOutcome::Failed, format!("readdir failed: {e}")))?;
            for child in children {
                let child_str = child.to_string_lossy();
                if is_protected_artifact_name(&child_str) {
                    return Err((
                        CleanupOutcome::RefusedActiveOrLocked,
                        format!("refusing directory containing protected artifact '{child_str}'"),
                    ));
                }
                if matches_active_thread_component(&child_str, normalized_active) {
                    return Err((
                        CleanupOutcome::RefusedActiveOrLocked,
                        format!(
                            "refusing directory containing active thread artifact '{child_str}'"
                        ),
                    ));
                }
                verify_subtree_confined(
                    dir_fd.as_raw_fd(),
                    &child,
                    boundary,
                    budget,
                    normalized_active,
                    depth + 1,
                    acc,
                )?;
            }
            Ok(())
        }
        _ => Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing non-regular, non-directory special file".to_owned(),
        )),
    }
}

/// Non-destructive restore of a quarantined entry back to `leaf` inside `parent_fd`.
/// Never overwrites a newly created sibling at `leaf`: falls back to `.storage-kept-<uuid>`.
pub(crate) fn restore_quarantined_non_destructively(
    parent_fd: libc::c_int,
    quarantine: &CStr,
    leaf: &CStr,
    is_dir: bool,
) -> Option<String> {
    if !is_dir {
        // SAFETY: `parent_fd` is valid; `linkat` fails with EEXIST if `leaf` was recreated.
        let linked =
            unsafe { libc::linkat(parent_fd, quarantine.as_ptr(), parent_fd, leaf.as_ptr(), 0) };
        if linked == 0 {
            // SAFETY: remove temporary quarantine link only after `linkat` succeeded.
            let _ = unsafe { libc::unlinkat(parent_fd, quarantine.as_ptr(), 0) };
            return None;
        }
    } else {
        #[cfg(target_os = "linux")]
        {
            const RENAME_NOREPLACE: libc::c_uint = 1;
            // SAFETY: `SYS_renameat2` with `RENAME_NOREPLACE` fails with EEXIST, never overwrites.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    parent_fd,
                    quarantine.as_ptr(),
                    parent_fd,
                    leaf.as_ptr(),
                    RENAME_NOREPLACE,
                )
            };
            if rc == 0 {
                return None;
            }
        }
        #[cfg(target_os = "macos")]
        {
            const RENAME_EXCL: libc::c_uint = 0x0000_0004;
            unsafe extern "C" {
                fn renameatx_np(
                    fromfd: libc::c_int,
                    from: *const libc::c_char,
                    tofd: libc::c_int,
                    to: *const libc::c_char,
                    flags: libc::c_uint,
                ) -> libc::c_int;
            }
            // SAFETY: `renameatx_np` with `RENAME_EXCL` fails with EEXIST, never overwrites.
            let rc = unsafe {
                renameatx_np(
                    parent_fd,
                    quarantine.as_ptr(),
                    parent_fd,
                    leaf.as_ptr(),
                    RENAME_EXCL,
                )
            };
            if rc == 0 {
                return None;
            }
        }
    }

    // `leaf` now exists or atomic no-replace restore was unavailable: preserve under a unique sibling name.
    let kept_name = format!(".storage-kept-{}", uuid::Uuid::new_v4());
    if let Ok(kept_c) = CString::new(kept_name.as_bytes()) {
        // SAFETY: `kept_name` is a fresh UUID sibling inside `parent_fd`.
        if unsafe { libc::renameat(parent_fd, quarantine.as_ptr(), parent_fd, kept_c.as_ptr()) }
            == 0
        {
            return Some(kept_name);
        }
    }
    Some(quarantine.to_string_lossy().into_owned())
}

pub(crate) fn unlink_confined_tree(
    parent_fd: libc::c_int,
    name: &CStr,
    boundary: &MountBoundary,
    depth: usize,
    max_depth: usize,
) -> Result<(), String> {
    if depth > max_depth {
        return Err("unlink depth cap exceeded".to_owned());
    }
    let st = stat_child_confined(parent_fd, name, boundary)
        .map_err(|e| format!("stat before unlink failed: {e}"))?;
    let ftype = st.st_mode & libc::S_IFMT;
    if ftype == libc::S_IFLNK {
        return Err("refusing to follow symlink during unlink".to_owned());
    }
    if ftype == libc::S_IFDIR {
        let dir_fd = open_confined(
            parent_fd,
            name,
            libc::O_RDONLY | libc::O_DIRECTORY,
            boundary,
        )
        .map_err(|e| format!("open dir for unlink failed: {e}"))?;
        let opened_st = fstat_fd(dir_fd.as_raw_fd())
            .map_err(|e| format!("fstat dir for unlink failed: {e}"))?;
        if opened_st.st_ino != st.st_ino || opened_st.st_dev != boundary.device {
            return Err("directory identity changed during unlink".to_owned());
        }
        let children = read_dir_entries(dir_fd.as_raw_fd())
            .map_err(|e| format!("readdir during unlink failed: {e}"))?;
        for child in children {
            unlink_confined_tree(dir_fd.as_raw_fd(), &child, boundary, depth + 1, max_depth)?;
        }
        drop(dir_fd);
        // SAFETY: `parent_fd` is valid and `name` is an empty quarantined directory beneath it.
        if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(format!(
                "unlinkat dir failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    } else if ftype == libc::S_IFREG {
        // SAFETY: `parent_fd` is valid and `name` is a verified regular file beneath it.
        if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), 0) } != 0 {
            return Err(format!(
                "unlinkat file failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    } else {
        Err("refusing non-regular file during unlink".to_owned())
    }
}

pub(super) fn cleanup_target(
    service: &StorageBreakdownService,
    scope: CleanupScope,
    rel_display: &str,
    parts: &[String],
    dry_run: bool,
    budget: RemainingBudget,
    normalized_active: &BTreeSet<String>,
) -> CleanupItemReport {
    let make_err = |outcome: CleanupOutcome, reason: String| CleanupItemReport {
        scope,
        relative_path: rel_display.to_owned(),
        outcome,
        reason,
        bytes: 0,
        removed_files: 0,
        removed_dirs: 0,
    };

    let base_root_path: PathBuf = match scope {
        CleanupScope::DataDirScratch => service.data_dir.clone(),
        CleanupScope::ManagedCacheRoot => {
            let Some(cache_root) = &service.cache_root else {
                return make_err(
                    CleanupOutcome::RefusedOutsideBoundary,
                    "no managed cache_root is configured".to_owned(),
                );
            };
            match validate_external_cache_root(
                cache_root,
                &service.data_dir,
                service.home_dir.as_deref(),
            ) {
                Ok(validated) => validated,
                Err((outcome, reason)) => return make_err(outcome, reason),
            }
        }
    };

    let (mut cur_fd, boundary, _) = match open_verified_root(&base_root_path) {
        Ok(v) => v,
        Err((outcome, reason)) => return make_err(outcome, reason),
    };

    let Some((leaf_str, parents)) = parts.split_last() else {
        return make_err(
            CleanupOutcome::RefusedOutsideBoundary,
            "missing target leaf component".to_owned(),
        );
    };

    // Walk sub-root and intermediate directory components strictly via open_confined.
    for comp in parents {
        let Ok(c_comp) = CString::new(comp.as_bytes()) else {
            return make_err(
                CleanupOutcome::RefusedOutsideBoundary,
                "invalid path component".to_owned(),
            );
        };
        let next_fd = match open_confined(
            cur_fd.as_raw_fd(),
            &c_comp,
            libc::O_RDONLY | libc::O_DIRECTORY,
            &boundary,
        ) {
            Ok(fd) => fd,
            Err(e) => {
                // On Linux, `O_DIRECTORY | O_NOFOLLOW` on a directory symlink can return ENOTDIR
                // instead of ELOOP; disambiguate via `stat_child_confined` so symlinks always
                // report `RefusedSymlinkOrReparse`.
                if e.raw_os_error() == Some(libc::ENOTDIR) {
                    match stat_child_confined(cur_fd.as_raw_fd(), &c_comp, &boundary) {
                        Ok(st) if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK => {
                            return make_err(
                                CleanupOutcome::RefusedSymlinkOrReparse,
                                format!(
                                    "refusing intermediate symlink component '{comp}' during confined traversal"
                                ),
                            );
                        }
                        Err(se) => {
                            let (outcome, reason) = map_open_error(se);
                            return make_err(outcome, reason);
                        }
                        Ok(_) => {}
                    }
                }
                let (outcome, reason) = map_open_error(e);
                return make_err(outcome, reason);
            }
        };
        cur_fd = next_fd;
    }

    let Ok(leaf_c) = CString::new(leaf_str.as_bytes()) else {
        return make_err(
            CleanupOutcome::RefusedOutsideBoundary,
            "invalid leaf component".to_owned(),
        );
    };

    let leaf_st = match stat_child_confined(cur_fd.as_raw_fd(), &leaf_c, &boundary) {
        Ok(st) => st,
        Err(e) => {
            let (outcome, reason) = map_open_error(e);
            return make_err(outcome, reason);
        }
    };
    let leaf_ftype = leaf_st.st_mode & libc::S_IFMT;
    if leaf_ftype == libc::S_IFLNK {
        return make_err(
            CleanupOutcome::RefusedSymlinkOrReparse,
            "refusing symlink cleanup target".to_owned(),
        );
    }
    if leaf_ftype != libc::S_IFREG && leaf_ftype != libc::S_IFDIR {
        return make_err(
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing non-regular, non-directory cleanup target".to_owned(),
        );
    }

    if dry_run {
        let mut preview = VerifiedSubtree {
            bytes: 0,
            files: 0,
            dirs: 0,
        };
        if let Err((outcome, reason)) = verify_subtree_confined(
            cur_fd.as_raw_fd(),
            &leaf_c,
            &boundary,
            budget,
            normalized_active,
            0,
            &mut preview,
        ) {
            return make_err(outcome, reason);
        }
        return CleanupItemReport {
            scope,
            relative_path: rel_display.to_owned(),
            outcome: CleanupOutcome::Previewed,
            reason: "dry-run preview passed all confinement, lock, and budget checks".to_owned(),
            bytes: preview.bytes,
            removed_files: preview.files,
            removed_dirs: preview.dirs,
        };
    }

    // Step 6: Atomically quarantine leaf inside parent_fd via renameat before verifying & unlinking.
    let quarantine = format!(
        ".goat2-cleanup-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let Ok(quarantine_c) = CString::new(quarantine.as_bytes()) else {
        return make_err(CleanupOutcome::Failed, "invalid quarantine name".to_owned());
    };
    // SAFETY: `cur_fd` is an open verified parent directory fd.
    if unsafe {
        libc::renameat(
            cur_fd.as_raw_fd(),
            leaf_c.as_ptr(),
            cur_fd.as_raw_fd(),
            quarantine_c.as_ptr(),
        )
    } != 0
    {
        return make_err(
            CleanupOutcome::Failed,
            format!("quarantine renameat failed: {}", io::Error::last_os_error()),
        );
    }

    // Step 7: Post-quarantine full dirfd verification (confinement, symlinks, protected names, flock, bounds).
    let mut verified = VerifiedSubtree {
        bytes: 0,
        files: 0,
        dirs: 0,
    };
    let is_dir = stat_child_confined(cur_fd.as_raw_fd(), &quarantine_c, &boundary)
        .map(|st| (st.st_mode & libc::S_IFMT) == libc::S_IFDIR)
        .unwrap_or(leaf_ftype == libc::S_IFDIR);
    if let Err((outcome, mut reason)) = verify_subtree_confined(
        cur_fd.as_raw_fd(),
        &quarantine_c,
        &boundary,
        budget,
        normalized_active,
        0,
        &mut verified,
    ) {
        if let Some(preserved) = restore_quarantined_non_destructively(
            cur_fd.as_raw_fd(),
            &quarantine_c,
            &leaf_c,
            is_dir,
        ) {
            reason.push_str(&format!(
                " (original path occupied; preserved quarantined entry as '{preserved}')"
            ));
        }
        return make_err(outcome, reason);
    }

    // Step 8: Unlink bottom-up strictly via unlinkat. Never attempt rollback once unlinking starts.
    if let Err(err) = unlink_confined_tree(
        cur_fd.as_raw_fd(),
        &quarantine_c,
        &boundary,
        0,
        budget.max_depth,
    ) {
        return make_err(CleanupOutcome::Failed, err);
    }

    CleanupItemReport {
        scope,
        relative_path: rel_display.to_owned(),
        outcome: CleanupOutcome::Removed,
        reason: "removed via dirfd-confined quarantine and unlinkat".to_owned(),
        bytes: verified.bytes,
        removed_files: verified.files,
        removed_dirs: verified.dirs,
    }
}

#[cfg(test)]
pub(super) fn test_restore_non_destructive(
    parent: &Path,
    quarantine_name: &str,
    leaf_name: &str,
    is_dir: bool,
) -> Option<String> {
    let dir = std::fs::File::open(parent).ok()?;
    let fd = dir.into_raw_fd();
    // SAFETY: `fd` is owned here and wrapped immediately.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let q = CString::new(quarantine_name).ok()?;
    let l = CString::new(leaf_name).ok()?;
    restore_quarantined_non_destructively(owned.as_raw_fd(), &q, &l, is_dir)
}
