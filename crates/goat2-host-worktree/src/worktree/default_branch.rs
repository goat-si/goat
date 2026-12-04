//! Shared primary remote and default branch selection.
use std::path::Path;

use super::git::{Git, GitCommandError, GitOptions, QUICK_TIMEOUT};

/// Choose origin when present, otherwise the first remote in Git's order.
/// Port of GitVcsDriverCore.ts:1060-1067 at 064e2b2814d.
pub fn resolve_primary_remote(remotes: &[String]) -> Option<&str> {
    remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
        .map(String::as_str)
}

/// Resolve the primary remote's live HEAD (primaryDefaultBranch.ts:6-66 at 064e2b2814d).
pub async fn resolve_primary_default_branch(
    git: &Git,
    cwd: &Path,
    remotes: &[String],
) -> Result<Option<String>, GitCommandError> {
    let Some(remote) = resolve_primary_remote(remotes) else {
        return Ok(None);
    };
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let out = git
        .run(
            "worktree.primary_default_branch",
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                &remote_head,
            ],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await?;
    let prefix = format!("refs/remotes/{remote}/");
    Ok(if out.success() {
        out.stdout
            .trim()
            .strip_prefix(&prefix)
            .filter(|name| !name.is_empty() && *name != "HEAD")
            .map(str::to_owned)
    } else {
        None
    })
}
