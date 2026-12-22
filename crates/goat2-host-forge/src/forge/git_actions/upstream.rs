//! Base resolution for status (GitVcsDriverCore.ts:1155-1325 @ 064e2b2814d).
use super::*;

async fn exists(git: &Git, cwd: &Path, reference: &str) -> bool {
    git.run(
        "git_actions.base.exists",
        cwd,
        &["show-ref", "--verify", "--quiet", reference],
        GitOptions {
            allow_non_zero_exit: true,
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .is_ok_and(|out| out.success())
}

async fn comparison(git: &Git, cwd: &Path, base: &str) -> Option<String> {
    let reference = if base.starts_with("refs/heads/") || base.starts_with("refs/remotes/") {
        base.to_owned()
    } else if base.contains('/') && !base.starts_with("refs/") {
        format!("refs/remotes/{base}")
    } else {
        return None;
    };
    exists(git, cwd, &reference).await.then_some(reference)
}

async fn tracked_base(git: &Git, cwd: &Path, branch: &str) -> Option<String> {
    let expr = format!("{branch}@{{upstream}}");
    let out = git
        .run(
            "git_actions.base.tracked",
            cwd,
            &["rev-parse", "--symbolic-full-name", &expr],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let value = out.stdout.trim();
    (out.success() && value.starts_with("refs/remotes/")).then(|| value.to_owned())
}

/// The base recorded for a branch and its full ref. Both come from one generation of keys, so a ref
/// left by an earlier build never overrides a newer base.
pub(super) async fn recorded_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
) -> (Option<String>, Option<String>) {
    for key in ["goat2-merge-base", "t3-merge-base"] {
        let base = read_config_value(git, cwd, &format!("branch.{branch}.{key}")).await;
        let full = read_config_value(git, cwd, &format!("branch.{branch}.{key}-ref")).await;
        if base.is_some() || full.is_some() {
            return (base, full);
        }
    }
    (None, None)
}

/// Port of resolveBaseBranchForNoUpstream.
pub(super) async fn resolve_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
    remote: Option<&str>,
    default: Option<&str>,
) -> Option<String> {
    let legacy_key = format!("branch.{branch}.gh-merge-base");
    let (recorded, full) = recorded_base(git, cwd, branch).await;
    let base = match recorded {
        Some(v) => Some(v),
        None => read_config_value(git, cwd, &legacy_key).await,
    };
    let mut selected = None;
    if let Some(full) = full
        .as_deref()
        .filter(|f| f.starts_with("refs/heads/") || f.starts_with("refs/remotes/"))
    {
        selected = comparison(git, cwd, full).await;
    }
    if selected.is_none()
        && let Some(base) = base.as_deref()
    {
        selected = comparison(git, cwd, base).await;
        if selected.is_some() && base.contains('/') && !base.starts_with("refs/") {
            let local = format!("refs/heads/{base}");
            if exists(git, cwd, &local).await {
                selected = Some(local);
            }
        }
        if selected.is_none() && base != branch {
            selected = tracked_base(git, cwd, base).await;
        }
    }
    if selected.is_none() {
        for candidate in [base.as_deref(), default, Some("main"), Some("master")]
            .into_iter()
            .flatten()
        {
            let normalized = candidate
                .strip_prefix("origin/")
                .or_else(|| remote.and_then(|r| candidate.strip_prefix(&format!("{r}/"))))
                .unwrap_or(candidate);
            if normalized.is_empty() || normalized == branch {
                continue;
            }
            if let Some(remote) = remote {
                let reference = format!("refs/remotes/{remote}/{normalized}");
                if exists(git, cwd, &reference).await {
                    selected = Some(reference);
                    break;
                }
            }
            let reference = format!("refs/heads/{normalized}");
            if exists(git, cwd, &reference).await {
                selected = Some(reference);
                break;
            }
        }
    }
    selected
}

/// Port of computeAheadCountAgainstBase (GitVcsDriverCore.ts:1302-1325 @ 064e2b2814d).
pub(super) async fn ahead_against_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
    remote: Option<&str>,
    default: Option<&str>,
) -> u32 {
    let Some(base) = resolve_base(git, cwd, branch, remote, default).await else {
        return 0;
    };
    let range = format!("{base}..HEAD");
    git.run(
        "git_actions.base.ahead",
        cwd,
        &["rev-list", "--count", "--end-of-options", &range],
        GitOptions {
            allow_non_zero_exit: true,
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .ok()
    .filter(|out| out.success())
    .and_then(|out| out.stdout.trim().parse().ok())
    .unwrap_or(0)
}
