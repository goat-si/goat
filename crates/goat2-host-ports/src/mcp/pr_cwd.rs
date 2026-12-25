//! Workspace- and scratch-bounded `cwd` validation for `pull_request.create`.
use std::path::{Component, Path, PathBuf};

use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};

use crate::mcp::workspace_path::{PrivateData, valid_agent_relative_path};

/// Failure modes when validating or resolving an optional `pull_request.create` `cwd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrCwdError {
    /// Lexically malformed (blank, too long, control chars, `..`, `.git`, leading `~`).
    Invalid(&'static str),
    /// Resolved path escapes the target thread's workspace/scratch boundary or enters private data.
    OutsideWorkspace,
    /// Path does not exist or is not a directory.
    NotDirectory,
    /// The caller runs behind the Vault fence, which hides the path.
    Fence(FenceRule),
}

const MAX_CWD_CHARS: usize = 4096;

fn is_forbidden_git_segment(segment: &str) -> bool {
    let name = segment
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches(['.', ' '])
        .to_uppercase();
    name == ".GIT" || name == "GIT~1"
}

/// Pure lexical check suitable for synchronous `validate()` (including idempotent replays).
pub fn validate_pr_cwd_lexical(raw: &str) -> Result<(), &'static str> {
    if raw.trim().is_empty() || raw.chars().count() > MAX_CWD_CHARS {
        return Err("Provide a cwd path of 1 to 4096 characters.");
    }
    if raw
        .chars()
        .any(|c| c == '\0' || c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("cwd must not contain control characters.");
    }
    if raw.starts_with('~') {
        return Err("cwd must not start with '~'.");
    }
    for segment in raw.split(['/', '\\']) {
        if segment == ".." {
            return Err("cwd must not contain '..' path segments.");
        }
        if is_forbidden_git_segment(segment) {
            return Err("cwd must not point inside a .git metadata directory.");
        }
    }
    Ok(())
}

