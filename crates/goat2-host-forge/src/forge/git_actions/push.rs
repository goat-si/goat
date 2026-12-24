//! Push destination selection: GitVcsDriverCore.ts:1085-1122,2101-2148 and
//! gitPushDestinationChecks.ts:58-111 @ 064e2b2814d.
use super::*;

#[derive(Debug)]
pub(super) struct Upstream {
    pub remote: String,
    pub branch: String,
    pub reference: String,
}
#[derive(Debug)]
pub(super) struct Destination {
    pub remote: String,
    pub branch: String,
    pub publishes: bool,
    pub upstream: Option<Upstream>,
    pub push_remote: Option<String>,
}

/// Contains a potentially credential-bearing URL; never log or derive Debug for this type.
pub(super) struct PinnedDestination {
    pub destination: Destination,
    pub push_url: String,
}

async fn configured_remote(git: &Git, cwd: &Path, branch: &str) -> Option<String> {
    match read_config_value(git, cwd, &format!("branch.{branch}.pushRemote")).await {
        Some(r) => Some(r),
        None => read_config_value(git, cwd, "remote.pushDefault").await,
    }
}

async fn push_remote(
    git: &Git,
    cwd: &Path,
    branch: &str,
    fallback: Option<&str>,
) -> Option<String> {
    if let Some(r) = configured_remote(git, cwd, branch).await {
        return Some(r);
    }
    if let Some(r) = fallback {
        return Some(r.to_owned());
    }
    resolve_primary_remote(git, cwd).await.ok().flatten()
}

fn alias(branch: &str, upstream: &Upstream) -> bool {
    // Deliberately stricter than v1 gitPushDestinationChecks.ts:69-75 @ 064e2b2814d:
    // suffix matches can confuse a slash-containing remote name with a local branch.
    branch == upstream.branch
}

pub(super) async fn destination(
    git: &Git,
    cwd: &Path,
    branch: &str,
    has_upstream: bool,
) -> Option<Destination> {
    let remote = read_config_value(git, cwd, &format!("branch.{branch}.remote")).await;
    let merge = read_config_value(git, cwd, &format!("branch.{branch}.merge")).await;
    let upstream = remote
        .as_deref()
        .zip(merge.as_deref())
        .and_then(|(remote, merge)| {
            let name = merge.strip_prefix("refs/heads/")?;
            Some(Upstream {
                remote: remote.to_owned(),
                branch: name.to_owned(),
                reference: if remote == "." {
                    name.to_owned()
                } else {
                    format!("{remote}/{name}")
                },
            })
        });
    if !has_upstream {
        let gone = upstream.filter(|u| u.remote != ".");
        let own = gone.as_ref().is_some_and(|u| alias(branch, u));
        let remote = push_remote(
            git,
            cwd,
            branch,
            if own {
                gone.as_ref().map(|u| u.remote.as_str())
            } else {
                None
            },
        )
        .await?;
        let target = if own {
            gone.as_ref()?.branch.clone()
        } else {
            // Safety differs from v1 gitPublishBranchName.ts:4-5 @ 064e2b2814d:
            // a local branch named origin/main is not an alias for main.
            branch.to_owned()
        };
        return Some(Destination {
            remote,
            branch: target,
            publishes: true,
            upstream: if own { None } else { gone },
            push_remote: None,
        });
    }
    let upstream = upstream?;
    if upstream.remote == "." {
        let remote = push_remote(git, cwd, branch, None).await?;
        return Some(Destination {
            remote,
            branch: branch.to_owned(),
            publishes: true,
            upstream: Some(upstream),
            push_remote: None,
        });
    }
    if alias(branch, &upstream) {
        let configured = configured_remote(git, cwd, branch)
            .await
            .filter(|r| r != &upstream.remote);
        let remote = configured
            .clone()
            .unwrap_or_else(|| upstream.remote.clone());
        return Some(Destination {
            remote,
            branch: upstream.branch.clone(),
            publishes: false,
            upstream: Some(upstream),
            push_remote: configured,
        });
    }
    let remote = push_remote(git, cwd, branch, None)
        .await
        .unwrap_or_else(|| upstream.remote.clone());
    Some(Destination {
        branch: branch.to_owned(),
        remote,
        publishes: true,
        upstream: Some(upstream),
        push_remote: None,
    })
}

