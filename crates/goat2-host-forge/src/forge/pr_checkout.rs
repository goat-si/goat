//! PR checkout behavior adapted from v1 GitManager.ts:2420-2744.
use super::{ForgeHost, ForgeHostError};
use crate::forge::checkout_info::CheckoutInfo;
use crate::worktree::create::{CreateWorktreeInput, create_worktree, release_worktree};
use crate::worktree::git::{Git, GitOptions, NON_INTERACTIVE_ENV};
use crate::worktree::list::list_worktrees;
use goat2_contracts::{
    GitPreparePullRequestThreadMode, GitPreparePullRequestThreadResult, GitPullRequestReference,
    GitResolvedPullRequest, PullRequestRef,
};
use std::num::NonZeroU32;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

#[path = "pr_checkout_branch_name.rs"]
mod branch_name;
use branch_name::sanitize_branch_fragment;

#[path = "pr_checkout_transaction.rs"]
mod transaction;
use transaction::{CheckoutUndo, stage_heads, verify_released_worktree};

impl ForgeHost {
    pub async fn git_prepare_pull_request_thread(
        &self,
        cwd: PathBuf,
        reference: GitPullRequestReference,
        mode: GitPreparePullRequestThreadMode,
        allowed_worktree: std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    ) -> Result<GitPreparePullRequestThreadResult, ForgeHostError> {
        if !self.serves_forge() {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".into(),
            ));
        }
        let reference = match reference {
            GitPullRequestReference::Ref(r) => r,
            GitPullRequestReference::Number(n) => self.checkout_reference(&cwd, n).await?,
            GitPullRequestReference::Text(s) => {
                let n = if let Some(n) = pull_request_number(&s) {
                    n
                } else {
                    let parsed = url::Url::parse(&s).map_err(|_| {
                        ForgeHostError::InvalidRequest("Invalid pull request reference.".into())
                    })?;
                    let number = parsed
                        .path()
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .and_then(|n| n.parse::<NonZeroU32>().ok())
                        .ok_or_else(|| {
                            ForgeHostError::InvalidRequest("Invalid pull request reference.".into())
                        })?;
                    let expected = self.checkout_reference(&cwd, number).await?;
                    if !url_matches_pr(&parsed, &expected)
                        || parsed.scheme() != "https"
                        || !parsed.username().is_empty()
                        || parsed.password().is_some()
                    {
                        return Err(ForgeHostError::InvalidRequest(
                            "The pull request URL does not match this repository.".into(),
                        ));
                    }
                    number
                };
                self.checkout_reference(&cwd, n).await?
            }
        };
        let primary = primary_remote(&self.git, &cwd).await?;
        let origin = remote_config_url(&self.git, &cwd, &primary).await?;
        let parsed_origin = parse_checkout_origin(&origin);
        if parsed_origin.is_none() && origin.contains("://") && !origin.starts_with("file://") {
            return Err(ForgeHostError::InvalidRequest(
                "The Git remote does not identify a supported repository.".into(),
            ));
        }
        if let Some((host, repo)) = parsed_origin
            && (!host.eq_ignore_ascii_case(&reference.host)
                || !repo.eq_ignore_ascii_case(&reference.repository))
        {
            return Err(ForgeHostError::InvalidRequest(
                "The pull request does not belong to this repository.".into(),
            ));
        }
        let info = self
            .pull_request_checkout_info(cwd.clone(), reference.clone())
            .await?;
        let url = url::Url::parse(&info.url).map_err(|_| {
            ForgeHostError::Failed("Invalid pull request URL from provider.".into())
        })?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !url_matches_pr(&url, &reference)
        {
            return Err(ForgeHostError::Failed(
                "Pull request URL does not match the requested repository.".into(),
            ));
        }
        let (summary, _) = self
            .pull_request_get(cwd.clone(), reference, false, true)
            .await?;
        if info.number != summary.number
            || info.head_branch != summary.head_branch
            || info.base_branch != summary.base_branch
            || info.url != summary.url
        {
            return Err(ForgeHostError::Precondition(
                "The pull request changed while it was being read; try again.".into(),
            ));
        }
        if !matches!(
            &summary.state,
            goat2_contracts::PullRequestState::Open
                | goat2_contracts::PullRequestState::Closed
                | goat2_contracts::PullRequestState::Merged
        ) {
            return Err(ForgeHostError::Failed(
                "The pull request has an unsupported state.".into(),
            ));
        }
        let common = super::resolve_common_dir(&self.git, &cwd)
            .await?
            .ok_or_else(|| ForgeHostError::Precondition("Not a Git repository.".into()))?;
        let lock = self.repo_lock(common);
        let git = self.git.clone();
        let data_dir = self.data_dir.clone();
        let work_cwd = cwd.clone();
        let work_info = info.clone();
        let cache = self.discovery_cache.clone();
        // The task owns the repository lock until Git and any compensating actions finish, even
        // if the requesting socket disappears. The durable receipt remains unknown on disconnect.
        let task = tokio::spawn(async move {
            let _guard = lock.lock_owned().await;
            let result = match mode {
                GitPreparePullRequestThreadMode::Local => {
                    checkout_local(&git, &work_cwd, &work_info)
                        .await
                        .map(|(b, on)| (b, None, on))
                }
                GitPreparePullRequestThreadMode::Worktree => checkout_worktree(
                    &git,
                    &work_cwd,
                    &work_info,
                    &data_dir.join("worktrees"),
                    allowed_worktree,
                )
                .await
                .map(|(b, p, on)| (b, Some(p.to_string_lossy().into_owned()), on)),
            };
            let canonical = std::fs::canonicalize(&work_cwd).unwrap_or(work_cwd);
            let mut cache = cache.lock().expect("forge discovery cache");
            let epoch = cache
                .epochs
                .get(&canonical)
                .copied()
                .unwrap_or(0)
                .wrapping_add(1);
            cache.epochs.insert(canonical.clone(), epoch);
            cache.entries.retain(|(key, _), _| key != &canonical);
            cache.inflight.retain(|(key, _), _| key != &canonical);
            result
        });
        let (branch, path, on_head) = task.await.map_err(|_| ForgeHostError::Partial {
            message: "The checkout task stopped before its outcome was confirmed.".into(),
            recovery: vec![
                "Inspect the repository and any newly created worktree before retrying.".into(),
            ],
        })??;
        Ok(GitPreparePullRequestThreadResult {
            pull_request: GitResolvedPullRequest {
                number: info.number,
                title: info.title,
                url: info.url,
                base_branch: info.base_branch,
                head_branch: info.head_branch,
                state: summary.state,
            },
            branch,
            worktree_path: path,
            is_on_pull_request_head: on_head,
        })
    }

    async fn checkout_reference(
        &self,
        cwd: &Path,
        number: NonZeroU32,
    ) -> Result<PullRequestRef, ForgeHostError> {
        let primary = primary_remote(&self.git, cwd).await?;
        let remote = remote_config_url(&self.git, cwd, &primary).await?;
        let (host, repository) = parse_checkout_origin(&remote).ok_or_else(|| {
            ForgeHostError::InvalidRequest(
                "The origin remote does not identify a supported repository.".into(),
            )
        })?;
        Ok(PullRequestRef {
            host,
            repository,
            number,
        })
    }
}

