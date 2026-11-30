//! Folder names for new worktrees.
//!
//! Ported from v1 `apps/server/src/vcs/worktreeCheckout.ts:12-48`, `availableWorktreePath.ts`,
//! `worktreePath.ts` and `refuseOptionLikeRefName.ts`. v1's `legacy` name (folders made before
//! its hashed names) is not ported: GOAT 2 has no such folders.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::git::{GitCommandError, GitFailureReason};

/// The folder a new worktree gets for its branch (`worktreeCheckout.ts:16-21`). Git allows branch
/// names Windows refuses as file names, so a Windows host replaces those as well.
pub fn worktree_folder_name(branch: &str) -> String {
    folder_name_for(branch, cfg!(windows))
}

pub(crate) fn folder_name_for(branch: &str, windows: bool) -> String {
    let name = branch.replace('/', "-");
    if !windows {
        return name;
    }
    let replaced: String = name
        .chars()
        .map(|c| if "\\:*?\"<>|".contains(c) { '-' } else { c })
        .collect();
    let trimmed = replaced.trim_end_matches(['.', ' ']);
    let safe = if trimmed.is_empty() {
        "worktree"
    } else {
        trimmed
    };
    if is_windows_reserved_file_name(safe) {
        format!("{safe}-branch")
    } else {
        safe.to_string()
    }
}

/// v1 `isWindowsReservedFileName` (`packages/shared/src/path.ts`): device names, with or
/// without an extension, in any case.
fn is_windows_reserved_file_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// The generated folder name (`worktreeCheckout.ts:23-41`): the branch's folder name cut to 23
/// bytes on a character boundary, then the first 16 hex digits of
/// `sha256(repository + "\0" + branch)`, so two repositories with the same name and branch never
/// share a folder.
pub fn generated_worktree_name(branch: &str, repository: &str) -> String {
    let name = worktree_folder_name(branch);
    let mut prefix = String::new();
    for c in name.chars() {
        if prefix.len() + c.len_utf8() > 23 {
            break;
        }
        prefix.push(c);
    }
    let digest = Sha256::digest(format!("{repository}\0{branch}").as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}-{hex}")
}

/// `base`, or `base-2`, `base-3`, … — the first that does not exist yet
/// (`availableWorktreePath.ts:5-28`).
pub fn available_worktree_path(base: &Path) -> std::io::Result<PathBuf> {
    let mut candidate = base.to_path_buf();
    let mut suffix = 2;
    while candidate.try_exists()? {
        let mut name = base.as_os_str().to_os_string();
        name.push(format!("-{suffix}"));
        candidate = PathBuf::from(name);
        suffix += 1;
    }
    Ok(candidate)
}

/// v1 `isSameWorktreePath` (`worktreePath.ts:4-10`): trailing separators do not count; Windows
/// also ignores slash direction and case.
pub fn is_same_worktree_path(left: &str, right: &str) -> bool {
    let trim = |v: &str| -> String {
        let t = v.trim_end_matches(['/', '\\']);
        if t.is_empty() || t.ends_with(':') {
            v.to_string()
        } else {
            t.to_string()
        }
    };
    if cfg!(windows) {
        trim(left).replace('\\', "/").to_lowercase()
            == trim(right).replace('\\', "/").to_lowercase()
    } else {
        trim(left) == trim(right)
    }
}

/// Checkout and `worktree add` read a leading dash as an option; a lone `-` still means the
/// previous checkout (`refuseOptionLikeRefName.ts:4-20`).
pub fn refuse_option_like_ref(
    operation: &'static str,
    cwd: &Path,
    ref_name: Option<&str>,
) -> Result<(), GitCommandError> {
    match ref_name {
        Some(r) if r != "-" && r.starts_with('-') => Err(GitCommandError::new(
            operation,
            cwd,
            GitFailureReason::InvalidInput,
            "Ref names cannot start with '-'.",
        )),
        _ => Ok(()),
    }
}
