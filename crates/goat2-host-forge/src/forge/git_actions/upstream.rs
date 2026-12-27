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

/// Escape all POSIX ERE metacharacters for `git config --get-regexp`.
fn escape_ere(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[derive(Default)]
struct BranchBaseConfig {
    goat2_base: Option<String>,
    goat2_ref: Option<String>,
    t3_base: Option<String>,
    t3_ref: Option<String>,
    gh_base: Option<String>,
}

/// Read all five branch merge-base config keys in a single `git config --null --get-regexp` spawn
/// (falling back to individual `read_config_value` calls only if `--get-regexp` exits > 1).
async fn read_branch_base_configs(git: &Git, cwd: &Path, branch: &str) -> BranchBaseConfig {
    let pattern = format!(
        "^branch\\.{}\\.(goat2-merge-base(-ref)?|t3-merge-base(-ref)?|gh-merge-base)$",
        escape_ere(branch)
    );
    let out = git
        .run(
            "git_actions.base.config",
            cwd,
            &["config", "--null", "--get-regexp", "--", &pattern],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await;
    match out {
        Ok(out)
            if (out.exit_code == Some(0) || out.exit_code == Some(1))
                && !out.stdout_truncated
                && !out.stdout_unfinished =>
        {
            let mut cfg = BranchBaseConfig::default();
            if out.exit_code == Some(1) {
                return cfg;
            }
            for rec in out.stdout.split('\0').filter(|r| !r.is_empty()) {
                let (key, val) = rec.split_once('\n').unwrap_or((rec, ""));
                let Some(rest) = key
                    .get(..7)
                    .filter(|p| p.eq_ignore_ascii_case("branch."))
                    .and_then(|_| key.get(7..))
                else {
                    continue;
                };
                let Some((sub, var)) = rest.rsplit_once('.') else {
                    continue;
                };
                if sub != branch {
                    continue;
                }
                let trimmed = val.trim();
                let value = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                // Overwrite unconditionally (including `None` for empty/valueless entries) so
                // last-value-wins matches `git config --get`.
                if var.eq_ignore_ascii_case("goat2-merge-base") {
                    cfg.goat2_base = value;
                } else if var.eq_ignore_ascii_case("goat2-merge-base-ref") {
                    cfg.goat2_ref = value;
                } else if var.eq_ignore_ascii_case("t3-merge-base") {
                    cfg.t3_base = value;
                } else if var.eq_ignore_ascii_case("t3-merge-base-ref") {
                    cfg.t3_ref = value;
                } else if var.eq_ignore_ascii_case("gh-merge-base") {
                    cfg.gh_base = value;
                }
            }
            cfg
        }
        _ => BranchBaseConfig {
            goat2_base: read_config_value(git, cwd, &format!("branch.{branch}.goat2-merge-base"))
                .await,
            goat2_ref: read_config_value(
                git,
                cwd,
                &format!("branch.{branch}.goat2-merge-base-ref"),
            )
            .await,
            t3_base: read_config_value(git, cwd, &format!("branch.{branch}.t3-merge-base")).await,
            t3_ref: read_config_value(git, cwd, &format!("branch.{branch}.t3-merge-base-ref"))
                .await,
            gh_base: read_config_value(git, cwd, &format!("branch.{branch}.gh-merge-base")).await,
        },
    }
}

fn select_recorded_base(cfg: &BranchBaseConfig) -> (Option<String>, Option<String>) {
    if cfg.goat2_base.is_some() || cfg.goat2_ref.is_some() {
        return (cfg.goat2_base.clone(), cfg.goat2_ref.clone());
    }
    if cfg.t3_base.is_some() || cfg.t3_ref.is_some() {
        return (cfg.t3_base.clone(), cfg.t3_ref.clone());
    }
    (None, None)
}

/// The base recorded for a branch and its full ref. Both come from one generation of keys, so a ref
/// left by an earlier build never overrides a newer base.
pub(super) async fn recorded_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
) -> (Option<String>, Option<String>) {
    let cfg = read_branch_base_configs(git, cwd, branch).await;
    select_recorded_base(&cfg)
}

async fn check_exists(git: &Git, cwd: &Path, reference: &str, probed: &mut Vec<String>) -> bool {
    if !probed.iter().any(|r| r == reference) {
        probed.push(reference.to_owned());
    }
    exists(git, cwd, reference).await
}

async fn comparison_with_probes(
    git: &Git,
    cwd: &Path,
    base: &str,
    probed: &mut Vec<String>,
) -> Option<String> {
    let reference = if base.starts_with("refs/heads/") || base.starts_with("refs/remotes/") {
        base.to_owned()
    } else if base.contains('/') && !base.starts_with("refs/") {
        format!("refs/remotes/{base}")
    } else {
        return None;
    };
    check_exists(git, cwd, &reference, probed)
        .await
        .then_some(reference)
}

/// Port of resolveBaseBranchForNoUpstream, also returning every ref path probed via `show-ref` so
/// callers can cache the resolution and invalidate cleanly when any probed ref appears/disappears.
pub(super) async fn resolve_base_with_probes(
    git: &Git,
    cwd: &Path,
    branch: &str,
    remote: Option<&str>,
    default: Option<&str>,
) -> (Option<String>, Vec<String>) {
    let mut probed = Vec::new();
    let cfg = read_branch_base_configs(git, cwd, branch).await;
    let (recorded, full) = select_recorded_base(&cfg);
    let base = recorded.or(cfg.gh_base);
    let mut selected = None;
    if let Some(full) = full
        .as_deref()
        .filter(|f| f.starts_with("refs/heads/") || f.starts_with("refs/remotes/"))
    {
        selected = comparison_with_probes(git, cwd, full, &mut probed).await;
    }
    if selected.is_none()
        && let Some(base) = base.as_deref()
    {
        selected = comparison_with_probes(git, cwd, base, &mut probed).await;
        if selected.is_some() && base.contains('/') && !base.starts_with("refs/") {
            let local = format!("refs/heads/{base}");
            if check_exists(git, cwd, &local, &mut probed).await {
                selected = Some(local);
            }
        }
        if selected.is_none() && base != branch {
            selected = tracked_base(git, cwd, base).await;
            if let Some(ref resolved) = selected
                && !probed.iter().any(|r| r == resolved)
            {
                probed.push(resolved.clone());
            }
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
                if check_exists(git, cwd, &reference, &mut probed).await {
                    selected = Some(reference);
                    break;
                }
            }
            let reference = format!("refs/heads/{normalized}");
            if check_exists(git, cwd, &reference, &mut probed).await {
                selected = Some(reference);
                break;
            }
        }
    }
    (selected, probed)
}

/// Port of resolveBaseBranchForNoUpstream.
pub(super) async fn resolve_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
    remote: Option<&str>,
    default: Option<&str>,
) -> Option<String> {
    resolve_base_with_probes(git, cwd, branch, remote, default)
        .await
        .0
}

/// Count commits in `<base>..HEAD` when the base ref is already resolved.
pub(super) async fn ahead_against_resolved_base(git: &Git, cwd: &Path, base: Option<&str>) -> u32 {
    let Some(base) = base else {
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
