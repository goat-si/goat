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
