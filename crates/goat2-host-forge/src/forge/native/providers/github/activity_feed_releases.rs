//! The opt-in part of `repo.activity_feed`: recent releases and failed workflow runs on the
//! default branch or a release. Same conditional, background-priority REST reads as the pulls and
//! issues; a repository that refuses either list (403/404: Actions off, missing scope) answers it
//! empty, and a rate limit fails the feed.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::super::transport::{Ctx, GhError, Rest, fixed_failure};
use super::{MAX_BODY_BYTES, parse_rfc3339, repository_url_tail, text};
use crate::forge::ForgeError;

const MAX_ASSETS: usize = 1000;
const MAX_LABEL_CHARS: usize = 512;

#[derive(Default)]
pub(super) struct Extras {
    pub(super) releases: Vec<Value>,
    pub(super) workflow_runs: Vec<Value>,
}

/// `default_branch` of a repository object that names `repository`.
pub(super) fn default_branch_of(object: Option<&Value>, repository: &str) -> Option<String> {
    let object = object?;
    if !object["full_name"]
        .as_str()?
        .eq_ignore_ascii_case(repository)
    {
        return None;
    }
    branch_name(&object["default_branch"]).map(str::to_owned)
}

fn branch_name(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control))
}

/// Free text shown to a person, cut to a bound.
fn label(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(MAX_LABEL_CHARS).collect())
}

/// One optional list: `None` when the repository refuses it.
async fn optional_read(
    cx: &Ctx,
    operation: &'static str,
    path: String,
) -> Result<Option<Value>, ForgeError> {
    // Background priority, as the pulls and issues reads: `allow_reserve` stays false.
    let request = Rest::get(operation, path)
        .conditional()
        .max_bytes(MAX_BODY_BYTES);
    let reply = match cx.rest(request).await {
        Ok(reply) => reply,
        Err(GhError::NotFound { .. } | GhError::Failed { status: 403, .. }) => return Ok(None),
        Err(error) => return Err(fixed_failure(&error)),
    };
    if reply.status != 200 || reply.truncated || reply.invalid_utf8() {
        return Err(ForgeError::Transport);
    }
    reply.json().map(Some).ok_or(ForgeError::Transport)
}

pub(super) async fn fetch(
    cx: &Ctx,
    host: &str,
    repository: &str,
    route: &str,
    default_branch: Option<&str>,
) -> Result<Extras, ForgeError> {
    let (releases, tags) = fetch_releases(cx, host, repository, route).await?;
    let workflow_runs = fetch_runs(cx, host, repository, route, default_branch, &tags).await?;
    Ok(Extras {
        releases,
        workflow_runs,
    })
}

/// Published releases in ascending `(published_at, tag)` order, and every listed tag name (a draft's
/// tag still marks a run on it as a release run).
async fn fetch_releases(
    cx: &Ctx,
    host: &str,
    repository: &str,
    route: &str,
) -> Result<(Vec<Value>, HashSet<String>), ForgeError> {
    let path = format!("{route}/releases?per_page=5");
    let mut tags = HashSet::new();
    let Some(body) = optional_read(cx, "repoActivityReleases", path).await? else {
        return Ok((Vec::new(), tags));
    };
    let mut releases = Vec::new();
    for row in body.as_array().ok_or(ForgeError::Transport)? {
        let tag = branch_name(&row["tag_name"]).ok_or(ForgeError::Transport)?;
        tags.insert(tag.to_owned());
        let draft = row["draft"].as_bool().ok_or(ForgeError::Transport)?;
        if draft {
            continue;
        }
        let prerelease = row["prerelease"].as_bool().ok_or(ForgeError::Transport)?;
        let published_at = text(&row["published_at"], 64)?;
        let published = parse_rfc3339(published_at)?;
        let html_url = text(&row["html_url"], 2048)?;
        let tail = repository_url_tail(host, repository, html_url)?;
        if tail.len() < 3 || tail[0] != "releases" || tail[1] != "tag" {
            return Err(ForgeError::Transport);
        }
        let assets = row["assets"]
            .as_array()
            .filter(|a| a.len() <= MAX_ASSETS)
            .ok_or(ForgeError::Transport)?
            .iter()
            .map(|asset| {
                let name = label(&asset["name"]).ok_or(ForgeError::Transport)?;
                let size = asset["size"].as_u64().ok_or(ForgeError::Transport)?;
                Ok(json!({"name": name, "size": size}))
            })
            .collect::<Result<Vec<_>, ForgeError>>()?;
        releases.push((
            published,
            tag.to_owned(),
            json!({
                "tag": tag,
                "name": label(&row["name"]),
                "publishedAt": published_at,
                "htmlUrl": html_url,
                "draft": draft,
                "prerelease": prerelease,
                "assets": assets,
            }),
        ));
    }
    releases.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok((releases.into_iter().map(|(_, _, v)| v).collect(), tags))
}

