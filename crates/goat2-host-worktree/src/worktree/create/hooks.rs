//! The repository's `post-checkout` hook: finding it and checking its approved digest before
//! `git worktree add`.

use super::*;

/// Fail-closed SHA-256 verification for a repository hook before worktree setup uses it.
pub fn verify_worktree_hook_digest(
    hook_path: &Path,
    expected_sha256: &str,
) -> Result<String, crate::worktree::setup_script::ScriptDigestError> {
    crate::worktree::setup_script::verify_hook_file_digest(hook_path, expected_sha256)
}

/// The `post-checkout` hook name GOAT verifies before `git worktree add` runs it.
pub const POST_CHECKOUT_HOOK: &str = "post-checkout";

/// The `post-checkout` hook `git worktree add` would run in a repository, and the repository
/// root its approval is keyed by (`hook:post-checkout` under that root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostCheckoutHook {
    pub path: PathBuf,
    pub repo_root: PathBuf,
}

/// The hooks directory git uses for `cwd` (`core.hooksPath`, else `<git-common-dir>/hooks`),
/// whether `core.hooksPath` was relative, and the repository root approvals are keyed by.
pub(super) async fn resolve_hooks_dir(
    git: &Git,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<(PathBuf, bool, PathBuf), GitCommandError> {
    let repo = repository_paths(git, cwd).await?;
    let (dir, relative) = match config_value(git, cwd, "core.hooksPath").await? {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
                home.map(|h| h.join(rest))
                    .unwrap_or_else(|| PathBuf::from(trimmed))
            } else {
                PathBuf::from(trimmed)
            };
            if expanded.is_absolute() {
                (expanded, false)
            } else {
                (repo.worktree_root.join(expanded), true)
            }
        }
        _ => (repo.git_common_dir.join("hooks"), false),
    };
    Ok((dir, relative, repo.worktree_root))
}

/// The executable `post-checkout` hook in `hooks_dir`, or `None` when git would not run one.
pub(super) fn inspect_post_checkout_hook(
    cwd: &Path,
    hooks_dir: &Path,
    repo_root: PathBuf,
) -> Result<Option<PostCheckoutHook>, GitCommandError> {
    let hook_path = hooks_dir.join(POST_CHECKOUT_HOOK);
    let refused = |detail: String| {
        GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            format!("Worktree post-checkout hook refused by SHA-256 verification gate: {detail}"),
        )
    };
    match std::fs::symlink_metadata(&hook_path) {
        Ok(_) => {}
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(err) => {
            return Err(refused(format!(
                "could not inspect {}: {err}",
                hook_path.display()
            )));
        }
    }
    let meta = std::fs::metadata(&hook_path)
        .map_err(|err| refused(format!("could not read {}: {err}", hook_path.display())))?;
    if !meta.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Ok(None);
        }
    }
    Ok(Some(PostCheckoutHook {
        path: hook_path,
        repo_root,
    }))
}

/// Resolves the repository's effective `post-checkout` hook (respecting `core.hooksPath` when
/// configured, otherwise `<git-common-dir>/hooks/post-checkout`) as seen from `cwd`. `None` when
/// no executable hook file is there. A relative `core.hooksPath` resolves against `cwd`'s
/// checkout; [`create_worktree`] pins that directory for `git worktree add` so git runs this
/// file (and not the new checkout's) when it gates hooks.
pub async fn resolve_post_checkout_hook(
    git: &Git,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<Option<PostCheckoutHook>, GitCommandError> {
    let (dir, _, repo_root) = resolve_hooks_dir(git, cwd, home).await?;
    inspect_post_checkout_hook(cwd, &dir, repo_root)
}

/// The hook gate for `git worktree add` when [`CreateWorktreeInput::gate_post_checkout_hook`] is
/// set: fails closed via [`verify_worktree_hook_digest`] when an executable `post-checkout` hook
/// is present and unapproved or changed since its approval, with
/// [`GitFailureReason::HookApproval`] so a thread's preparation can offer the person the hook.
///
/// Returns the hooks directory to pin with `-c core.hooksPath=<dir>` when `core.hooksPath` is
/// relative: git resolves a relative path in the checkout it runs the hook in, which for
/// `worktree add` is the NEW checkout, so without the pin git could run a different file (or one
/// the source checkout does not have) than the one verified here.
///
/// What this guarantees: a hook whose bytes differ from the approved digest when GOAT checks it
/// (e.g. after a `git pull` or a branch switch) does not run. It does not pin the bytes against a
/// concurrent local writer, nor hash scripts the hook itself calls.
pub(super) async fn verify_post_checkout_hook_before_add(
    git: &Git,
    input: &CreateWorktreeInput,
) -> Result<Option<PathBuf>, GitCommandError> {
    use crate::worktree::setup_script::{
        ApprovedScriptDigests, ScriptDigestError, compute_file_sha256,
    };

    if !input.gate_post_checkout_hook {
        return Ok(None);
    }
    let cwd = input.cwd.as_path();
    let refused = |reason: GitFailureReason, detail: String| {
        GitCommandError::new(
            OP,
            cwd,
            reason,
            format!("Worktree post-checkout hook refused by SHA-256 verification gate: {detail}"),
        )
    };
    let (dir, relative, repo_root) = resolve_hooks_dir(git, cwd, input.home.as_deref()).await?;
    let pin = relative.then(|| dir.clone());
    let Some(hook) = inspect_post_checkout_hook(cwd, &dir, repo_root)? else {
        return Ok(pin);
    };
    let data_dir = input.default_dir.parent().unwrap_or(&input.default_dir);
    let loaded = ApprovedScriptDigests::load_from_data_dir_optional(data_dir)
        .map_err(|err| refused(GitFailureReason::InvalidInput, err.to_string()))?;
    let expected = loaded
        .as_ref()
        .and_then(|store| store.expected_project_hook_digest(&hook.repo_root, POST_CHECKOUT_HOOK));
    let Some(expected) = expected else {
        let actual = compute_file_sha256(&hook.path).map_err(|err| {
            refused(
                GitFailureReason::InvalidInput,
                format!("could not hash {}: {err}", hook.path.display()),
            )
        })?;
        return Err(refused(
            GitFailureReason::HookApproval,
            format!(
                "hook \"{}\" (sha256:{actual}) is not approved for execution (review it and choose Approve & Run, or set {}=0)",
                hook.path.display(),
                crate::worktree::setup_script::ENFORCE_WORKTREE_HOOK_DIGEST_ENV,
            ),
        ));
    };
    verify_worktree_hook_digest(&hook.path, expected).map_err(|err| {
        let reason = match err {
            ScriptDigestError::DigestMismatch { .. } => GitFailureReason::HookApproval,
            _ => GitFailureReason::InvalidInput,
        };
        refused(reason, err.to_string())
    })?;
    Ok(pin)
}
