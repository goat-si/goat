//! Descriptor-bound Git config, origin identity verification, fetch, and strict default-HEAD
//! synchronization for managed bare repositories (P0-1, P0-4, P1-3, P1-6).

use std::time::Duration;

use goat2_contracts::HttpsRepoUrl;

use super::config_identity::{
    ConfigIdentityRejection, log_config_rejection, verify_and_heal_pinned_config,
};
use super::pin_spawn::{PinnedGitTarget, run_pinned_git};
use super::transport::HttpsConnectGuard;
use super::{
    MANAGED_CANONICAL_URL_KEY, MANAGED_REPO_FETCH_REFSPEC, MANAGED_REPO_FETCH_STALL,
    MANAGED_REPO_FETCH_TOTAL, ManagedRepoError, null_hooks_path,
};
use crate::worktree::git::LineSink;

const QUICK: Duration = Duration::from_secs(30);

async fn pinned_ok(
    target: &PinnedGitTarget<'_>,
    args: &[&str],
    context: &str,
) -> Result<String, ManagedRepoError> {
    let out = run_pinned_git(target, args, &[], false, QUICK, None, None, None).await?;
    if !out.success() {
        let hint = out.stderr.trim();
        let detail = if hint.is_empty() {
            context.to_owned()
        } else {
            format!("{context}: {hint}")
        };
        return Err(ManagedRepoError::Fetch(detail));
    }
    Ok(out.stdout.trim().to_owned())
}

async fn pinned_lenient(
    target: &PinnedGitTarget<'_>,
    args: &[&str],
) -> Result<String, ManagedRepoError> {
    let out = run_pinned_git(target, args, &[], false, QUICK, None, None, None).await?;
    Ok(out.ok_stdout().to_owned())
}

/// Probes whether the pinned directory descriptor is a valid bare Git repository.
pub(super) async fn probe_pinned_bare_repo(
    target: &PinnedGitTarget<'_>,
) -> Result<bool, ManagedRepoError> {
    let out = run_pinned_git(
        target,
        &["rev-parse", "--is-bare-repository"],
        &[("LC_ALL".into(), "C".into())],
        false,
        QUICK,
        None,
        None,
        None,
    )
    .await?;
    Ok(out.success() && out.stdout.trim() == "true")
}

/// Initializes a bare repository directly inside the pinned staging directory descriptor.
pub(super) async fn init_pinned_bare_repo(
    target: &PinnedGitTarget<'_>,
) -> Result<(), ManagedRepoError> {
    let hooks_cfg = format!("core.hooksPath={}", null_hooks_path());
    let _ = pinned_ok(
        target,
        &[
            "-c",
            "init.defaultBranch=main",
            "-c",
            hooks_cfg.as_str(),
            "init",
            "--bare",
            "--quiet",
            ".",
        ],
        "git init --bare failed",
    )
    .await?;
    Ok(())
}

/// Parses NUL-terminated `git config --local --null --get-all` output while preserving empty and
/// whitespace-only entries so duplicate/empty records are never silently dropped (R6 P1-1).
fn parse_git_config_null_values(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() {
        return Some(Vec::new());
    }
    let body = raw.strip_suffix('\0')?;
    Some(body.split('\0').map(str::to_owned).collect())
}

/// Reads `goat2.managedCanonicalUrl` strictly from a verified bare repository's local config
/// (isolated from global/system config) using `--null --get-all`, preserving empty/duplicate
/// entries and rejecting truncated or non-canonical records (R5 P1-1 / R6 P1-1).
pub async fn read_managed_canonical_url(
    bare_git: &crate::worktree::git::Git,
    repo_dir: &std::path::Path,
) -> Option<HttpsRepoUrl> {
    if !bare_git.allows_explicit_bare_root(repo_dir) {
        return None;
    }
    let out = bare_git
        .run(
            super::OP,
            repo_dir,
            &[
                "config",
                "--local",
                "--null",
                "--get-all",
                MANAGED_CANONICAL_URL_KEY,
            ],
            crate::worktree::git::GitOptions {
                env: vec![
                    ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                    ("GIT_CONFIG_GLOBAL".into(), null_hooks_path().into()),
                ],
                allow_non_zero_exit: true,
                isolate_git_config: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() || out.stdout_truncated || out.stdout_unfinished {
        return None;
    }
    let vals = parse_git_config_null_values(&out.stdout)?;
    if vals.len() != 1 {
        return None;
    }
    let parsed = HttpsRepoUrl::parse(&vals[0])?;
    (parsed.as_str() == vals[0]).then_some(parsed)
}

/// Reads all raw NUL-delimited values of `key` strictly from the repository's own local `config`
/// file with global/system/environment Git configuration isolated (zero `insteadOf` rewrites,
/// preserves empty/whitespace entries, rejects truncated output, R5 P1-1 / R6 P1-1).
async fn pinned_local_config_get_all(
    target: &PinnedGitTarget<'_>,
    key: &str,
) -> Result<Option<Vec<String>>, ManagedRepoError> {
    let env = [
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), null_hooks_path().to_owned()),
    ];
    let out = run_pinned_git(
        target,
        &["config", "--local", "--null", "--get-all", key],
        &env,
        true,
        QUICK,
        None,
        None,
        None,
    )
    .await?;
    if !out.success() || out.stdout_truncated {
        return Ok(None);
    }
    Ok(parse_git_config_null_values(&out.stdout))
}

