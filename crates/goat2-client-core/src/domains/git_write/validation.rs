//! Validation and deterministic token helpers for `git_write`.

use crate::domains::git_write::types::GitWriteDomainError;

/// Validate a repository-relative file path (no empty, NUL, leading slash, drive prefix, `.`, `..`, or git pathspec magic).
pub(crate) fn validate_repo_relative_path(path: &str) -> Result<(), GitWriteDomainError> {
    if path.is_empty() || path.contains('\0') {
        return Err(GitWriteDomainError::InvalidPath {
            path: path.to_owned(),
            reason: "path is empty or contains NUL".into(),
        });
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(GitWriteDomainError::InvalidPath {
            path: path.to_owned(),
            reason: "path must be repository-relative".into(),
        });
    }
    if has_drive_prefix(path) {
        return Err(GitWriteDomainError::InvalidPath {
            path: path.to_owned(),
            reason: "drive-prefixed paths are forbidden".into(),
        });
    }
    if path.starts_with(':')
        || path == "."
        || path.starts_with("./")
        || path.starts_with(".\\")
        || path.chars().any(|c| matches!(c, '*' | '?' | '['))
    {
        return Err(GitWriteDomainError::InvalidPath {
            path: path.to_owned(),
            reason: "pathspec magic, glob wildcards, and current-dir paths are forbidden".into(),
        });
    }
    if path
        .split(['/', '\\'])
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(GitWriteDomainError::InvalidPath {
            path: path.to_owned(),
            reason: "path contains empty, '.', or '..' traversal segments".into(),
        });
    }
    Ok(())
}

fn has_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Validate a git branch or ref name per `git-check-ref-format` rules.
pub(crate) fn validate_git_branch_name(name: &str) -> Result<(), GitWriteDomainError> {
    let fail = |reason: &str| GitWriteDomainError::InvalidBranchName {
        reason: reason.to_owned(),
    };
    if name.is_empty() || name.len() > 255 {
        return Err(fail("branch name must be 1..=255 bytes"));
    }
    if name.starts_with('-') || name.starts_with('/') || name.ends_with('/') {
        return Err(fail(
            "branch name cannot start with '-' or start/end with '/'",
        ));
    }
    if name.ends_with('.') || name.ends_with(".lock") || name == "@" {
        return Err(fail("branch name has forbidden suffix or '@'"));
    }
    if name.contains("..") || name.contains("//") || name.contains("@{") {
        return Err(fail("branch name contains forbidden sequence"));
    }
    if name.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return Err(fail("branch name contains invalid git ref characters"));
    }
    if name
        .split('/')
        .any(|seg| seg.is_empty() || seg.starts_with('.') || seg.ends_with(".lock"))
    {
        return Err(fail("branch path component is invalid"));
    }
    Ok(())
}

/// Validate a worktree filesystem path (non-empty, no NUL, no `..` traversal).
pub(crate) fn validate_worktree_path(path: &str) -> Result<(), GitWriteDomainError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(GitWriteDomainError::WorktreePathInvalid {
            reason: "worktree path cannot be empty or contain NUL".into(),
        });
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(GitWriteDomainError::WorktreePathInvalid {
            reason: "worktree path cannot contain parent traversal ('..')".into(),
        });
    }
    Ok(())
}

/// Deterministic 64-bit FNV-1a fingerprint for single-use confirmation tokens.
pub(crate) fn fnv1a_64(input: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
