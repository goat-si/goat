use std::path::{Component, Path, PathBuf};

use goat2_sandbox::SandboxError;

/// Refuses a network share or a Git Bash drive by its text alone. The first look at a share already sends the user's
/// NTLM credentials to its server. Other systems have neither.
pub(super) fn refuse_remote_path(field: &'static str, path: &Path) -> Result<(), SandboxError> {
    if cfg!(windows) {
        // A path that is no UTF-8 is refused by the policy.
        goat2_sandbox::validate_windows_file_link_target(field, &path.to_string_lossy())?;
    }
    Ok(())
}

pub(super) fn resolve_existing_canonical_dir(base: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let raw_path = Path::new(trimmed);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        base.join(raw_path)
    };
    refuse_remote_path("gitdir", &candidate).ok()?;
    goat2_host_worktree::git_admin_guard::trace_unix_symlinks_reject_proc_devfd(&candidate).ok()?;
    let resolved = std::fs::canonicalize(&candidate).ok()?;
    if !resolved.is_absolute()
        || !resolved.is_dir()
        || resolved
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || resolved == Path::new("/")
    {
        return None;
    }
    Some(resolved)
}

fn read_small_regular_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    goat2_host_worktree::git_admin_guard::read_regular_admin_file(path, 8 * 1024)
        .ok()
        .flatten()
}

/// Verified git worktree metadata directories (`worktree_git_dir`, `common_git_dir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWorktreeGitDirs {
    /// Isolated per-worktree metadata directory (`<common>/worktrees/<name>`).
    pub worktree_git_dir: PathBuf,
    /// Shared main repository `.git` directory (`<common>`), granted read-only to protect
    /// `.git/hooks` and `.git/config` from sandboxed scripts.
    pub common_git_dir: PathBuf,
}

/// If `workspace_root/.git` is a regular gitfile (`gitdir: <path>`), verify mutual ownership
/// and non-writable ancestry before trusting the target:
///
/// 1. `<gitdir>` MUST exist as a real directory with the `<common>/worktrees/<name>` layout.
/// 2. Neither `<gitdir>` nor `<common>` may reside inside `workspace_root` or any other writable
///    path in `disallowed_write_roots` (preventing a concurrent sandboxed script from planting
///    `ws/evil/worktrees/a` and `RENAME_EXCHANGE`-swapping it with a symlink before launcher exec).
/// 3. When `trusted_repo_root` is provided (e.g. host's `project_root`), `<common>` MUST equal
///    the canonical `<trusted_repo_root>/.git` directory.
/// 4. `<gitdir>/gitdir` MUST exist as a regular non-symlink file whose canonical path points back
///    to `<workspace_root>/.git`.
/// 5. `<gitdir>/commondir` MUST exist as a regular non-symlink file whose canonical target equals
///    `<common>`.
pub fn resolve_verified_worktree_git_dirs_for(
    workspace_root: &Path,
    trusted_repo_root: Option<&Path>,
    disallowed_write_roots: &[PathBuf],
) -> Option<VerifiedWorktreeGitDirs> {
    let given = (disallowed_write_roots.iter().map(PathBuf::as_path))
        .chain(trusted_repo_root)
        .chain([workspace_root]);
    for path in given {
        refuse_remote_path("workspace_root", path).ok()?;
    }
    let canonical_workspace = std::fs::canonicalize(workspace_root).ok()?;
    let dot_git = workspace_root.join(".git");
    let contents = read_small_regular_file(&dot_git)?;
    let canonical_dot_git = std::fs::canonicalize(&dot_git).ok()?;

    let gitdir_line = contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?;
    let worktree_git_dir = resolve_existing_canonical_dir(workspace_root, gitdir_line)?;

    // Must match `<common>/worktrees/<name>`.
    let worktrees_parent = worktree_git_dir.parent()?;
    if worktrees_parent.file_name().and_then(|n| n.to_str()) != Some("worktrees") {
        return None;
    }
    let common_from_layout = worktrees_parent.parent()?.to_path_buf();
    if common_from_layout == Path::new("/") {
        return None;
    }

    // Never trust a gitdir or commondir located inside the workspace or any other writable path:
    // a concurrent sandboxed process could race-swap it with a symlink between host policy build
    // and launcher exec.
    if worktree_git_dir.starts_with(&canonical_workspace)
        || common_from_layout.starts_with(&canonical_workspace)
    {
        return None;
    }
    for root in disallowed_write_roots {
        let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if worktree_git_dir.starts_with(&canon_root) || common_from_layout.starts_with(&canon_root)
        {
            return None;
        }
    }

    // When the host knows the owning repository root, strictly pin `commondir` to
    // `<trusted_repo_root>/.git`.
    if let Some(repo_root) = trusted_repo_root {
        let expected_common = std::fs::canonicalize(repo_root.join(".git")).ok()?;
        if !expected_common.is_dir() || common_from_layout != expected_common {
            return None;
        }
    }

    // Mutual back-pointer check: `<gitdir>/gitdir` must point back to `<workspace_root>/.git`.
    let back_pointer_raw = read_small_regular_file(&worktree_git_dir.join("gitdir"))?;
    let back_pointer_line = back_pointer_raw.lines().next()?.trim();
    if back_pointer_line.is_empty() || back_pointer_line.contains('\0') {
        return None;
    }
    let back_pointer_candidate = {
        let p = Path::new(back_pointer_line);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            worktree_git_dir.join(p)
        }
    };
    refuse_remote_path("gitdir", &back_pointer_candidate).ok()?;
    let canonical_back_pointer = std::fs::canonicalize(&back_pointer_candidate).ok()?;
    if canonical_back_pointer != canonical_dot_git {
        return None;
    }

    // `<gitdir>/commondir` must resolve back to `<common>`.
    let common_raw = read_small_regular_file(&worktree_git_dir.join("commondir"))?;
    let common_line = common_raw.lines().next()?;
    let common_git_dir = resolve_existing_canonical_dir(&worktree_git_dir, common_line)?;
    if common_git_dir != common_from_layout {
        return None;
    }

    Some(VerifiedWorktreeGitDirs {
        worktree_git_dir,
        common_git_dir,
    })
}

/// Convenience wrapper verifying worktree git metadata without an explicit `trusted_repo_root`.
pub fn resolve_verified_worktree_git_dirs(
    workspace_root: &Path,
) -> Option<VerifiedWorktreeGitDirs> {
    resolve_verified_worktree_git_dirs_for(workspace_root, None, &[])
}

/// If `workspace_root/.git` is a verified git worktree gitfile, return its isolated per-worktree
/// backing git directory (`<common>/worktrees/<name>`). Untrusted/planted `.git` targets and
/// standard `.git` directories return `None`.
pub fn resolve_worktree_git_dir(workspace_root: &Path) -> Option<PathBuf> {
    resolve_verified_worktree_git_dirs(workspace_root).map(|dirs| dirs.worktree_git_dir)
}