fn url_matches_host(url: &url::Url, expected: &str) -> bool {
    url.host_str().is_some_and(|host| {
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        authority.eq_ignore_ascii_case(expected)
    })
}

// v1 apps/server/src/git/gitPullRequestHelpers.ts:12-16.
fn pull_request_number(reference: &str) -> Option<NonZeroU32> {
    reference
        .strip_prefix('#')
        .unwrap_or(reference)
        .parse()
        .ok()
}

fn url_matches_pr(url: &url::Url, reference: &PullRequestRef) -> bool {
    if !url_matches_host(url, &reference.host) {
        return false;
    }
    let path = url.path().trim_end_matches('/').to_ascii_lowercase();
    let repo = reference.repository.to_ascii_lowercase();
    [
        format!("/{repo}/pull/{}", reference.number),
        format!("/{repo}/pulls/{}", reference.number),
        format!("/{repo}/-/merge_requests/{}", reference.number),
    ]
    .contains(&path)
}

fn parse_checkout_origin(remote: &str) -> Option<(String, String)> {
    if remote.chars().any(char::is_control) {
        return None;
    }
    let (host, path) = if remote.contains("://") {
        let url = url::Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "https" | "http" | "ssh" | "git") || url.password().is_some() {
            return None;
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str()?),
            None => url.host_str()?.to_owned(),
        };
        (host, url.path().trim_matches('/').to_owned())
    } else {
        let (authority, path) = remote.split_once(':')?;
        let host = authority.rsplit('@').next()?;
        if host.is_empty() || host.contains(['/', '\\', ' ']) {
            return None;
        }
        (host.to_owned(), path.trim_matches('/').to_owned())
    };
    let repo = path.strip_suffix(".git").unwrap_or(&path);
    if repo.split('/').count() < 2
        || repo
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return None;
    }
    Some((host.to_ascii_lowercase(), repo.to_owned()))
}