async fn only_fetch_url(git: &Git, cwd: &Path, remote: &str) -> bool {
    let opts = || GitOptions {
        allow_non_zero_exit: true,
        env: non_interactive_env(),
        timeout: Some(QUICK_TIMEOUT),
        ..Default::default()
    };
    let fetch = git
        .run(
            "git_actions.push.fetch_url",
            cwd,
            &["remote", "get-url", "--", remote],
            opts(),
        )
        .await;
    let push = git
        .run(
            "git_actions.push.push_url",
            cwd,
            &["remote", "get-url", "--push", "--all", "--", remote],
            opts(),
        )
        .await;
    match (fetch, push) {
        (Ok(fetch), Ok(push)) if fetch.success() && push.success() => {
            fetch.stdout.ends_with('\n')
                && !fetch.stdout[..fetch.stdout.len() - 1].contains('\n')
                && fetch.stdout == push.stdout
        }
        _ => false,
    }
}

async fn contains_head(git: &Git, cwd: &Path, d: &Destination) -> bool {
    let reference = format!("refs/remotes/{}/{}", d.remote, d.branch);
    git.run(
        "git_actions.push.contains_head",
        cwd,
        &["merge-base", "--is-ancestor", "HEAD", &reference],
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

// GitVcsDriverCore.ts:2171-2173 @ 064e2b2814d refreshes the upstream before a
// push. Refresh exactly the refs that inform a skip; a failed fetch cannot
// turn stale local tracking data into a skip.
async fn refresh_branch(
    git: &Git,
    cwd: &Path,
    remote: &str,
    branch: &str,
    cancel: Option<&crate::worktree::git::CancellationToken>,
) -> bool {
    if validate_ref_name(remote, "remote").is_err() || validate_ref_name(branch, "branch").is_err()
    {
        return false;
    }
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    git.run(
        "git_actions.push.refresh_branch",
        cwd,
        &[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            remote,
            &refspec,
        ],
        GitOptions {
            allow_non_zero_exit: true,
            env: non_interactive_env(),
            timeout: Some(PUSH_TIMEOUT),
            cancel: cancel.cloned(),
            ..Default::default()
        },
    )
    .await
    .is_ok_and(|out| out.success())
}

pub(super) async fn preserve_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
    upstream: &Upstream,
) -> Result<(), GitActionError> {
    let base_key = format!("branch.{branch}.goat2-merge-base");
    let legacy_key = format!("branch.{branch}.gh-merge-base");
    let (recorded, recorded_ref) = super::upstream::recorded_base(git, cwd, branch).await;
    if recorded.is_some() || read_config_value(git, cwd, &legacy_key).await.is_some() {
        return Ok(());
    }
    let ref_key = format!("branch.{branch}.goat2-merge-base-ref");
    let reference = if upstream.remote == "." {
        format!("refs/heads/{}", upstream.branch)
    } else {
        format!("refs/remotes/{}", upstream.reference)
    };
    // A ref an earlier build recorded still decides the base. The ref goes first: with a base recorded, the next push
    // returns above and never adds a missing ref.
    let reference = recorded_ref.unwrap_or(reference);
    let mut expected_ref = read_config_value(git, cwd, &ref_key).await;
    for (operation, key, value) in [
        ("git_actions.push.preserve_base_ref", &ref_key, &reference),
        (
            "git_actions.push.preserve_base",
            &base_key,
            &upstream.branch,
        ),
    ] {
        // Another git recorded a base, or is about to: its values stay.
        let superseded = || async {
            read_config_value(git, cwd, &base_key).await.is_some()
                || read_config_value(git, cwd, &ref_key).await != expected_ref
        };
        if superseded().await {
            return Ok(());
        }
        let options = || GitOptions {
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        };
        let args = ["config", "--", key, value];
        let wanted = || async { !superseded().await };
        if let Err(error) =
            super::git_config::write(git, operation, cwd, &args, options, wanted).await
        {
            return if superseded().await {
                Ok(())
            } else {
                Err(map_git_error(error))
            };
        }
        expected_ref = Some(reference.clone());
    }
    Ok(())
}

// gitFailureClassification.ts:6-82 @ 064e2b2814d: classify trusted diagnostic
// lines only; never include server text or credentials in the returned message.
fn classify_git_failure(stderr: &str) -> GitActionError {
    let diagnostics: Vec<String> = stderr
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            let lower = trimmed.to_ascii_lowercase();
            let ssh = !line.starts_with("remote:")
                && (lower.contains("permission denied (publickey")
                    || lower.contains("permission denied (password")
                    || lower.contains("permission denied (keyboard-interactive")
                    || lower.contains("permission denied, please try again")
                    || lower.contains("host key verification failed"));
            (trimmed.starts_with("fatal:")
                || trimmed.starts_with("error:")
                || trimmed.starts_with('!')
                || ssh)
                .then_some(lower)
        })
        .collect();
    let has = |text: &str| diagnostics.iter().any(|line| line.contains(text));
    let generic = || "Git command exited with a non-zero status.".to_owned();
    if has("not a git repository")
        || has("must be run in a work tree")
        || has("would clobber existing tag")
        || has("is already used by worktree at")
        || has("is already checked out at")
        || (has("a branch named ") && has(" already exists"))
        || (has("'refs/") && has("' exists; cannot create 'refs/"))
    {
        return GitActionError::Precondition(generic());
    }
    if has("authentication failed")
        || has("could not read username")
        || has("could not read password")
        || has("permission denied (publickey")
        || has("permission denied (password")
        || has("permission denied (keyboard-interactive")
        || has("permission denied, please try again")
        || has("host key verification failed")
    {
        return GitActionError::Unavailable(
            "Git command exited with a non-zero status.".to_owned(),
        );
    }
    if diagnostics
        .iter()
        .any(|line| line.starts_with('!') && line.contains("[remote rejected]"))
    {
        return GitActionError::Precondition("The remote rejected the push. Push this branch from a terminal to see the server's message.".to_owned());
    }
    if diagnostics.iter().any(|line| {
        line.starts_with('!')
            && line.contains("[rejected]")
            && (line.contains("(non-fast-forward)") || line.contains("(fetch first)"))
    }) && has("error: failed to push some refs")
    {
        return GitActionError::Precondition(
            "The remote has commits this branch doesn't have. Pull or rebase, then push again."
                .to_owned(),
        );
    }
    if has("could not read from remote repository")
        || has("does not appear to be a git repository")
        || (has("repository ") && has("not found"))
    {
        return GitActionError::Unavailable(
            "Git command exited with a non-zero status.".to_owned(),
        );
    }
    if (has("destination path ") && has(" already exists"))
        || diagnostics
            .iter()
            .any(|line| line.starts_with("fatal: '") && line.contains("' already exists"))
    {
        return GitActionError::Precondition(generic());
    }
    if !has(", not a commit")
        && !has("expected commit type")
        && diagnostics.iter().any(|line| {
            line.starts_with("fatal: invalid reference: ")
                || line.starts_with("fatal: not a valid object name")
                || line.starts_with("fatal: needed a single revision")
                || line.starts_with("fatal: bad revision ")
        })
    {
        return GitActionError::NotFound(generic());
    }
    GitActionError::GitFailed(generic())
}