/// `v1.2`, `1.2.3`, `v2.0.0-rc.1`: a ref name shaped like a version tag.
fn version_shaped(name: &str) -> bool {
    let mut parts = name.strip_prefix('v').unwrap_or(name).split('.');
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let major = parts.next().is_some_and(number);
    let minor = parts
        .next()
        .is_some_and(|part| part.starts_with(|c: char| c.is_ascii_digit()));
    major && minor
}

/// The run's head is a branch or tag of this repository, outside any pull request.
fn own_ref<'a>(row: &'a Value, repository: &str) -> Option<&'a str> {
    let own = row
        .pointer("/head_repository/full_name")
        .and_then(Value::as_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(repository));
    let pull_request = row["event"]
        .as_str()
        .is_none_or(|event| event.starts_with("pull_request"));
    (own && !pull_request)
        .then(|| branch_name(&row["head_branch"]))
        .flatten()
}

fn release_run(row: &Value, repository: &str, tags: &HashSet<String>) -> bool {
    match row["event"].as_str() {
        Some("release") => true,
        Some("push" | "create" | "workflow_dispatch") => {
            own_ref(row, repository).is_some_and(|name| tags.contains(name) || version_shaped(name))
        }
        _ => false,
    }
}

/// Failed release or default-branch runs in ascending `(updated_at, id)` order.
async fn fetch_runs(
    cx: &Ctx,
    host: &str,
    repository: &str,
    route: &str,
    default_branch: Option<&str>,
    tags: &HashSet<String>,
) -> Result<Vec<Value>, ForgeError> {
    let path = format!("{route}/actions/runs?per_page=10&status=completed");
    let Some(body) = optional_read(cx, "repoActivityRuns", path).await? else {
        return Ok(Vec::new());
    };
    let failed: Vec<&Value> = body["workflow_runs"]
        .as_array()
        .ok_or(ForgeError::Transport)?
        .iter()
        .filter(|row| {
            matches!(
                row["conclusion"].as_str(),
                Some("failure" | "timed_out" | "action_required")
            )
        })
        .collect();
    let mut default_branch = default_branch.map(str::to_owned).or_else(|| {
        failed
            .iter()
            .find_map(|row| default_branch_of(row.get("repository"), repository))
    });
    // The runs answer's repository object is usually the short form, and a repository without
    // pull requests names no base: only then, and only when it decides a run, read the repository.
    let undecided = failed
        .iter()
        .any(|row| !release_run(row, repository, tags) && own_ref(row, repository).is_some());
    if default_branch.is_none() && undecided {
        default_branch = optional_read(cx, "repoActivityRepository", route.to_owned())
            .await?
            .and_then(|body| default_branch_of(Some(&body), repository));
    }
    let mut runs = Vec::new();
    for row in failed {
        let is_default_branch =
            default_branch.is_some() && own_ref(row, repository) == default_branch.as_deref();
        // A default branch named like a version is a branch, not a tag.
        let is_release = release_run(row, repository, tags)
            && (row["event"].as_str() == Some("release") || !is_default_branch);
        if !is_default_branch && !is_release {
            continue;
        }
        let run_id = row["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or(ForgeError::Transport)?;
        // `name` may be null; the workflow file path always identifies the workflow.
        let workflow_name = label(&row["name"])
            .or_else(|| label(&row["path"]))
            .ok_or(ForgeError::Transport)?;
        let run_name = label(&row["display_title"]).unwrap_or_else(|| workflow_name.clone());
        let updated_at = text(&row["updated_at"], 64)?;
        let updated = parse_rfc3339(updated_at)?;
        let html_url = text(&row["html_url"], 2048)?;
        let tail = repository_url_tail(host, repository, html_url)?;
        if tail != ["actions".to_owned(), "runs".to_owned(), run_id.to_string()] {
            return Err(ForgeError::Transport);
        }
        runs.push((
            updated,
            run_id,
            json!({
                "runId": run_id,
                "runName": run_name,
                "workflowName": workflow_name,
                "headRef": branch_name(&row["head_branch"]),
                "htmlUrl": html_url,
                "conclusion": row["conclusion"],
                "updatedAt": updated_at,
                "isDefaultBranch": is_default_branch,
                "isRelease": is_release,
            }),
        ));
    }
    runs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(runs.into_iter().map(|(_, _, v)| v).collect())
}

#[cfg(test)]
#[path = "activity_feed_releases_tests.rs"]
mod tests;
