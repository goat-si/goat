//! The base a branch is compared with in the Changes tab's `branch` scope (lane P3-D), ported from
//! v1 apps/server/src/vcs/GitVcsDriverCore.ts @ 916b5ccc1b2: `resolveComparisonBaseRef` (:1168-1186),
//! `resolveTrackedRemoteBaseRef` (:1188-1203), `resolveBaseBranchForNoUpstream` (:1205-1315, with
//! `allowRemoteOfCurrent`), `findPrimaryRemoteName` (:1056-1063), `resolveDefaultBranchName` /
//! primaryDefaultBranch.ts:6-26 and `resolveReviewMergeBase` (:2729-2771); config keys from
//! gitBranchBaseKeys.ts (`branch.<b>.goat2-merge-base`, legacy `t3-merge-base` and `gh-merge-base`) and
//! their `-ref` companions. One git call per question, run as the checkpoint git runner does.
use std::path::Path;

use super::git::Git;

/// v1 `DEFAULT_BASE_BRANCH_CANDIDATES` (GitVcsDriverCore.ts:205).
const DEFAULT_BASE_BRANCH_CANDIDATES: [&str; 2] = ["main", "master"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Base {
    base_ref: String,
    comparison_ref: String,
}

/// Where the branch scope compares from: the base's name (`None`: none found, so HEAD, as v1) and
/// the commit to diff from (`None`: HEAD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeBase {
    pub base_ref: Option<String>,
    pub merge_base: Option<String>,
}

async fn succeeds(cwd: &Path, args: &[&str]) -> bool {
    matches!(Git::new(cwd, args).allow_nonzero().run().await, Ok(out) if out.code == 0)
}

async fn stdout_line(cwd: &Path, args: &[&str]) -> Option<String> {
    match Git::new(cwd, args).allow_nonzero().run().await {
        Ok(out) if out.code == 0 => Some(out.line()),
        _ => None,
    }
}

async fn config(cwd: &Path, key: &str) -> Option<String> {
    stdout_line(cwd, &["config", "--get", key])
        .await
        .filter(|v| !v.is_empty())
}

async fn branch_exists(cwd: &Path, name: &str) -> bool {
    succeeds(
        cwd,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
    .await
}

async fn remote_branch_exists(cwd: &Path, remote: &str, name: &str) -> bool {
    succeeds(
        cwd,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{remote}/{name}"),
        ],
    )
    .await
}

/// v1 `resolveComparisonBaseRef`: a full ref, or `remote/branch` read as a remote ref.
async fn comparison_base_ref(cwd: &Path, base_ref: &str) -> Option<Base> {
    let comparison_ref =
        if base_ref.starts_with("refs/heads/") || base_ref.starts_with("refs/remotes/") {
            base_ref.to_owned()
        } else if base_ref.contains('/') && !base_ref.starts_with("refs/") {
            format!("refs/remotes/{base_ref}")
        } else {
            return None;
        };
    succeeds(cwd, &["show-ref", "--verify", "--quiet", &comparison_ref])
        .await
        .then(|| Base {
            base_ref: base_ref.to_owned(),
            comparison_ref,
        })
}

/// v1 `resolveTrackedRemoteBaseRef`: the branch's upstream, when it is a remote branch.
async fn tracked_remote_base_ref(cwd: &Path, ref_name: &str) -> Option<Base> {
    let full = stdout_line(
        cwd,
        &[
            "rev-parse",
            "--symbolic-full-name",
            &format!("{ref_name}@{{upstream}}"),
        ],
    )
    .await?;
    let short = full.strip_prefix("refs/remotes/")?.to_owned();
    Some(Base {
        base_ref: short,
        comparison_ref: full,
    })
}

/// v1 `findPrimaryRemoteName`: `origin` when it exists, else the first remote git lists.
pub(super) async fn primary_remote(cwd: &Path) -> Option<String> {
    let out = Git::new(cwd, ["remote"]).allow_nonzero().run().await.ok()?;
    if out.code != 0 {
        return None;
    }
    let names: Vec<String> = out
        .text()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if names.iter().any(|n| n == "origin") {
        return Some("origin".into());
    }
    names.into_iter().next()
}

/// v1 `resolveDefaultBranchName` (`remoteHeadRefArgs`, `parseDefaultBranchFromRemoteHeadRef`).
async fn remote_default_branch(cwd: &Path, remote: &str) -> Option<String> {
    let full = stdout_line(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--symbolic-full-name",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
    )
    .await?;
    let name = full.strip_prefix(&format!("refs/remotes/{remote}/"))?;
    (!name.is_empty() && name != "HEAD").then(|| name.to_owned())
}

/// The recorded base of a branch and its full ref. Both come from one generation of keys, so a ref
/// left by an earlier build never overrides a newer base.
async fn recorded_base(cwd: &Path, branch: &str) -> (Option<String>, Option<String>) {
    for key in ["goat2-merge-base", "t3-merge-base"] {
        let base = config(cwd, &format!("branch.{branch}.{key}")).await;
        let full = config(cwd, &format!("branch.{branch}.{key}-ref")).await;
        if base.is_some() || full.is_some() {
            return (base, full);
        }
    }
    (None, None)
}