async fn run_push(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    pinned: Option<(&str, &str)>,
    target: Option<&ValidatedForkTarget>,
    cancel: Option<&crate::worktree::git::CancellationToken>,
) -> Result<(), GitActionError> {
    let env = non_interactive_env();
    // Use the pinned URL directly: older Git treats an empty pushurl as an actual target.
    // Preserve the explicitly selected refspec and keep tracking configuration on the real remote.
    let destination = pinned.map(|(_, url)| url).unwrap_or(args[2]);
    if pinned.is_some()
        && let Ok(url) = url::Url::parse(destination)
        && (url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || (matches!(url.scheme(), "http" | "https") && !url.username().is_empty()))
    {
        return Err(GitActionError::Precondition(
            "Use a credential helper and a fork remote URL without userinfo, query, or fragment."
                .into(),
        ));
    }
    if pinned.is_some() {
        // A resolved URL can match a second rewrite during push. Refuse that rather than
        // allowing the pinned destination to be redirected to another repository.
        let output = git
            .run(
                "git_actions.push.verify_url",
                cwd,
                &[
                    "config",
                    "--null",
                    "--get-regexp",
                    r"^url\..*\.(insteadof|pushinsteadof)$",
                ],
                GitOptions {
                    allow_non_zero_exit: true,
                    raw_stdout: true,
                    env: env.clone(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| {
                GitActionError::Precondition("Could not verify the fork push URL.".into())
            })?;
        if output.stdout_truncated
            || output.stdout_unfinished
            || (!output.success() && output.exit_code != Some(1))
        {
            return Err(GitActionError::Precondition(
                "Could not verify the fork push URL.".into(),
            ));
        }
        let text = std::str::from_utf8(&output.stdout_bytes).map_err(|_| {
            GitActionError::Precondition("Could not verify the fork push URL.".into())
        })?;
        for entry in text.split('\0').filter(|entry| !entry.is_empty()) {
            let (_, prefix) = entry.split_once('\n').ok_or_else(|| {
                GitActionError::Precondition("Could not verify the fork push URL.".into())
            })?;
            if destination.starts_with(prefix) {
                return Err(GitActionError::Precondition(
                    "The pinned fork URL is rewritten by Git configuration.".into(),
                ));
            }
        }
    }
    let push_args = [args[0], args[1], destination, args[3]];
    if let Some(target) = target {
        super::validate_fork_remotes(git, cwd, target).await?;
    }
    // Emit trace2 hook lifecycle (`pre-push`) only; never stream push stderr (which can carry
    // remote server text or URLs; see `classify_git_failure`).
    let out = super::trace2::run_git_with_hook_progress(
        git,
        "git_actions.push",
        cwd,
        &push_args,
        GitOptions {
            allow_non_zero_exit: true,
            env,
            timeout: Some(PUSH_TIMEOUT),
            cancel: cancel.cloned(),
            ..Default::default()
        },
        false,
    )
    .await
    .map_err(|error| {
        if error.reason == crate::worktree::git::GitFailureReason::Cancelled {
            map_git_error(error)
        } else if pinned.is_some() {
            GitActionError::GitFailed("Git push could not complete.".into())
        } else {
            map_git_error(error)
        }
    })?;
    if out.success() {
        Ok(())
    } else {
        Err(classify_git_failure(&out.stderr))
    }
}

/// Resolve a single destination from the remote's fetch refspecs. Ambiguous mappings are
/// left alone; negative refspecs exclude their matches, as they do for git fetch.
fn tracking_ref(refspecs: &str, branch: &str) -> Option<String> {
    let source = format!("refs/heads/{branch}");
    let mut destination = None;
    for raw in refspecs.lines() {
        let spec = raw.trim_start_matches('+');
        if let Some(negative) = spec.strip_prefix('^') {
            if refspec_match(negative, &source).is_some() {
                return None;
            }
            continue;
        }
        let Some((from, to)) = spec.split_once(':') else {
            continue;
        };
        let Some(wildcard) = refspec_match(from, &source) else {
            continue;
        };
        let mapped = if from.contains('*') {
            if to.matches('*').count() != 1 {
                return None;
            }
            to.replace('*', wildcard)
        } else {
            if to.contains('*') {
                return None;
            }
            to.to_owned()
        };
        if !mapped.starts_with("refs/") || mapped.starts_with("refs/heads/") {
            return None;
        }
        if destination
            .as_ref()
            .is_some_and(|previous| previous != &mapped)
        {
            return None;
        }
        destination = Some(mapped);
    }
    destination
}

fn refspec_match<'a>(pattern: &str, reference: &'a str) -> Option<&'a str> {
    match pattern.split_once('*') {
        Some((before, after)) if !after.contains('*') => {
            reference.strip_prefix(before)?.strip_suffix(after)
        }
        Some(_) => None,
        None if pattern == reference => Some(""),
        None => None,
    }
}

