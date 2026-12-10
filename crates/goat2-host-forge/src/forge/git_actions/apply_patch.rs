//! Apply one patch to the index or the working tree (`git_apply_patch`: the Changes panel's hunk
//! Stage / Unstage / Revert / Reapply). `git apply --check` runs first, so a patch that no longer
//! applies changes nothing. Paths are checked before git runs: a binary patch, an absolute path, a
//! `..` segment, a path into any `.git` folder (nested, any case, with the trailing dots or spaces
//! Windows drops, or its `GIT~1` short name), a `:` (an NTFS stream) and a symlink or submodule
//! entry (mode `120000` / `160000`) are refused, and git runs at the repository top level so
//! repository-relative paths mean what the diff meant.

use std::path::Path;

use goat2_contracts::{GitApplyPatchAction, GitApplyPatchResult};

use super::{
    Git, GitActionError, GitOptions, QUICK_TIMEOUT, ensure_repo_root, map_git_error,
    non_interactive_env,
};

/// Why a patch was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyPatchError {
    /// The patch is empty, binary, or names a path outside the repository.
    InvalidRequest(String),
    /// `cwd` is not inside a Git work tree.
    NotRepository,
    /// `git apply --check` refused it (the file changed since the diff was read); nothing changed.
    DoesNotApply(String),
    /// Git itself failed.
    Git(GitActionError),
}

fn invalid(message: impl Into<String>) -> ApplyPatchError {
    ApplyPatchError::InvalidRequest(message.into())
}

/// A path segment that names a `.git` folder on some file system: `.git` in any case, with the
/// trailing dots and spaces Windows ignores, or its 8.3 short name (`GIT~1`, `GIT~2`, ...).
fn names_git_dir(segment: &str) -> bool {
    let trimmed = segment.trim_end_matches(['.', ' ']);
    if trimmed.eq_ignore_ascii_case(".git") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() > 4
        && bytes[..4].eq_ignore_ascii_case(b"git~")
        && bytes[4..].iter().all(u8::is_ascii_digit)
}

/// An extended header line that gives a file mode: `new file mode`, `deleted file mode`,
/// `old mode`, `new mode`, or the mode an unchanged-mode `index` line carries.
fn header_mode(line: &str) -> Option<&str> {
    if let Some(rest) = [
        "new file mode ",
        "deleted file mode ",
        "old mode ",
        "new mode ",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))
    {
        return Some(rest.trim());
    }
    let mut parts = line.strip_prefix("index ")?.split_whitespace();
    parts.next()?;
    parts.next()
}

/// A repository-relative path from a patch header, refused when it could leave the repository.
fn checked_path(raw: &str) -> Result<String, ApplyPatchError> {
    if raw.is_empty()
        || raw.starts_with('"')
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.chars().any(char::is_control)
    {
        return Err(invalid(format!("Unsupported path in patch: {raw}")));
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments
        .iter()
        .any(|s| *s == ".." || *s == "." || s.is_empty())
    {
        return Err(invalid(format!("Patch path leaves the repository: {raw}")));
    }
    if segments.iter().any(|segment| names_git_dir(segment)) {
        return Err(invalid("A patch cannot change files inside .git."));
    }
    Ok(raw.to_owned())
}

/// `--- a/x` / `+++ b/x`: the path, or None for `/dev/null`. A tab ends the name (timestamps).
fn side_path(rest: &str, prefix: &str) -> Result<Option<String>, ApplyPatchError> {
    let name = rest.split('\t').next().unwrap_or(rest);
    if name == "/dev/null" {
        return Ok(None);
    }
    let Some(path) = name.strip_prefix(prefix) else {
        return Err(invalid(format!("Unsupported patch header: {name}")));
    };
    checked_path(path).map(Some)
}

/// Repository-relative paths a patch touches (new side first, old side for deletions), in order.
pub fn patch_paths(patch: &str) -> Result<Vec<String>, ApplyPatchError> {
    if patch.is_empty() || patch.len() > goat2_contracts::GIT_APPLY_PATCH_MAX_BYTES {
        return Err(invalid("The patch is empty or too large."));
    }
    let mut files: Vec<String> = Vec::new();
    let mut old_side: Option<String> = None;
    for raw_line in patch.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
            return Err(invalid("Binary patches are not supported."));
        }
        if let Some(mode) = header_mode(line)
            && matches!(mode, "120000" | "160000")
        {
            return Err(invalid(
                "Patches that change symlinks or submodules are not supported.",
            ));
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            for part in rest.split(' ') {
                if let Some(path) = part.strip_prefix("a/").or_else(|| part.strip_prefix("b/")) {
                    checked_path(path)?;
                } else if part.starts_with('/') || part.starts_with('"') {
                    return Err(invalid(format!("Unsupported patch header: {rest}")));
                }
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            old_side = side_path(rest, "a/")?;
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let path = match side_path(rest, "b/")? {
                Some(path) => path,
                None => old_side
                    .take()
                    .ok_or_else(|| invalid("A patch side names no file."))?,
            };
            if !files.contains(&path) {
                files.push(path);
            }
        } else if let Some(rest) = ["rename from ", "rename to ", "copy from ", "copy to "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        {
            checked_path(rest)?;
        }
    }
    if files.is_empty() {
        return Err(invalid("The patch names no file."));
    }
    Ok(files)
}

fn apply_args(action: GitApplyPatchAction, check: bool) -> Vec<&'static str> {
    let mut args = vec!["apply"];
    match action {
        GitApplyPatchAction::Stage => args.push("--cached"),
        GitApplyPatchAction::Unstage => args.extend(["--cached", "--reverse"]),
        GitApplyPatchAction::Revert => args.push("--reverse"),
        GitApplyPatchAction::Reapply => {}
    }
    args.extend(["--whitespace=nowarn", "--recount"]);
    if check {
        args.push("--check");
    }
    args
}

/// git's first stderr line without the repository's own folder in it.
fn refusal_message(stderr: &str, root: &Path) -> String {
    let root = root.to_string_lossy();
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("The patch no longer applies.");
    let line = line.replace(root.as_ref(), "");
    let line = line
        .strip_prefix("error: ")
        .unwrap_or(&line)
        .trim()
        .to_owned();
    if line.is_empty() {
        "The patch no longer applies.".to_owned()
    } else {
        line
    }
}

/// Checks, then applies, `patch` in the repository holding `cwd`.
pub async fn apply_patch(
    git: &Git,
    cwd: &Path,
    patch: &str,
    action: GitApplyPatchAction,
) -> Result<GitApplyPatchResult, ApplyPatchError> {
    let files = patch_paths(patch)?;
    let root = ensure_repo_root(git, cwd).await.map_err(|err| match err {
        GitActionError::Precondition(_) => ApplyPatchError::NotRepository,
        other => ApplyPatchError::Git(other),
    })?;
    for check in [true, false] {
        let args = apply_args(action, check);
        let out = git
            .run(
                if check {
                    "git_actions.apply_patch.check"
                } else {
                    "git_actions.apply_patch"
                },
                &root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    stdin: Some(patch.to_owned()),
                    max_stderr: Some(16 * 1024),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| ApplyPatchError::Git(map_git_error(err)))?;
        if !out.success() {
            return Err(ApplyPatchError::DoesNotApply(refusal_message(
                &out.stderr,
                &root,
            )));
        }
    }
    Ok(GitApplyPatchResult { action, files })
}