/// Verifies persisted repository identity before reusing an existing managed bare repo
/// (P1-3 / P1-6 / R5 P1-1 / R6 P1-1): strictly reads NUL-delimited local config records (isolated
/// from global `insteadOf` rewrites) and requires a single unambiguous exact value for BOTH
/// `goat2.managedCanonicalUrl` AND `remote.origin.url`.
///
/// Delegates descriptor-bound config parsing, redacted diagnostics, and safe atomic `[url]`
/// self-heal to [`verify_and_heal_pinned_config`].
pub(super) async fn verify_existing_repo_identity(
    target: &PinnedGitTarget<'_>,
    canonical_url: &HttpsRepoUrl,
    fetch_url: &str,
    allow_file_for_test: bool,
) -> Result<(), ManagedRepoError> {
    let expected_origin = if allow_file_for_test {
        fetch_url
    } else {
        canonical_url.as_str()
    };

    // R8 P1-1: enforce the exact same strict config-file syntax & canonical-identity parser as
    // synchronous lifecycle verification directly on the pinned directory descriptor before
    // cross-checking with isolated `git config --local --null --get-all`.
    verify_and_heal_pinned_config(target, canonical_url, expected_origin)?;

    let canonical_vals = pinned_local_config_get_all(target, MANAGED_CANONICAL_URL_KEY)
        .await?
        .unwrap_or_default();
    if canonical_vals.len() != 1 || canonical_vals[0] != canonical_url.as_str() {
        let rej = if canonical_vals.is_empty() {
            ConfigIdentityRejection::MissingCanonicalUrl
        } else if canonical_vals.len() > 1 {
            ConfigIdentityRejection::AmbiguousCanonicalUrl {
                count: canonical_vals.len(),
            }
        } else {
            ConfigIdentityRejection::MismatchedCanonicalUrl
        };
        log_config_rejection(target.display_path, &rej);
        return Err(ManagedRepoError::UnsafePath(format!(
            "Managed repository at {} is missing, ambiguous, or has mismatched canonical identity ({rej}).",
            target.display_path.display(),
        )));
    }
    let origin_vals = pinned_local_config_get_all(target, "remote.origin.url")
        .await?
        .unwrap_or_default();
    if origin_vals.len() != 1 || origin_vals[0] != expected_origin {
        let rej = if origin_vals.len() > 1 {
            ConfigIdentityRejection::AmbiguousOrigin {
                count: origin_vals.len(),
            }
        } else {
            ConfigIdentityRejection::MissingOrMismatchedOrigin
        };
        log_config_rejection(target.display_path, &rej);
        return Err(ManagedRepoError::UnsafePath(format!(
            "Managed repository at {} is missing, ambiguous, or has mismatched origin URL ({rej}).",
            target.display_path.display()
        )));
    }
    Ok(())
}

pub(super) async fn enforce_bare_repo_config(
    target: &PinnedGitTarget<'_>,
    canonical_url: &HttpsRepoUrl,
    fetch_url: &str,
    is_new_staging: bool,
) -> Result<(), ManagedRepoError> {
    let hooks = null_hooks_path();
    pinned_ok(
        target,
        &["config", "core.hooksPath", hooks],
        "Could not disable repository hooks",
    )
    .await?;
    if is_new_staging {
        pinned_ok(
            target,
            &["config", MANAGED_CANONICAL_URL_KEY, canonical_url.as_str()],
            "Could not record managed repository identity",
        )
        .await?;
        pinned_ok(
            target,
            &["remote", "add", "origin", "--", fetch_url],
            "Could not configure origin",
        )
        .await?;
    }
    pinned_ok(
        target,
        &["config", "remote.origin.fetch", MANAGED_REPO_FETCH_REFSPEC],
        "Could not configure fetch refspec",
    )
    .await?;
    let _ = pinned_lenient(target, &["config", "--unset-all", "remote.origin.mirror"]).await;
    Ok(())
}