async fn tracking_snapshot(
    git: &Git,
    cwd: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<(String, String)>, GitActionError> {
    let key = format!("remote.{remote}.fetch");
    let config = git
        .run(
            "git_actions.push.fetch_refspec",
            cwd,
            &["config", "--get-all", &key],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if config.stdout_truncated || config.stdout_unfinished {
        return Err(GitActionError::GitFailed(
            "Could not read the remote fetch refspec.".into(),
        ));
    }
    if !config.success() {
        if config.exit_code == Some(1) {
            return Ok(None);
        }
        return Err(GitActionError::GitFailed(
            "Could not read the remote fetch refspec.".into(),
        ));
    }
    let Some(reference) = tracking_ref(&config.stdout, branch) else {
        return Ok(None);
    };
    git.run(
        "git_actions.push.check_tracking",
        cwd,
        &["check-ref-format", &reference],
        GitOptions {
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    let previous = git
        .run(
            "git_actions.push.tracking_snapshot",
            cwd,
            &["rev-parse", "--verify", "--quiet", &reference],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !previous.success() && previous.exit_code != Some(1) {
        return Err(GitActionError::GitFailed(
            "Could not read the remote tracking ref.".into(),
        ));
    }
    Ok(Some((reference, previous.stdout.trim().to_owned())))
}

#[derive(Debug)]
pub(super) struct PushFailure {
    pub error: GitActionError,
    pub pushed: bool,
}
impl From<GitActionError> for PushFailure {
    fn from(error: GitActionError) -> Self {
        Self {
            error,
            pushed: false,
        }
    }
}

/// Port of pushCurrentBranch (GitVcsDriverCore.ts:2161-2346 @ 064e2b2814d).
pub(super) async fn execute(
    git: &Git,
    cwd: &Path,
    branch: &str,
    details: &GitStatusResult,
    pinned_destination: Option<PinnedDestination>,
    target: Option<&ValidatedForkTarget>,
    cancel: Option<&crate::worktree::git::CancellationToken>,
) -> Result<(GitPushStep, String, String), PushFailure> {
    let (dest, pinned_url) = match pinned_destination {
        Some(pinned) => (Some(pinned.destination), Some(pinned.push_url)),
        None => (
            destination(git, cwd, branch, details.has_upstream).await,
            None,
        ),
    };
    let Some(d) = dest else {
        return Err(GitActionError::Precondition(
            "Cannot push because the push destination could not be resolved from the branch configuration or configured remotes.".to_owned(),
        ).into());
    };
    validate_ref_name(&d.remote, "remote")?;
    validate_ref_name(&d.branch, "branch")?;
    let head_remote = d.remote.clone();
    let head_branch = d.branch.clone();
    let no_delta = details.ahead_count == 0 && details.behind_count == 0;
    if pinned_url.is_none() && no_delta && only_fetch_url(git, cwd, &d.remote).await {
        // v1 GitVcsDriverCore.ts:2207-2217 @ 064e2b2814d skips a publish when
        // the shared upstream is current; safety requires checking the actual target.
        let upstream_fresh = if let Some(upstream) = &d.upstream {
            if upstream.remote != "."
                && (upstream.remote != d.remote || upstream.branch != d.branch)
            {
                refresh_branch(git, cwd, &upstream.remote, &upstream.branch, cancel).await
            } else {
                true
            }
        } else {
            true
        };
        let destination_fresh = refresh_branch(git, cwd, &d.remote, &d.branch, cancel).await;
        if cancel.is_some_and(crate::worktree::git::CancellationToken::is_cancelled) {
            return Err(GitActionError::Cancelled("git push was cancelled.".into()).into());
        }
        let comparable = if details.has_upstream {
            true
        } else {
            let remotes = list_remotes(git, cwd).await?;
            let primary = crate::worktree::default_branch::resolve_primary_remote(&remotes);
            let default =
                crate::worktree::default_branch::resolve_primary_default_branch(git, cwd, &remotes)
                    .await
                    .map_err(map_git_error)?;
            super::upstream::resolve_base(git, cwd, branch, primary, default.as_deref())
                .await
                .is_some()
        };
        if comparable && upstream_fresh && destination_fresh && contains_head(git, cwd, &d).await {
            return Ok((
                GitPushStep {
                    status: GitPushStepStatus::SkippedUpToDate,
                    branch: Some(branch.to_owned()),
                    upstream_branch: if d.push_remote.is_some() {
                        Some(format!("{}/{}", d.remote, d.branch))
                    } else {
                        details.upstream_ref.clone()
                    },
                    set_upstream: None,
                },
                head_remote,
                head_branch,
            ));
        }
    }
    if d.publishes
        && let Some(upstream) = &d.upstream
    {
        preserve_base(git, cwd, branch, upstream).await?;
    }
    if let Some(target) = target {
        let actual = super::fork_remote_identity(git, cwd, &d.remote, true).await?;
        if !actual.eq_ignore_ascii_case(&target.fork) {
            return Err(GitActionError::Precondition(
                "The fork push remote changed. Refresh and try again.".into(),
            )
            .into());
        }
    }
    let pinned_head = if pinned_url.is_some() {
        Some(
            git.stdout(
                "git_actions.push.head",
                cwd,
                &["rev-parse", "--verify", "HEAD^{commit}"],
            )
            .await
            .map_err(map_git_error)?,
        )
    } else {
        None
    };
    let tracking = if pinned_head.is_some() {
        tracking_snapshot(git, cwd, &d.remote, &d.branch).await?
    } else {
        None
    };
    let refspec = format!(
        "{}:refs/heads/{}",
        pinned_head.as_deref().unwrap_or("HEAD"),
        d.branch
    );
    run_push(
        git,
        cwd,
        &["push", "--", &d.remote, &refspec],
        pinned_url.as_deref().map(|url| (d.remote.as_str(), url)),
        target,
        cancel,
    )
    .await?;
    if let (Some(head), Some((reference, previous))) = (pinned_head.as_deref(), tracking) {
        // Git 2.56 can update a matching remote's tracking ref even for a URL push.
        // Keep the compare-and-swap for older Git. Never retry a failed write with
        // a new expected value: only an exact match for the pinned commit suffices.
        let update = git
            .run(
                "git_actions.push.update_tracking",
                cwd,
                &["update-ref", &reference, head, &previous],
                GitOptions {
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;
        if update.is_err()
            && !git
                .stdout(
                    "git_actions.push.verify_tracking",
                    cwd,
                    &["show-ref", "--verify", "--hash", &reference],
                )
                .await
                .is_ok_and(|actual| actual == head)
        {
            return Err(PushFailure {
                pushed: true,
                error: GitActionError::GitFailed("The push succeeded, but the local tracking ref changed or could not be updated. Fetch the remote before retrying.".into()),
            });
        }
    }
    let set_upstream = if d.publishes {
        record_pushed_upstream(git, cwd, branch, &d.remote, &d.branch).await.map_err(|_| PushFailure { pushed: true, error: GitActionError::GitFailed("The push succeeded, but its upstream could not be recorded. Refresh before retrying.".into()) })?
    } else {
        false
    };
    let upstream = if d.publishes || d.push_remote.is_some() {
        Some(format!("{}/{}", d.remote, d.branch))
    } else {
        d.upstream.map(|u| u.reference)
    };
    Ok((
        GitPushStep {
            status: GitPushStepStatus::Pushed,
            branch: Some(branch.to_owned()),
            upstream_branch: upstream,
            set_upstream: Some(set_upstream),
        },
        head_remote,
        head_branch,
    ))
}

#[cfg(test)]
#[path = "push_cancel_tests.rs"]
mod cancel_tests;

#[cfg(test)]
mod pinned_url_tests {
    use super::*;

    #[test]
    fn fetch_refspec_mapping_respects_custom_and_excluded_refs() {
        assert_eq!(
            tracking_ref("+refs/heads/*:refs/custom/fork/*", "feature/x"),
            Some("refs/custom/fork/feature/x".into())
        );
        assert_eq!(
            tracking_ref(
                "+refs/heads/*:refs/custom/*\n^refs/heads/private/*",
                "private/topic"
            ),
            None
        );
        assert_eq!(
            tracking_ref("+refs/heads/main:refs/custom/main", "feature"),
            None
        );
        assert_eq!(
            tracking_ref(
                "+refs/heads/*:refs/custom/*\n+refs/heads/*:refs/other/*",
                "feature"
            ),
            None
        );
    }

    #[tokio::test]
    async fn pushes_to_pinned_local_repository_using_real_git() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("fork.git");
        let wrong = dir.path().join("wrong.git");
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let run = |cwd: &Path, args: &[&str]| {
            let output = goat2_host_testkit::git()
                .current_dir(cwd)
                .env("HOME", dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run(
            dir.path(),
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                bare.to_str().unwrap(),
            ],
        );
        run(
            dir.path(),
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                wrong.to_str().unwrap(),
            ],
        );
        run(&work, &["init", "--initial-branch=main"]);
        run(&work, &["config", "user.name", "GOAT Test"]);
        run(&work, &["config", "user.email", "test@goat.local"]);
        run(&work, &["commit", "--allow-empty", "-m", "initial"]);
        run(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run(
            &work,
            &["config", "remote.origin.pushurl", wrong.to_str().unwrap()],
        );
        run_push(
            &Git::default(),
            &work,
            &["push", "--", "origin", "HEAD:refs/heads/main"],
            Some(("origin", bare.to_str().unwrap())),
            None,
            None,
        )
        .await
        .unwrap();
        run(&bare, &["rev-parse", "--verify", "refs/heads/main"]);
        let output = goat2_host_testkit::git()
            .current_dir(&wrong)
            .args(["rev-parse", "--verify", "refs/heads/main"])
            .output()
            .unwrap();
        assert!(!output.status.success());
    }

    #[tokio::test]
    async fn refuses_urls_that_might_expose_credentials_in_process_arguments() {
        let dir = tempfile::tempdir().unwrap();
        for url in [
            "https://secret@github.com/fork/project.git",
            "https://github.com/fork/project.git?token=secret",
            "ssh://git:secret@github.com/fork/project.git",
        ] {
            let result = run_push(
                &Git::default(),
                dir.path(),
                &["push", "--", "origin", "HEAD:refs/heads/main"],
                Some(("origin", url)),
                None,
                None,
            )
            .await;
            assert!(matches!(result, Err(GitActionError::Precondition(_))));
        }
    }

    #[tokio::test]
    async fn refuses_empty_git_url_rewrite_prefixes() {
        for key in [
            "url.ssh://redirect.example/.insteadOf",
            "url.ssh://redirect.example/.pushInsteadOf",
        ] {
            let dir = tempfile::tempdir().unwrap();
            for args in [
                &["init", "--initial-branch=main"][..],
                &["config", key, ""][..],
            ] {
                let output = goat2_host_testkit::git()
                    .current_dir(dir.path())
                    .env("HOME", dir.path())
                    .args(args)
                    .output()
                    .unwrap();
                assert!(output.status.success());
            }
            let url = "https://github.com/fork/project.git";
            let result = run_push(
                &Git::default(),
                dir.path(),
                &["push", "--", "origin", "HEAD:refs/heads/main"],
                Some(("origin", url)),
                None,
                None,
            )
            .await;
            assert!(
                matches!(result, Err(GitActionError::Precondition(ref message)) if message.contains("rewritten")),
                "{result:?}"
            );
        }
    }

    #[tokio::test]
    async fn refuses_second_push_url_rewrite_before_pushing() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let result = goat2_host_testkit::git()
                .current_dir(dir.path())
                .env("HOME", dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success());
        };
        run(&["init", "--initial-branch=main"]);
        run(&[
            "config",
            "url.https://other.example/.pushInsteadOf",
            "https://github.com/",
        ]);
        let url = "https://github.com/fork/project.git";
        let result = run_push(
            &Git::default(),
            dir.path(),
            &["push", "--", "origin", "HEAD:refs/heads/main"],
            Some(("origin", url)),
            None,
            None,
        )
        .await;
        assert!(
            matches!(result, Err(GitActionError::Precondition(ref message)) if message.contains("rewritten")),
            "{result:?}"
        );
    }
}