/// v1 `resolveBaseBranchForNoUpstream` with `allowRemoteOfCurrent: true` (the review path).
async fn base_for_branch(cwd: &Path, ref_name: &str) -> Option<Base> {
    let (recorded, configured_ref) = recorded_base(cwd, ref_name).await;
    if let Some(configured) = configured_ref
        .as_deref()
        .filter(|r| r.starts_with("refs/heads/") || r.starts_with("refs/remotes/"))
        && let Some(base) = comparison_base_ref(cwd, configured).await
    {
        let short = configured.trim_start_matches("refs/remotes/");
        let base_ref = if branch_exists(cwd, short).await {
            configured.to_owned()
        } else {
            short.to_owned()
        };
        return Some(Base { base_ref, ..base });
    }
    let configured_branch = match recorded {
        Some(v) => v,
        None => config(cwd, &format!("branch.{ref_name}.gh-merge-base"))
            .await
            .unwrap_or_default(),
    };
    let configured_base = comparison_base_ref(cwd, &configured_branch).await;
    if configured_base.is_some()
        && configured_branch.contains('/')
        && !configured_branch.starts_with("refs/")
        && branch_exists(cwd, &configured_branch).await
    {
        let comparison_ref = format!("refs/heads/{configured_branch}");
        return Some(Base {
            base_ref: comparison_ref.clone(),
            comparison_ref,
        });
    }
    if let Some(base) = configured_base {
        return Some(base);
    }
    if !configured_branch.is_empty()
        && configured_branch != ref_name
        && let Some(base) = tracked_remote_base_ref(cwd, &configured_branch).await
    {
        return Some(base);
    }
    let primary = primary_remote(cwd).await;
    let mut candidates: Vec<Option<String>> = vec![Some(configured_branch)];
    candidates.push(match &primary {
        Some(remote) => remote_default_branch(cwd, remote).await,
        None => None,
    });
    candidates.extend(
        DEFAULT_BASE_BRANCH_CANDIDATES
            .iter()
            .map(|c| Some((*c).to_owned())),
    );
    for candidate in candidates.into_iter().flatten() {
        if candidate.is_empty() {
            continue;
        }
        let remote_prefix = primary
            .as_deref()
            .filter(|r| *r != "origin")
            .map(|r| format!("{r}/"));
        let normalized = if let Some(rest) = candidate.strip_prefix("origin/") {
            rest.to_owned()
        } else if let Some(rest) = remote_prefix
            .as_deref()
            .and_then(|p| candidate.strip_prefix(p))
        {
            rest.to_owned()
        } else {
            candidate.clone()
        };
        if normalized.is_empty() {
            continue;
        }
        if normalized == ref_name {
            if let Some(base) = tracked_remote_base_ref(cwd, ref_name).await {
                return Some(base);
            }
            if let Some(remote) = &primary
                && remote_branch_exists(cwd, remote, &normalized).await
            {
                return Some(Base {
                    base_ref: format!("{remote}/{normalized}"),
                    comparison_ref: format!("refs/remotes/{remote}/{normalized}"),
                });
            }
            continue;
        }
        if let Some(remote) = &primary
            && remote_branch_exists(cwd, remote, &normalized).await
        {
            return Some(Base {
                base_ref: format!("{remote}/{normalized}"),
                comparison_ref: format!("refs/remotes/{remote}/{normalized}"),
            });
        }
        if branch_exists(cwd, &normalized).await {
            return Some(Base {
                comparison_ref: format!("refs/heads/{normalized}"),
                base_ref: normalized,
            });
        }
    }
    None
}

/// The folder's branch (`None` on a detached HEAD); an unborn branch has its name. The full ref with
/// `refs/heads/` stripped, as v1 reads it: `--short` prints `heads/x` when a tag is also named `x` (review r1).
pub async fn head_branch(cwd: &Path) -> Option<String> {
    stdout_line(cwd, &["symbolic-ref", "--quiet", "HEAD"])
        .await
        .and_then(|full| full.strip_prefix("refs/heads/").map(str::to_owned))
        .filter(|b| !b.is_empty())
}

/// v1 `resolveReviewMergeBase`: an explicit base (as the client named it) or the branch's base,
/// then `git merge-base`; no base means HEAD. Err: the message the list shows.
pub async fn review_merge_base(
    cwd: &Path,
    branch: Option<&str>,
    explicit: Option<&str>,
) -> Result<MergeBase, String> {
    let base = match explicit {
        Some(explicit) => {
            // A client-named ref is never read as an option.
            if explicit.starts_with('-') {
                return Err(format!("'{explicit}' is not a branch."));
            }
            match comparison_base_ref(cwd, explicit).await {
                Some(base) => Some(base),
                None => Some(Base {
                    base_ref: explicit.to_owned(),
                    comparison_ref: if !explicit.starts_with("refs/")
                        && branch_exists(cwd, explicit).await
                    {
                        format!("refs/heads/{explicit}")
                    } else {
                        explicit.to_owned()
                    },
                }),
            }
        }
        // v1 readBranchChangeTotals: a branch renamed after HEAD was read has no base.
        None => match branch {
            Some(branch) if branch_exists(cwd, branch).await => base_for_branch(cwd, branch).await,
            _ => None,
        },
    };
    let Some(Base {
        base_ref,
        comparison_ref,
    }) = base
    else {
        return Ok(MergeBase {
            base_ref: None,
            merge_base: None,
        });
    };
    let out = Git::new(
        cwd,
        [
            "merge-base",
            "--end-of-options",
            comparison_ref.as_str(),
            "HEAD",
        ],
    )
    .allow_nonzero()
    .run()
    .await
    .map_err(|e| e.to_string())?;
    let merge_base = out.line();
    if out.code != 0 || merge_base.is_empty() {
        let head = succeeds(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"]).await;
        if explicit.is_none() && !head {
            return Ok(MergeBase {
                base_ref: None,
                merge_base: None,
            });
        }
        return Err(format!(
            "Could not find a common commit between '{base_ref}' and HEAD."
        ));
    }
    Ok(MergeBase {
        base_ref: Some(base_ref),
        merge_base: Some(merge_base),
    })
}