fn relative_tail_clean(root: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(root) else {
        return false;
    };
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let Some(s) = os.to_str() else {
                    return false;
                };
                if is_forbidden_git_segment(s) {
                    return false;
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn enters_home_private_dir(home: Option<&Path>, ws_root: &Path, target: &Path) -> bool {
    let Some(home) = home else {
        return false;
    };
    for name in [".goat", ".goat2", ".goat2-dev"] {
        let dotdir = home.join(name);
        match PrivateData::new(&dotdir) {
            Ok(private) if private.contains(ws_root, target) => return true,
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return true,
        }
    }
    false
}

/// Resolves and canonicalizes an optional `cwd` strictly inside the target thread's workspace
/// (`thread_cwd`) or its own scratch directory (`thread_scratch_dir`), blocking path traversal,
/// symlink escapes, `.git` internals, and host private data directories.
///
/// Blocking filesystem work: callers should invoke this inside `fs_gate::probe`.
pub fn resolve_bounded_pr_cwd(
    data_dir: &Path,
    home: Option<&Path>,
    thread_cwd: &Path,
    thread_scratch_dir: Option<&Path>,
    raw: &str,
) -> Result<PathBuf, PrCwdError> {
    validate_pr_cwd_lexical(raw).map_err(PrCwdError::Invalid)?;

    let is_windows_drive_abs = raw.as_bytes().get(1) == Some(&b':')
        && raw.as_bytes()[0].is_ascii_alphabetic()
        && matches!(raw.as_bytes().get(2), Some(b'/' | b'\\'));
    let is_abs = Path::new(raw).is_absolute() || raw.starts_with('/') || is_windows_drive_abs;

    let candidate = if is_abs {
        PathBuf::from(raw)
    } else {
        if !valid_agent_relative_path(raw, true) {
            return Err(PrCwdError::Invalid(
                "Relative cwd must stay within the thread workspace.",
            ));
        }
        thread_cwd.join(raw)
    };

    let real_target = std::fs::canonicalize(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            PrCwdError::NotDirectory
        } else {
            PrCwdError::OutsideWorkspace
        }
    })?;
    if !real_target.is_dir() {
        return Err(PrCwdError::NotDirectory);
    }

    // Root 1: target thread's workspace (`thread_cwd`).
    if let Ok(real_ws) = std::fs::canonicalize(thread_cwd)
        && relative_tail_clean(&real_ws, &real_target)
    {
        let in_data = match PrivateData::new(data_dir) {
            Ok(private) => private.contains(&real_ws, &real_target),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        if !in_data && !enters_home_private_dir(home, &real_ws, &real_target) {
            return Ok(real_target);
        }
    }

    // Root 2: target thread's own scratch directory (only for absolute paths, verified under
    // the host's canonical cache scratch root so symlinks cannot escape or cross threads).
    if is_abs
        && let Some(scratch) = thread_scratch_dir
        && let Ok(real_scratch) = std::fs::canonicalize(scratch)
        && relative_tail_clean(&real_scratch, &real_target)
    {
        let scratch_parent =
            crate::worktree::directory::cache_scratch_root(home, &data_dir.join("worktrees"));
        if let Ok(real_parent) = std::fs::canonicalize(&scratch_parent)
            && real_scratch != real_parent
            && real_scratch.starts_with(&real_parent)
        {
            return Ok(real_target);
        }
    }

    Err(PrCwdError::OutsideWorkspace)
}

/// [resolve_bounded_pr_cwd] for a caller that can run behind the Vault fence. Hidden folders are refused before anything is
/// said about what is there.
pub fn resolve_bounded_pr_cwd_for(
    data_dir: &Path,
    home: Option<&Path>,
    thread_cwd: &Path,
    thread_scratch_dir: Option<&Path>,
    raw: &str,
    fenced: Option<&FencedCaller>,
) -> Result<PathBuf, PrCwdError> {
    let bounded =
        |raw: &str| resolve_bounded_pr_cwd(data_dir, home, thread_cwd, thread_scratch_dir, raw);
    let Some(caller) = fenced else {
        return bounded(raw);
    };
    validate_pr_cwd_lexical(raw).map_err(PrCwdError::Invalid)?;
    let files = caller.files().map_err(PrCwdError::Fence)?;
    let folder = files.folder(&thread_cwd.join(raw));
    if let Err(rule) = folder.map_err(|refusal| FenceRule::of(&refusal))
        && let Some(rule) = rule
    {
        return Err(PrCwdError::Fence(rule));
    }
    let real = bounded(raw)?;
    // It can lie elsewhere than a moment ago. The answer has no link in it.
    files.folder(&real).map_err(|refusal| {
        FenceRule::of(&refusal).map_or(PrCwdError::NotDirectory, PrCwdError::Fence)
    })?;
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_rejects_traversal_git_and_control_chars() {
        assert!(validate_pr_cwd_lexical("").is_err());
        assert!(validate_pr_cwd_lexical("   ").is_err());
        assert!(validate_pr_cwd_lexical("~/repo").is_err());
        assert!(validate_pr_cwd_lexical("../escape").is_err());
        assert!(validate_pr_cwd_lexical("/work/a/../b").is_err());
        assert!(validate_pr_cwd_lexical("/work/repo/.git").is_err());
        assert!(validate_pr_cwd_lexical("/work/repo/.GIT/hooks").is_err());
        assert!(validate_pr_cwd_lexical("/work/repo/GIT~1").is_err());
        assert!(validate_pr_cwd_lexical("/work/repo\0x").is_err());
        assert!(validate_pr_cwd_lexical("/work/repo\nnext").is_err());
        assert!(validate_pr_cwd_lexical("nested/repo").is_ok());
        assert!(validate_pr_cwd_lexical("/work/nested/repo").is_ok());
    }

    #[test]
    fn resolves_nested_workspace_absolute_and_relative_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let ws = tmp.path().join("ws");
        let sub = ws.join("subrepo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&sub).unwrap();

        let abs = resolve_bounded_pr_cwd(&data, None, &ws, None, sub.to_str().unwrap()).unwrap();
        assert_eq!(abs, std::fs::canonicalize(&sub).unwrap());

        let rel = resolve_bounded_pr_cwd(&data, None, &ws, None, "subrepo").unwrap();
        assert_eq!(rel, std::fs::canonicalize(&sub).unwrap());
    }

    #[test]
    fn rejects_outside_workspace_and_private_data_under_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = home.join(".goat2");
        let secret_dir = data.join("threads").join("t1");
        let outside = tmp.path().join("other");
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Outside workspace
        assert_eq!(
            resolve_bounded_pr_cwd(&data, Some(&home), &home, None, outside.to_str().unwrap()),
            Err(PrCwdError::OutsideWorkspace)
        );
        // Private data inside $HOME workspace
        assert_eq!(
            resolve_bounded_pr_cwd(
                &data,
                Some(&home),
                &home,
                None,
                secret_dir.to_str().unwrap()
            ),
            Err(PrCwdError::OutsideWorkspace)
        );
    }

    #[test]
    fn allows_thread_scratch_dir_including_data_dir_fallback_and_blocks_sibling() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let ws = tmp.path().join("ws");
        // Headless fallback: home == None -> <data_dir>/scratch/<own>
        let scratch_root =
            crate::worktree::directory::cache_scratch_root(None, &data.join("worktrees"));
        let own_scratch = scratch_root.join("own-wt");
        let nested_repo = own_scratch.join("clone");
        let sibling_scratch = scratch_root.join("sibling-wt");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&nested_repo).unwrap();
        std::fs::create_dir_all(&sibling_scratch).unwrap();

        let ok = resolve_bounded_pr_cwd(
            &data,
            None,
            &ws,
            Some(&own_scratch),
            nested_repo.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(ok, std::fs::canonicalize(&nested_repo).unwrap());

        assert_eq!(
            resolve_bounded_pr_cwd(
                &data,
                None,
                &ws,
                Some(&own_scratch),
                sibling_scratch.to_str().unwrap(),
            ),
            Err(PrCwdError::OutsideWorkspace)
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let ws = tmp.path().join("ws");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let link = ws.join("escape");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        assert_eq!(
            resolve_bounded_pr_cwd(&data, None, &ws, None, "escape"),
            Err(PrCwdError::OutsideWorkspace)
        );
        assert_eq!(
            resolve_bounded_pr_cwd(&data, None, &ws, None, link.to_str().unwrap()),
            Err(PrCwdError::OutsideWorkspace)
        );
    }
}

#[cfg(all(test, unix))]
#[path = "pr_cwd_fenced_tests.rs"]
mod fenced_tests;
