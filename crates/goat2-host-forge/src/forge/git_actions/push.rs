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

fn publish_branch(branch: &str, remote: &str) -> String {
    branch
        .strip_prefix(&format!("{remote}/"))
        .unwrap_or(branch)
        .to_owned()
}

fn alias(branch: &str, upstream: &Upstream) -> bool {
    branch == upstream.branch
        || (branch.ends_with(&format!("/{}", upstream.branch))
            && upstream.reference.ends_with(&format!("/{branch}")))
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
        let local = remote.as_deref() == Some(".");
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
        } else if local {
            branch.to_owned()
        } else {
            publish_branch(branch, &remote)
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
        branch: publish_branch(branch, &remote),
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

async fn preserve_base(
    git: &Git,
    cwd: &Path,
    branch: &str,
    upstream: &Upstream,
) -> Result<(), GitActionError> {
    let base_key = format!("branch.{branch}.t3-merge-base");
    let legacy_key = format!("branch.{branch}.gh-merge-base");
    if read_config_value(git, cwd, &base_key).await.is_some()
        || read_config_value(git, cwd, &legacy_key).await.is_some()
    {
        return Ok(());
    }
    let ref_key = format!("branch.{branch}.t3-merge-base-ref");
    let reference = if upstream.remote == "." {
        format!("refs/heads/{}", upstream.branch)
    } else {
        format!("refs/remotes/{}", upstream.reference)
    };
    git.run(
        "git_actions.push.preserve_base",
        cwd,
        &["config", "--", &base_key, &upstream.branch],
        GitOptions {
            env: non_interactive_env(),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    if read_config_value(git, cwd, &ref_key).await.is_none() {
        git.run(
            "git_actions.push.preserve_base_ref",
            cwd,
            &["config", "--", &ref_key, &reference],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    }
    Ok(())
}

/// Port of pushCurrentBranch (GitVcsDriverCore.ts:2161-2346 @ 064e2b2814d).
pub(super) async fn execute(
    git: &Git,
    cwd: &Path,
    branch: &str,
    details: &GitStatusResult,
) -> Result<GitPushStep, GitActionError> {
    let dest = destination(git, cwd, branch, details.has_upstream).await;
    let no_delta = details.ahead_count == 0 && details.behind_count == 0;
    let tracks_local = read_config_value(git, cwd, &format!("branch.{branch}.remote"))
        .await
        .as_deref()
        == Some(".");
    if no_delta && details.has_upstream && !tracks_local {
        let skip = if let Some(d) = &dest {
            if let Some(remote) = &d.push_remote {
                if only_fetch_url(git, cwd, remote).await {
                    let refspec = format!(
                        "+refs/heads/{}:refs/remotes/{remote}/{}",
                        d.branch, d.branch
                    );
                    let fetched = git
                        .run(
                            "git_actions.push.refresh_remote",
                            cwd,
                            &["fetch", "--no-tags", "--", remote, &refspec],
                            GitOptions {
                                allow_non_zero_exit: true,
                                env: non_interactive_env(),
                                timeout: Some(PUSH_TIMEOUT),
                                ..Default::default()
                            },
                        )
                        .await
                        .is_ok_and(|out| out.success());
                    fetched && contains_head(git, cwd, d).await
                } else {
                    false
                }
            } else {
                only_fetch_url(git, cwd, &d.remote).await
            }
        } else {
            true
        };
        if skip {
            return Ok(GitPushStep {
                status: GitPushStepStatus::SkippedUpToDate,
                branch: Some(branch.to_owned()),
                upstream_branch: dest
                    .as_ref()
                    .and_then(|d| {
                        d.push_remote
                            .as_ref()
                            .map(|_| format!("{}/{}", d.remote, d.branch))
                    })
                    .or_else(|| details.upstream_ref.clone()),
                set_upstream: None,
            });
        }
    } else if no_delta && let Some(d) = &dest {
        // An existing publish ref containing HEAD is safe to skip only if push and fetch URLs agree.
        if contains_head(git, cwd, d).await && only_fetch_url(git, cwd, &d.remote).await {
            return Ok(GitPushStep {
                status: GitPushStepStatus::SkippedUpToDate,
                branch: Some(branch.to_owned()),
                upstream_branch: None,
                set_upstream: None,
            });
        }
    }
    if dest.is_none() && (!details.has_upstream || tracks_local) {
        return Err(GitActionError::Precondition(
            "Cannot push because no git remote is configured for this repository.".to_owned(),
        ));
    }
    if let Some(d) = dest {
        validate_ref_name(&d.remote, "remote")?;
        validate_ref_name(&d.branch, "branch")?;
        if d.publishes
            && let Some(upstream) = &d.upstream
        {
            preserve_base(git, cwd, branch, upstream).await?;
        }
        let refspec = format!("HEAD:refs/heads/{}", d.branch);
        git.run(
            "git_actions.push",
            cwd,
            &["push", "--", &d.remote, &refspec],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(PUSH_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
        let set_upstream = if d.publishes {
            record_pushed_upstream(git, cwd, branch, &d.remote, &d.branch).await?
        } else {
            false
        };
        let upstream = if d.publishes || d.push_remote.is_some() {
            Some(format!("{}/{}", d.remote, d.branch))
        } else {
            d.upstream.map(|u| u.reference)
        };
        return Ok(GitPushStep {
            status: GitPushStepStatus::Pushed,
            branch: Some(branch.to_owned()),
            upstream_branch: upstream,
            set_upstream: Some(set_upstream),
        });
    }
    git.run(
        "git_actions.push.default",
        cwd,
        &["push"],
        GitOptions {
            env: non_interactive_env(),
            timeout: Some(PUSH_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    Ok(GitPushStep {
        status: GitPushStepStatus::Pushed,
        branch: Some(branch.to_owned()),
        upstream_branch: details.upstream_ref.clone(),
        set_upstream: Some(false),
    })
}