async fn primary_remote(git: &Git, cwd: &Path) -> Result<String, ForgeHostError> {
    let output = git
        .stdout("prCheckout.remotes", cwd, &["remote"])
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let names: Vec<&str> = output.lines().collect();
    names
        .iter()
        .find(|name| **name == "origin")
        .or_else(|| names.iter().find(|name| **name == "upstream"))
        .or_else(|| names.first())
        .map(|name| (*name).to_owned())
        .ok_or_else(|| {
            ForgeHostError::Precondition("No git remote is configured for this repository.".into())
        })
}

async fn remote_config_url(git: &Git, cwd: &Path, remote: &str) -> Result<String, ForgeHostError> {
    let key = format!("remote.{remote}.url");
    let urls = git
        .stdout(
            "prCheckout.remoteUrl",
            cwd,
            &["config", "--null", "--get-all", &key],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    urls.split('\0')
        .next()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| ForgeHostError::Precondition("The Git remote has no fetch URL.".into()))
}

#[derive(Debug, Clone)]
struct UpstreamPlan {
    remote: String,
    create_url: Option<String>,
}

async fn plan_upstream(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
) -> Result<UpstreamPlan, ForgeHostError> {
    let remote = if info.is_cross_repository {
        let repo = info
            .head_repository_name_with_owner
            .as_deref()
            .ok_or_else(|| {
                ForgeHostError::Precondition("The fork repository is unavailable.".into())
            })?;
        let parts: Vec<_> = repo.split('/').collect();
        if parts.len() < 2
            || parts.iter().any(|p| {
                p.is_empty()
                    || *p == "."
                    || *p == ".."
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return Err(ForgeHostError::InvalidRequest(
                "Invalid fork repository name.".into(),
            ));
        }
        let parsed = url::Url::parse(&info.url)
            .map_err(|_| ForgeHostError::InvalidRequest("Invalid pull request URL.".into()))?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.host_str().is_none()
        {
            return Err(ForgeHostError::InvalidRequest(
                "Invalid pull request URL.".into(),
            ));
        }
        let origin = parsed.origin().ascii_serialization();
        let target_host = parsed
            .host_str()
            .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid pull request URL.".into()))?;
        let primary = primary_remote(git, cwd).await?;
        let configured = remote_config_url(git, cwd, &primary).await?;
        let desired = if configured.starts_with("git@") && !configured.contains("://") {
            format!("git@{target_host}:{repo}.git")
        } else if configured.starts_with("ssh://") {
            let origin_ssh = url::Url::parse(&configured)
                .map_err(|_| ForgeHostError::InvalidRequest("Invalid SSH origin.".into()))?;
            if origin_ssh.username() != "git"
                || origin_ssh.password().is_some()
                || origin_ssh
                    .host_str()
                    .is_none_or(|h| !h.eq_ignore_ascii_case(target_host))
            {
                return Err(ForgeHostError::InvalidRequest("Invalid SSH origin.".into()));
            }
            let mut target = origin_ssh;
            target.set_path(&format!("/{repo}.git"));
            target.set_query(None);
            target.set_fragment(None);
            target.to_string()
        } else {
            format!("{origin}/{repo}.git")
        };
        let mut index = 1usize;
        loop {
            let name = if index == 1 {
                parts[0].to_owned()
            } else {
                format!("{}-{index}", parts[0])
            };
            let key = format!("remote.{name}.url");
            let current = transaction::optional_output(git, cwd, &["config", "--get", &key])
                .await?
                .map(|value| value.trim().to_owned())
                .unwrap_or_default();
            if current == desired {
                break UpstreamPlan {
                    remote: name,
                    create_url: None,
                };
            }
            if current.is_empty() {
                break UpstreamPlan {
                    remote: name,
                    create_url: Some(desired),
                };
            }
            index += 1;
        }
    } else {
        UpstreamPlan {
            remote: primary_remote(git, cwd).await?,
            create_url: None,
        }
    };
    Ok(remote)
}

async fn checkout_local(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
) -> Result<(String, bool), ForgeHostError> {
    ensure_no_tracked_changes(git, cwd, info.number.get()).await?;
    let mut branch_name = checkout_branch(git, cwd, info).await?;
    if branch_name_conflicts(git, cwd, &branch_name, info).await? {
        branch_name = unrelated_branch_alternative(git, cwd, info).await?;
    }
    let branch = &branch_name;
    validate_branch(git, cwd, branch).await?;
    let expected_ref = format!("refs/pull/{}/head", info.number);
    let gitlab_ref = format!("refs/merge-requests/{}/head", info.number);
    if info.head_ref != expected_ref && info.head_ref != gitlab_ref {
        return Err(ForgeHostError::InvalidRequest(
            "Invalid pull request head ref".into(),
        ));
    }
    let existing = branch_exists(git, cwd, branch).await?;
    let mut undo = CheckoutUndo::capture(git, cwd).await?;
    let heads = stage_heads(git, cwd, info, existing.then_some(branch.as_str())).await?;
    let result = async {
        if !existing {
            if transaction::branch_config_exists(git, cwd, branch).await? {
                return Err(ForgeHostError::Precondition(
                    "Branch configuration appeared during checkout; try again.".into(),
                ));
            }
            if git
                .stdout(
                    "prCheckout.createBranch",
                    cwd,
                    &["branch", "--", branch, &heads.target],
                )
                .await
                .is_err()
            {
                return Err(ForgeHostError::Partial {
                    message: "Could not confirm whether the PR branch was created.".into(),
                    recovery: vec![format!(
                        "Inspect branch {branch} and remove it only if it belongs to this checkout."
                    )],
                });
            }
            undo.created_branch = Some((branch.clone(), heads.target.clone()));
            transaction::mark_branch(git, cwd, branch, info, &mut undo).await?;
        }
        if undo.original_branch.as_deref() != Some(branch) {
            undo.switched_to = Some(branch.clone());
        }
        git.stdout(
            "prCheckout.switch",
            cwd,
            &["switch", "--no-overwrite-ignore", "--", branch],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        if existing && !branch_matches_pr(git, cwd, branch, info).await? {
            return Err(ForgeHostError::Precondition(
                "The branch no longer belongs to this pull request.".into(),
            ));
        }
        transaction::apply_upstream(git, cwd, info, branch, &heads, !existing, &mut undo).await?;
        if existing {
            if !branch_matches_pr(git, cwd, branch, info).await? {
                return Err(ForgeHostError::Precondition(
                    "The branch no longer belongs to this pull request.".into(),
                ));
            }
            undo.advanced_existing = true;
            let _ = git
                .run(
                    "prCheckout.refresh",
                    cwd,
                    &["merge", "--ff-only", "--no-overwrite-ignore", &heads.target],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        }
        let actual = git
            .stdout(
                "prCheckout.current",
                cwd,
                &["rev-parse", "--verify", "HEAD^{commit}"],
            )
            .await
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        Ok((branch.clone(), actual == heads.target))
    }
    .await;
    transaction::finish(git, cwd, &heads, &mut undo, result).await
}

async fn ensure_no_tracked_changes(
    git: &Git,
    cwd: &Path,
    number: u32,
) -> Result<(), ForgeHostError> {
    let status = git
        .stdout(
            "prCheckout.trackedChanges",
            cwd,
            &["status", "--porcelain", "--untracked-files=no"],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    if !status.is_empty() {
        return Err(ForgeHostError::Precondition(format!(
            "This repository has uncommitted changes. Commit or stash them before checking out pull request #{number} here, or check it out in its own folder."
        )));
    }
    Ok(())
}

async fn validate_branch(git: &Git, cwd: &Path, branch: &str) -> Result<(), ForgeHostError> {
    let validated = git
        .stdout(
            "prCheckout.validateBranch",
            cwd,
            &["check-ref-format", "--branch", branch],
        )
        .await
        .map_err(|e| ForgeHostError::InvalidRequest(e.to_string()))?;
    if validated != branch || branch.starts_with('-') {
        return Err(ForgeHostError::InvalidRequest(
            "Invalid pull request branch.".into(),
        ));
    }
    Ok(())
}

/// The branch a pull request is checked out on: one that already carries its marker, else a new name.
async fn checkout_branch(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
) -> Result<String, ForgeHostError> {
    let number = info.number.get();
    let head = &info.head_branch;
    if info.is_cross_repository {
        let suffix = sanitize_branch_fragment(head);
        let flat = format!("goat-pr-{number}-{}", suffix.replace('/', "-"));
        let refs = git
            .stdout(
                "prCheckout.branches",
                cwd,
                &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
            )
            .await
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        // The current name, the one earlier builds used, then the numbered fallbacks.
        let rank = |name: &str| -> Option<u64> {
            if name == format!("goat2/pr-{number}/{suffix}") {
                return Some(0);
            }
            if name == format!("t3code/pr-{number}/{suffix}") {
                return Some(1);
            }
            match name.strip_prefix(flat.as_str())? {
                "" => Some(2),
                rest => rest
                    .strip_prefix('-')?
                    .parse::<u32>()
                    .ok()
                    .map(|n| u64::from(n) + 2),
            }
        };
        let mut known: Vec<(u64, &str)> = refs
            .lines()
            .filter_map(|name| rank(name).map(|r| (r, name)))
            .collect();
        known.sort_unstable();
        for (_, name) in known {
            if branch_matches_pr(git, cwd, name, info).await? {
                return Ok(name.to_owned());
            }
        }
    }
    choose_branch(git, cwd, number, head, info.is_cross_repository).await
}

// Adapted from v1 apps/server/src/git/pullRequestBranchName.ts:6-61.
async fn choose_branch(
    git: &Git,
    cwd: &Path,
    number: u32,
    head: &str,
    cross: bool,
) -> Result<String, ForgeHostError> {
    if !cross {
        return Ok(head.to_owned());
    }
    let refs = git
        .stdout(
            "prCheckout.branches",
            cwd,
            &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let branches: Vec<&str> = refs.lines().collect();
    let creatable = |name: &str| {
        !branches.iter().any(|other| {
            (name.starts_with(other) && name.as_bytes().get(other.len()) == Some(&b'/'))
                || (other.starts_with(name) && other.as_bytes().get(name.len()) == Some(&b'/'))
        })
    };
    let suffix = sanitize_branch_fragment(head);
    // A pull request checked out by an earlier build keeps its branch.
    let legacy = format!("t3code/pr-{number}/{suffix}");
    if branches.contains(&legacy.as_str()) {
        return Ok(legacy);
    }
    let preferred = format!("goat2/pr-{number}/{suffix}");
    if creatable(&preferred) {
        return Ok(preferred);
    }
    let flat = format!("goat-pr-{number}-{}", suffix.replace('/', "-"));
    for n in 1u64.. {
        let candidate = if n == 1 {
            flat.clone()
        } else {
            format!("{flat}-{n}")
        };
        if creatable(&candidate) {
            return Ok(candidate);
        }
    }
    Err(ForgeHostError::Failed(
        "Cannot select a PR branch name.".into(),
    ))
}

async fn branch_exists(git: &Git, cwd: &Path, branch: &str) -> Result<bool, ForgeHostError> {
    let reference = format!("refs/heads/{branch}");
    Ok(transaction::ref_oid(git, cwd, &reference).await?.is_some())
}

/// The GOAT-owned marker identifies a PR; an upstream alone does not prove ownership.
fn pr_marker(info: &CheckoutInfo) -> Result<String, ForgeHostError> {
    let url = url::Url::parse(&info.url)
        .map_err(|_| ForgeHostError::InvalidRequest("Invalid pull request URL.".into()))?;
    let host = url
        .host_str()
        .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid pull request URL.".into()))?;
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let path = url.path().trim_end_matches('/');
    let suffixes = [
        format!("/pull/{}", info.number),
        format!("/pulls/{}", info.number),
        format!("/-/merge_requests/{}", info.number),
    ];
    let repo = suffixes
        .iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .map(|s| s.trim_start_matches('/'))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid pull request URL.".into()))?;
    Ok(format!("{authority}/{repo}#{}", info.number))
}

async fn branch_matches_pr(
    git: &Git,
    cwd: &Path,
    branch: &str,
    info: &CheckoutInfo,
) -> Result<bool, ForgeHostError> {
    let key = format!("branch.{branch}.goatPullRequest");
    let values =
        transaction::optional_output(git, cwd, &["config", "--null", "--get-all", &key]).await?;
    let marker = pr_marker(info)?;
    let mut values = values.as_deref().unwrap_or("").split_terminator('\0');
    Ok(values.next() == Some(marker.as_str()) && values.next().is_none())
}

async fn branch_name_conflicts(
    git: &Git,
    cwd: &Path,
    branch: &str,
    info: &CheckoutInfo,
) -> Result<bool, ForgeHostError> {
    if branch_exists(git, cwd, branch).await? {
        return Ok(!branch_matches_pr(git, cwd, branch, info).await?);
    }
    transaction::branch_config_exists(git, cwd, branch).await
}

async fn unrelated_branch_alternative(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
) -> Result<String, ForgeHostError> {
    let suffix = sanitize_branch_fragment(&info.head_branch);
    let flat = format!("goat-pr-{}-{}", info.number, suffix.replace('/', "-"));
    for n in 1u64.. {
        let candidate = if n == 1 {
            flat.clone()
        } else {
            format!("{flat}-{n}")
        };
        if branch_exists(git, cwd, &candidate).await? {
            if branch_matches_pr(git, cwd, &candidate, info).await? {
                return Ok(candidate);
            }
            continue;
        }
        if transaction::branch_config_exists(git, cwd, &candidate).await? {
            continue;
        }
        let refs = git
            .stdout(
                "prCheckout.branches",
                cwd,
                &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
            )
            .await
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        if !refs.lines().any(|other| {
            (candidate.starts_with(other) && candidate.as_bytes().get(other.len()) == Some(&b'/'))
                || (other.starts_with(&candidate)
                    && other.as_bytes().get(candidate.len()) == Some(&b'/'))
        }) {
            return Ok(candidate);
        }
    }
    Err(ForgeHostError::Failed(
        "Cannot select a PR branch name.".into(),
    ))
}

async fn checkout_worktree(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
    default_dir: &Path,
    allowed_worktree: std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>,
) -> Result<(String, PathBuf, bool), ForgeHostError> {
    let head = &info.head_branch;
    validate_branch(git, cwd, head).await?;
    let mut branch = checkout_branch(git, cwd, info).await?;
    if branch_name_conflicts(git, cwd, &branch, info).await? {
        branch = unrelated_branch_alternative(git, cwd, info).await?;
    }
    let expected = format!("refs/pull/{}/head", info.number);
    let gitlab = format!("refs/merge-requests/{}/head", info.number);
    if info.head_ref != expected && info.head_ref != gitlab {
        return Err(ForgeHostError::InvalidRequest(
            "Invalid pull request head ref".into(),
        ));
    }
    let records = list_worktrees(git, "prCheckout.worktrees", cwd)
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let record = records
        .iter()
        .find(|r| r.branch.as_deref() == Some(branch.as_str()));
    if let Some(r) = record
        && (r.prunable
            || r.locked.is_some()
            || std::fs::canonicalize(&r.path).ok() == std::fs::canonicalize(cwd).ok())
    {
        return Err(ForgeHostError::Precondition(
            "The PR branch is already checked out in an unavailable worktree.".into(),
        ));
    }
    let repo = crate::worktree::create::repository_paths(git, cwd)
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let repo_name = repo.worktree_root.file_name().ok_or_else(|| {
        ForgeHostError::Precondition("Cannot determine the worktree allocation.".into())
    })?;
    let expected_parent = default_dir.join(repo_name);
    let expected_name = crate::worktree::names::generated_worktree_name(
        &branch,
        &repo.git_common_dir.to_string_lossy(),
    );
    let valid_target = |path: &Path| {
        let leaf_is_safe = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata.is_dir() && !metadata.file_type().is_symlink(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        };
        let Some(parent) = path.parent() else {
            return false;
        };
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let suffix = name
            .strip_prefix(&expected_name)
            .and_then(|s| s.strip_prefix('-'));
        let named = name == expected_name
            || suffix.is_some_and(|s| {
                !s.is_empty()
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && s.parse::<u64>().is_ok_and(|n| n >= 2)
            });
        leaf_is_safe
            && named
            && crate::worktree::directory::same_real_path(parent, &expected_parent)
            && crate::worktree::directory::is_managed_worktree_path(
                path,
                &[default_dir.to_path_buf()],
            )
            && allowed_worktree(path)
    };
    if let Some(r) = record
        && !valid_target(&r.path)
    {
        return Err(ForgeHostError::Precondition(
            "The PR branch is checked out in another or unallocated worktree.".into(),
        ));
    }
    let path = if let Some(r) = record {
        r.path.clone()
    } else {
        crate::worktree::names::available_worktree_path(&expected_parent.join(&expected_name))
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?
    };
    if !valid_target(&path) {
        return Err(ForgeHostError::Precondition(
            "The worktree allocation is unavailable.".into(),
        ));
    }
    // A new worktree needs room; refuse at the critical level before fetching anything, so a
    // request (from this machine or another) writes no refs or objects on a full disk. Reusing a
    // PR worktree is never refused, as in create_worktree.
    if record.is_none()
        && let Some(crate::worktree::space::SpaceLevel::Critical(detail)) =
            crate::worktree::space::disk_space(&path).map(crate::worktree::space::level)
    {
        return Err(ForgeHostError::Precondition(format!(
            "Not enough free disk space for a new worktree: {detail}. Free up space or run it on another machine."
        )));
    }
    let lease = crate::worktree::lease::try_lease(&path)
        .ok_or_else(|| ForgeHostError::Precondition("The worktree is in use.".into()))?;
    if !valid_target(&path) {
        return Err(ForgeHostError::Precondition(
            "The worktree became unavailable.".into(),
        ));
    }
    if record.is_some() {
        let check = crate::worktree::attach::check_worktree_path(
            git,
            cwd,
            &path,
            &[default_dir.to_path_buf()],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        if !check.same_repository || check.branch.as_deref() != Some(&branch) {
            return Err(ForgeHostError::Precondition(
                "The worktree changed while it was checked.".into(),
            ));
        }
    }
    let existing = branch_exists(git, cwd, &branch).await?;
    let mut undo = CheckoutUndo::capture(git, cwd).await?;
    undo.lease = Some(std::sync::Arc::new(lease));
    undo.allowed_worktree = Some(allowed_worktree.clone());
    let heads = stage_heads(git, cwd, info, existing.then_some(branch.as_str())).await?;
    let result = async {
        if !existing {
            if transaction::branch_config_exists(git, cwd, &branch).await? {
                return Err(ForgeHostError::Precondition("Branch configuration appeared during checkout; try again.".into()));
            }
            if git
                .stdout(
                    "prCheckout.createBranch",
                    cwd,
                    &["branch", "--", &branch, &heads.target],
                )
                .await
                .is_err()
            {
                return Err(ForgeHostError::Partial {
                    message: "Could not confirm whether the PR branch was created.".into(),
                    recovery: vec![format!(
                        "Inspect branch {branch} and remove it only if it belongs to this checkout."
                    )],
                });
            }
            undo.created_branch = Some((branch.clone(), heads.target.clone()));
            transaction::mark_branch(git, cwd, &branch, info, &mut undo).await?;
        }
        if existing && !branch_matches_pr(git, cwd, &branch, info).await? {
            return Err(ForgeHostError::Precondition(
                "The branch no longer belongs to this pull request.".into(),
            ));
        }
        transaction::apply_upstream(git, cwd, info, &branch, &heads, !existing, &mut undo).await?;
        if record.is_none() {
            let input = CreateWorktreeInput {
                cwd: cwd.to_path_buf(),
                ref_name: branch.clone(),
                new_branch: None,
                base_ref_name: None,
                path: Some(path.clone()),
                worktrees_directory: String::new(),
                default_dir: default_dir.to_path_buf(),
                home: crate::worktree::home_path::host_home(),
                submodules: None,
                skip_setup_hook: true,
                gate_post_checkout_hook:
                    crate::worktree::setup_script::worktree_hook_digest_enforcement_env_opted_in(),
                reuse_existing_branch: false,
                adopt_existing_checkout: false,
                carry_snapshot: None,
                carry_snapshot_oid: None,
            };
            let created = match create_worktree(git, &input, &|_| {}).await {
                Ok(created) => created,
                Err(error) => {
                    if path.exists() || list_worktrees(git, "prCheckout.worktrees", cwd).await.ok().is_some_and(|rows| rows.iter().any(|row| crate::worktree::directory::same_real_path(&row.path, &path))) {
                        return Err(ForgeHostError::Partial { message: "Could not confirm who owns a worktree left at the requested allocation.".into(), recovery: vec![format!("Inspect the worktree at {} and remove it only if it belongs to this checkout.", path.display())] });
                    }
                    return Err(ForgeHostError::Failed(error.to_string()));
                }
            };
            undo.created_worktree = Some(created.path.clone());
            release_worktree(git, cwd, &created).await;
            verify_released_worktree(git, cwd, &path, &branch).await?;
            if created.path != path || !valid_target(&path) {
                return Err(ForgeHostError::Precondition(
                    "The worktree allocation changed.".into(),
                ));
            }
        }
        if !valid_target(&path) {
            return Err(ForgeHostError::Precondition(
                "The worktree became unavailable.".into(),
            ));
        }
        let status = git
            .stdout(
                "prCheckout.trackedChanges",
                &path,
                &["status", "--porcelain", "--untracked-files=no"],
            )
            .await
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        if status.is_empty() {
            if existing && !branch_matches_pr(git, cwd, &branch, info).await? {
                return Err(ForgeHostError::Precondition(
                    "The branch no longer belongs to this pull request.".into(),
                ));
            }
            if existing {
                undo.advanced_existing = true;
            }
            let _ = git
                .run(
                    "prCheckout.refresh",
                    &path,
                    &[
                        "merge",
                        "--ff-only",
                        "--no-overwrite-ignore",
                        "--quiet",
                        &heads.target,
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        }
        let actual = git
            .stdout(
                "prCheckout.current",
                &path,
                &["rev-parse", "--verify", "HEAD^{commit}"],
            )
            .await
            .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
        Ok((branch.clone(), path.clone(), actual == heads.target))
    }
    .await;
    let (branch, path, on_head) = transaction::finish(git, cwd, &heads, &mut undo, result).await?;
    let returned_path = if let Some(r) = record {
        let allocated = expected_parent.join(r.path.file_name().ok_or_else(|| {
            ForgeHostError::Precondition("The worktree allocation is unavailable.".into())
        })?);
        if crate::worktree::directory::same_real_path(&allocated, &r.path) {
            allocated
        } else {
            path
        }
    } else {
        path
    };
    Ok((branch, returned_path, on_head))
}

#[cfg(test)]
#[path = "pr_checkout_tests.rs"]
mod tests;