pub(super) async fn run_hardened_origin_fetch(
    target: &PinnedGitTarget<'_>,
    env: &[(String, String)],
    guard: Option<&HttpsConnectGuard>,
    on_line: Option<LineSink<'_>>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(), ManagedRepoError> {
    let out = run_pinned_git(
        target,
        &[
            "fetch",
            "--progress",
            "--no-tags",
            "--prune",
            "--",
            "origin",
        ],
        env,
        true,
        MANAGED_REPO_FETCH_TOTAL,
        Some(MANAGED_REPO_FETCH_STALL),
        on_line,
        cancel,
    )
    .await?;
    if !out.success() {
        if let Some(reason) = guard.and_then(HttpsConnectGuard::denial_reason) {
            return Err(ManagedRepoError::UnsafePath(reason));
        }
        let hint = out.stderr.trim();
        let detail = if hint.is_empty() {
            "git fetch origin failed".to_owned()
        } else {
            hint.to_owned()
        };
        return Err(ManagedRepoError::Fetch(detail));
    }
    Ok(())
}

/// Strictly synchronizes `refs/remotes/origin/HEAD` and bare detached `HEAD` (P1-6).
///
/// Propagates errors from `remote set-head`, `ls-remote`, and `update-ref`; distinguishes an empty
/// upstream repository from failed discovery; never guesses `main`/`master` on failure; and
/// verifies detached `HEAD` points to the resolved commit before returning.
pub(super) async fn sync_default_head(
    target: &PinnedGitTarget<'_>,
    canonical_url: &HttpsRepoUrl,
    env: &[(String, String)],
    guard: Option<&HttpsConnectGuard>,
) -> Result<Option<String>, ManagedRepoError> {
    let _ = canonical_url;
    #[cfg(any(test, feature = "test-support"))]
    if super::test_hooks::should_fail_head_sync(canonical_url.as_str()) {
        return Err(ManagedRepoError::Fetch(
            "Injected default-branch discovery failure.".into(),
        ));
    }

    let set_head = run_pinned_git(
        target,
        &["remote", "set-head", "origin", "-a"],
        env,
        true,
        QUICK,
        None,
        None,
        None,
    )
    .await?;

    if !set_head.success() {
        if let Some(reason) = guard.and_then(HttpsConnectGuard::denial_reason) {
            return Err(ManagedRepoError::UnsafePath(reason));
        }
        let any_ref = pinned_lenient(
            target,
            &["for-each-ref", "--count=1", "refs/remotes/origin"],
        )
        .await?;
        if any_ref.is_empty() {
            return Err(ManagedRepoError::Fetch(
                "Upstream repository has no branches or commits.".into(),
            ));
        }
        let stderr_hint = set_head.stderr.trim();
        let detail = if stderr_hint.is_empty() {
            "git remote set-head origin -a failed".to_owned()
        } else {
            format!("Could not discover upstream default branch: {stderr_hint}")
        };
        return Err(ManagedRepoError::Fetch(detail));
    }

    let origin_head = pinned_lenient(
        target,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )
    .await?;

    let (default_branch, target_sha) = if !origin_head.is_empty() {
        let sha = pinned_lenient(
            target,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{origin_head}^{{commit}}"),
            ],
        )
        .await?;
        if sha.is_empty() {
            return Err(ManagedRepoError::Fetch(format!(
                "Upstream default branch {origin_head} did not resolve to a commit."
            )));
        }
        let branch = origin_head
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned);
        (branch, sha)
    } else {
        let ls = run_pinned_git(
            target,
            &["ls-remote", "--quiet", "origin", "HEAD"],
            env,
            true,
            QUICK,
            None,
            None,
            None,
        )
        .await?;
        if !ls.success() {
            if let Some(reason) = guard.and_then(HttpsConnectGuard::denial_reason) {
                return Err(ManagedRepoError::UnsafePath(reason));
            }
            return Err(ManagedRepoError::Fetch(format!(
                "Could not resolve upstream HEAD: {}",
                ls.stderr.trim()
            )));
        }
        let head_sha = ls
            .stdout
            .lines()
            .find_map(|line| {
                let mut parts = line.split_whitespace();
                let sha = parts.next()?;
                let name = parts.next()?;
                (name == "HEAD" && !sha.is_empty()).then(|| sha.to_owned())
            })
            .ok_or_else(|| {
                ManagedRepoError::Fetch(
                    "Upstream repository did not advertise a default branch or HEAD commit.".into(),
                )
            })?;
        let verified = pinned_lenient(
            target,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{head_sha}^{{commit}}"),
            ],
        )
        .await?;
        if verified.is_empty() {
            return Err(ManagedRepoError::Fetch(
                "Upstream HEAD commit was not present after fetch.".into(),
            ));
        }
        (None, verified)
    };

    pinned_ok(
        target,
        &["update-ref", "--no-deref", "HEAD", &target_sha],
        "Could not update managed bare HEAD",
    )
    .await?;
    let confirmed = pinned_lenient(target, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    if confirmed != target_sha {
        return Err(ManagedRepoError::Fetch(
            "Managed bare repository HEAD verification mismatch after synchronization.".into(),
        ));
    }
    Ok(default_branch)
}
