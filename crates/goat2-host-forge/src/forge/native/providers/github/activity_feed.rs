//! Incremental GitHub repository activity feed (`repo.activity_feed`):
//! conditional REST reads of `/pulls` and `/issues` at background quota priority (`allow_reserve: false`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

use super::api::{
    normalize_destination, percent_decode, repo_route, split_repository, verify_pr_url,
};
use super::transport::{Ctx, Rest, fixed_failure};
use crate::forge::ForgeError;

const DEFAULT_LIMIT: u8 = 30;
const MAX_LIMIT: u8 = 100;
const MAX_PAGES: u8 = 3;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

#[path = "activity_feed_releases.rs"]
mod releases;

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 100
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn parse_rfc3339(value: &str) -> Result<DateTime<FixedOffset>, ForgeError> {
    if value.is_empty() || value.len() > 64 {
        return Err(ForgeError::Transport);
    }
    DateTime::parse_from_rfc3339(value).map_err(|_| ForgeError::Transport)
}

fn opt_rfc3339<'a>(
    params: &'a Value,
    key: &str,
) -> Result<Option<(&'a str, DateTime<FixedOffset>)>, ForgeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed != s || trimmed.is_empty() || trimmed.len() > 64 {
                return Err(ForgeError::BadRequest);
            }
            let dt = DateTime::parse_from_rfc3339(trimmed).map_err(|_| ForgeError::BadRequest)?;
            Ok(Some((trimmed, dt)))
        }
        Some(_) => Err(ForgeError::BadRequest),
    }
}

fn text(value: &Value, max_utf16: usize) -> Result<&str, ForgeError> {
    value
        .as_str()
        .filter(|s| s.encode_utf16().count() <= max_utf16)
        .ok_or(ForgeError::Transport)
}

fn extract_login(value: &Value) -> Result<String, ForgeError> {
    if value.is_null() {
        return Ok(String::new());
    }
    let obj = value.as_object().ok_or(ForgeError::Transport)?;
    let login = obj
        .get("login")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| {
            !s.is_empty() && s.encode_utf16().count() <= 100 && !s.chars().any(char::is_control)
        })
        .ok_or(ForgeError::Transport)?;
    Ok(login.to_owned())
}

fn extract_logins_array(value: Option<&Value>) -> Result<Vec<String>, ForgeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or(ForgeError::Transport)?;
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let login = extract_login(item)?;
        if !login.is_empty() && seen.insert(login.to_ascii_lowercase()) {
            out.push(login);
        }
    }
    Ok(out)
}

/// The path segments after `owner/repo` of a plain `https` web URL on the repository's own forge host.
fn repository_url_tail(
    host: &str,
    repository: &str,
    raw_url: &str,
) -> Result<Vec<String>, ForgeError> {
    let fail = || ForgeError::Transport;
    let url = url::Url::parse(raw_url).map_err(|_| fail())?;
    let expected_host = normalize_destination(host).ok_or_else(fail)?;
    let authority = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };
    let (owner, name) = split_repository(repository).ok_or_else(fail)?;
    let mut segments: Vec<String> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .collect();
    let same_repository = segments.len() > 2
        && segments[0].eq_ignore_ascii_case(owner)
        && segments[1].eq_ignore_ascii_case(name);
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || authority.to_ascii_lowercase() != expected_host
        || !same_repository
    {
        return Err(fail());
    }
    Ok(segments.split_off(2))
}

fn verify_issue_url(
    host: &str,
    repository: &str,
    number: u64,
    raw_url: &str,
) -> Result<(), ForgeError> {
    let tail = repository_url_tail(host, repository, raw_url)?;
    if tail.len() != 2 || tail[0] != "issues" || tail[1] != number.to_string() {
        return Err(ForgeError::Transport);
    }
    Ok(())
}

fn link_has_next(header: Option<&str>) -> Option<bool> {
    let header = header?;
    let has_next = header.split(',').any(|part| {
        part.split(';').skip(1).any(|param| {
            let param = param.trim();
            param
                .strip_prefix("rel=")
                .map(|val| val.trim_matches('"').trim_matches('\''))
                .is_some_and(|rels| rels.split_whitespace().any(|r| r == "next"))
        })
    });
    Some(has_next)
}

fn parse_pull_request(
    row: &Value,
    host: &str,
    repository: &str,
) -> Result<(DateTime<FixedOffset>, u64, Value), ForgeError> {
    let _obj = row.as_object().ok_or(ForgeError::Transport)?;
    let number = row["number"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let title = text(&row["title"], 1024)?;
    if title.trim().is_empty() {
        return Err(ForgeError::Transport);
    }
    let updated_at = text(&row["updated_at"], 64)?;
    let updated_dt = parse_rfc3339(updated_at)?;
    let merged_at = match row.get("merged_at") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let s = text(v, 64)?;
            if s.trim().is_empty() {
                None
            } else {
                parse_rfc3339(s)?;
                Some(s.to_owned())
            }
        }
    };
    let state = if merged_at.is_some() {
        "merged"
    } else {
        match row["state"].as_str() {
            Some("open") => "open",
            Some("closed") => "closed",
            _ => return Err(ForgeError::Transport),
        }
    };
    let draft = match row.get("draft") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(ForgeError::Transport),
    };
    let head_sha = row
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .ok_or(ForgeError::Transport)?;
    let author_login = extract_login(row.get("user").unwrap_or(&Value::Null))?;
    let requested_reviewers = extract_logins_array(row.get("requested_reviewers"))?;
    let html_url = text(&row["html_url"], 2048)?;
    verify_pr_url(host, repository, number, html_url)?;
    Ok((
        updated_dt,
        number,
        json!({
            "number": number,
            "title": title,
            "state": state,
            "draft": draft,
            "headSha": head_sha,
            "updatedAt": updated_at,
            "mergedAt": merged_at,
            "authorLogin": author_login,
            "requestedReviewers": requested_reviewers,
            "htmlUrl": html_url,
        }),
    ))
}

fn parse_issue(
    row: &Value,
    host: &str,
    repository: &str,
) -> Result<(DateTime<FixedOffset>, u64, Value), ForgeError> {
    let _obj = row.as_object().ok_or(ForgeError::Transport)?;
    let number = row["number"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let title = text(&row["title"], 1024)?;
    if title.trim().is_empty() {
        return Err(ForgeError::Transport);
    }
    let state = match row["state"].as_str() {
        Some("open") => "open",
        Some("closed") => "closed",
        _ => return Err(ForgeError::Transport),
    };
    let updated_at = text(&row["updated_at"], 64)?;
    let updated_dt = parse_rfc3339(updated_at)?;
    let author_login = extract_login(row.get("user").unwrap_or(&Value::Null))?;
    let mut assignee_logins = extract_logins_array(row.get("assignees"))?;
    if assignee_logins.is_empty()
        && let Some(assignee) = row.get("assignee")
        && !assignee.is_null()
    {
        let single = extract_login(assignee)?;
        if !single.is_empty() {
            assignee_logins.push(single);
        }
    }
    let html_url = text(&row["html_url"], 2048)?;
    verify_issue_url(host, repository, number, html_url)?;
    Ok((
        updated_dt,
        number,
        json!({
            "number": number,
            "title": title,
            "state": state,
            "updatedAt": updated_at,
            "authorLogin": author_login,
            "assigneeLogins": assignee_logins,
            "htmlUrl": html_url,
        }),
    ))
}

/// What the pulls read learned: the harvested rows and the default branch their base names.
struct PullsPage {
    items: Vec<Value>,
    truncated: bool,
    default_branch: Option<String>,
}

async fn fetch_pulls(
    cx: &Ctx,
    host: &str,
    repository: &str,
    route: &str,
    watermark: Option<DateTime<FixedOffset>>,
    limit: u8,
) -> Result<PullsPage, ForgeError> {
    let mut by_number: HashMap<u64, (DateTime<FixedOffset>, Value)> = HashMap::new();
    let mut truncated = false;
    let mut default_branch = None;
    for page in 1..=MAX_PAGES {
        let path = format!(
            "{route}/pulls?state=all&sort=updated&direction=desc&per_page={limit}&page={page}"
        );
        // Background priority: `allow_reserve` stays false on both `Rest` and `Ctx`.
        let reply = cx
            .rest(
                Rest::get("repoActivityPulls", path)
                    .conditional()
                    .max_bytes(MAX_BODY_BYTES),
            )
            .await
            .map_err(|e| fixed_failure(&e))?;
        if reply.status != 200 || reply.truncated || reply.invalid_utf8() {
            return Err(ForgeError::Transport);
        }
        let body = reply.json().ok_or(ForgeError::Transport)?;
        let rows = body.as_array().ok_or(ForgeError::Transport)?;
        if default_branch.is_none() {
            default_branch = rows
                .iter()
                .find_map(|row| releases::default_branch_of(row.pointer("/base/repo"), repository));
        }
        let mut reached_watermark = false;
        for row in rows {
            let (updated_dt, number, item) = parse_pull_request(row, host, repository)?;
            if let Some(wm) = watermark
                && updated_dt < wm
            {
                reached_watermark = true;
                break;
            }
            match by_number.get(&number) {
                Some((existing_dt, _)) if *existing_dt > updated_dt => {}
                _ => {
                    by_number.insert(number, (updated_dt, item));
                }
            }
        }
        if reached_watermark {
            break;
        }
        let has_more_hint = link_has_next(reply.header("link"));
        if rows.len() < usize::from(limit) || has_more_hint == Some(false) {
            break;
        }
        if page == MAX_PAGES {
            truncated = true;
        }
    }
    let mut items: Vec<(DateTime<FixedOffset>, u64, Value)> = by_number
        .into_iter()
        .map(|(number, (dt, item))| (dt, number, item))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(PullsPage {
        items: items.into_iter().map(|(_, _, item)| item).collect(),
        truncated,
        default_branch,
    })
}

async fn fetch_issues(
    cx: &Ctx,
    host: &str,
    repository: &str,
    route: &str,
    since: Option<&str>,
    limit: u8,
) -> Result<(Vec<Value>, bool), ForgeError> {
    let mut by_number: HashMap<u64, (DateTime<FixedOffset>, Value)> = HashMap::new();
    let mut truncated = false;
    for page in 1..=MAX_PAGES {
        let path = {
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            serializer
                .append_pair("state", "all")
                .append_pair("sort", "updated")
                .append_pair("direction", "asc");
            if let Some(since) = since {
                serializer.append_pair("since", since);
            }
            serializer
                .append_pair("per_page", &limit.to_string())
                .append_pair("page", &page.to_string());
            format!("{route}/issues?{}", serializer.finish())
        };
        // Background priority: `allow_reserve` stays false on both `Rest` and `Ctx`.
        let reply = cx
            .rest(
                Rest::get("repoActivityIssues", path)
                    .conditional()
                    .max_bytes(MAX_BODY_BYTES),
            )
            .await
            .map_err(|e| fixed_failure(&e))?;
        if reply.status != 200 || reply.truncated || reply.invalid_utf8() {
            return Err(ForgeError::Transport);
        }
        let body = reply.json().ok_or(ForgeError::Transport)?;
        let rows = body.as_array().ok_or(ForgeError::Transport)?;
        for row in rows {
            if row.get("pull_request").is_some_and(|v| !v.is_null()) {
                continue;
            }
            let (updated_dt, number, item) = parse_issue(row, host, repository)?;
            match by_number.get(&number) {
                Some((existing_dt, _)) if *existing_dt > updated_dt => {}
                _ => {
                    by_number.insert(number, (updated_dt, item));
                }
            }
        }
        let has_more_hint = link_has_next(reply.header("link"));
        if rows.len() < usize::from(limit) || has_more_hint == Some(false) {
            break;
        }
        if page == MAX_PAGES {
            truncated = true;
        }
    }
    let mut items: Vec<(DateTime<FixedOffset>, u64, Value)> = by_number
        .into_iter()
        .map(|(number, (dt, item))| (dt, number, item))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok((
        items.into_iter().map(|(_, _, item)| item).collect(),
        truncated,
    ))
}

pub(crate) async fn rpc_activity_feed(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let allowed = [
        "cwd",
        "host",
        "repository",
        "watermarkIso",
        "prWatermarkIso",
        "issueWatermarkIso",
        "limit",
        "includeReleasesAndRuns",
        "pauses",
    ];
    if params
        .as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(ForgeError::BadRequest);
    }
    for key in ["cwd", "host", "repository"] {
        if params
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(|s| s.is_empty())
        {
            return Err(ForgeError::BadRequest);
        }
    }
    let host = params["host"].as_str().ok_or(ForgeError::BadRequest)?;
    if normalize_destination(host).is_none() {
        return Err(ForgeError::BadRequest);
    }
    let repository = params["repository"]
        .as_str()
        .ok_or(ForgeError::BadRequest)?;
    let (owner, name) = split_repository(repository).ok_or(ForgeError::BadRequest)?;
    if !valid_part(owner) || !valid_part(name) {
        return Err(ForgeError::BadRequest);
    }
    let limit = match params.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(v) => v
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=MAX_LIMIT).contains(n))
            .ok_or(ForgeError::BadRequest)?,
    };
    let include_releases_and_runs = match params.get("includeReleasesAndRuns") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(include)) => *include,
        Some(_) => return Err(ForgeError::BadRequest),
    };
    let shared_wm = opt_rfc3339(params, "watermarkIso")?;
    let pr_wm = opt_rfc3339(params, "prWatermarkIso")?.or(shared_wm);
    let issue_wm = opt_rfc3339(params, "issueWatermarkIso")?.or(shared_wm);

    let route = repo_route(repository).ok_or(ForgeError::BadRequest)?;
    let pulls = fetch_pulls(cx, host, repository, &route, pr_wm.map(|(_, dt)| dt), limit).await?;
    let (issues, issues_truncated) = fetch_issues(
        cx,
        host,
        repository,
        &route,
        issue_wm.map(|(s, _)| s),
        limit,
    )
    .await?;
    let extras = if include_releases_and_runs {
        releases::fetch(
            cx,
            host,
            repository,
            &route,
            pulls.default_branch.as_deref(),
        )
        .await?
    } else {
        releases::Extras::default()
    };
    let viewer_login = cx
        .identity
        .account()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(json!({
        "host": host,
        "repository": repository,
        "viewerLogin": viewer_login,
        "pullRequests": pulls.items,
        "issues": issues,
        "prsTruncated": pulls.truncated,
        "issuesTruncated": issues_truncated,
        "releases": extras.releases,
        "workflowRuns": extras.workflow_runs,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::backend::GitHubBackend;
    use super::super::testkit::{self, FIXED_NOW, TOKEN};
    use crate::forge::ForgeError;
    use crate::forge::native::replay::{Exchange, ReplayServer};
    use crate::secrets::SecretValue;

    fn pr_json(
        number: u64,
        updated_at: &str,
        state: &str,
        merged_at: Option<&str>,
        reviewers: &[&str],
    ) -> serde_json::Value {
        json!({
            "number": number,
            "title": format!("PR #{number}"),
            "state": state,
            "draft": false,
            "head": { "sha": format!("{number:040x}") },
            "updated_at": updated_at,
            "merged_at": merged_at,
            "user": { "login": "octocat" },
            "requested_reviewers": reviewers.iter().map(|r| json!({"login": r})).collect::<Vec<_>>(),
            "html_url": format!("https://github.com/acme/web/pull/{number}"),
        })
    }

    fn issue_json(
        number: u64,
        updated_at: &str,
        state: &str,
        assignees: &[&str],
        is_pr: bool,
    ) -> serde_json::Value {
        let mut v = json!({
            "number": number,
            "title": format!("Issue #{number}"),
            "state": state,
            "updated_at": updated_at,
            "user": { "login": "alice" },
            "assignees": assignees.iter().map(|a| json!({"login": a})).collect::<Vec<_>>(),
            "html_url": format!("https://github.com/acme/web/issues/{number}"),
        });
        if is_pr {
            v["pull_request"] =
                json!({"url": format!("https://api.github.com/repos/acme/web/pulls/{number}")});
        }
        v
    }

    #[tokio::test]
    async fn sorts_ascending_filters_prs_from_issues_and_detects_merged() {
        let exchanges = vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=10&page=1",
                200,
            )
            .json(json!([
                pr_json(12, "2026-12-10T10:00:00Z", "closed", Some("2026-12-10T09:59:00Z"), &[]),
                pr_json(5, "2026-12-10T10:00:00Z", "open", None, &["bob", "carol"]),
                pr_json(3, "2026-12-10T09:00:00Z", "closed", None, &[]),
                pr_json(2, "2026-12-10T08:59:59Z", "open", None, &[]),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T09%3A00%3A00Z&per_page=10&page=1",
                200,
            )
            .json(json!([
                issue_json(99, "2026-12-10T09:00:00Z", "open", &[], true),
                issue_json(20, "2026-12-10T09:30:00Z", "open", &["octocat"], false),
                issue_json(8, "2026-12-10T09:30:00Z", "closed", &[], false),
            ])),
        ];
        let server = ReplayServer::start(exchanges, TOKEN).await;
        let backend = testkit::backend(server.origin(), None);
        let cx = backend
            .test_context(
                &testkit::identity("github.com", "octocat"),
                &SecretValue::new(TOKEN),
                "github.com",
            )
            .unwrap();
        let reply = GitHubBackend::call(
            cx,
            "repo.activity_feed",
            json!({
                "cwd": "/synthetic",
                "host": "github.com",
                "repository": "acme/web",
                "watermarkIso": "2026-12-10T09:00:00Z",
                "limit": 10,
            }),
        )
        .await
        .unwrap();
        server.finish().unwrap();

        assert_eq!(reply["viewerLogin"], json!("octocat"));
        assert_eq!(reply["prsTruncated"], json!(false));
        assert_eq!(reply["issuesTruncated"], json!(false));

        let prs = reply["pullRequests"].as_array().unwrap();
        assert_eq!(prs.len(), 3, "PR #2 < watermark must stop collection");
        assert_eq!(prs[0]["number"], json!(3));
        assert_eq!(prs[0]["state"], json!("closed"));
        assert_eq!(prs[1]["number"], json!(5));
        assert_eq!(prs[1]["state"], json!("open"));
        assert_eq!(prs[1]["requestedReviewers"], json!(["bob", "carol"]));
        assert_eq!(prs[2]["number"], json!(12));
        assert_eq!(prs[2]["state"], json!("merged"));

        let issues = reply["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2, "PR #99 with pull_request field excluded");
        assert_eq!(issues[0]["number"], json!(8));
        assert_eq!(issues[1]["number"], json!(20));
        assert_eq!(issues[1]["assigneeLogins"], json!(["octocat"]));
    }

    #[tokio::test]
    async fn stops_at_max_pages_and_sets_truncated_flags() {
        let exchanges = vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=2&page=1",
                200,
            )
            .json(json!([
                pr_json(10, "2026-12-10T10:10:00Z", "open", None, &[]),
                pr_json(9, "2026-12-10T10:09:00Z", "open", None, &[]),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=2&page=2",
                200,
            )
            .json(json!([
                pr_json(8, "2026-12-10T10:08:00Z", "open", None, &[]),
                pr_json(7, "2026-12-10T10:07:00Z", "open", None, &[]),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=2&page=3",
                200,
            )
            .json(json!([
                pr_json(6, "2026-12-10T10:06:00Z", "open", None, &[]),
                pr_json(5, "2026-12-10T10:05:00Z", "open", None, &[]),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T10%3A00%3A00Z&per_page=2&page=1",
                200,
            )
            .json(json!([
                issue_json(1, "2026-12-10T10:01:00Z", "open", &[], false),
                issue_json(2, "2026-12-10T10:02:00Z", "open", &[], false),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T10%3A00%3A00Z&per_page=2&page=2",
                200,
            )
            .json(json!([
                issue_json(3, "2026-12-10T10:03:00Z", "open", &[], false),
                issue_json(4, "2026-12-10T10:04:00Z", "open", &[], false),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T10%3A00%3A00Z&per_page=2&page=3",
                200,
            )
            .json(json!([
                issue_json(5, "2026-12-10T10:05:00Z", "open", &[], false),
                issue_json(6, "2026-12-10T10:06:00Z", "open", &[], false),
            ])),
        ];
        let server = ReplayServer::start(exchanges, TOKEN).await;
        let backend = testkit::backend(server.origin(), None);
        let cx = backend
            .test_context(
                &testkit::identity("github.com", "octocat"),
                &SecretValue::new(TOKEN),
                "github.com",
            )
            .unwrap();
        let reply = GitHubBackend::call(
            cx,
            "repo.activity_feed",
            json!({
                "cwd": "/synthetic",
                "host": "github.com",
                "repository": "acme/web",
                "watermarkIso": "2026-12-10T10:00:00Z",
                "limit": 2,
            }),
        )
        .await
        .unwrap();
        server.finish().unwrap();

        assert_eq!(reply["prsTruncated"], json!(true));
        assert_eq!(reply["issuesTruncated"], json!(true));
        let pr_numbers: Vec<u64> = reply["pullRequests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["number"].as_u64().unwrap())
            .collect();
        assert_eq!(pr_numbers, vec![5, 6, 7, 8, 9, 10]);
        let issue_numbers: Vec<u64> = reply["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["number"].as_u64().unwrap())
            .collect();
        assert_eq!(issue_numbers, vec![1, 2, 3, 4, 5, 6]);
    }

    #[tokio::test]
    async fn conditional_etag_304_reuses_cache_and_costs_zero_quota() {
        let reset_sec = (FIXED_NOW / 1000) + 3600;
        let exchanges =
            vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                200,
            )
            .header("etag", "\"pulls-etag\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4999")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([pr_json(1, "2026-12-10T10:00:00Z", "open", None, &[])])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&per_page=30&page=1",
                200,
            )
            .header("etag", "\"issues-etag\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4998")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([issue_json(2, "2026-12-10T10:01:00Z", "open", &[], false)])),
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                304,
            )
            .expect_header("if-none-match", "\"pulls-etag\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4998")
            .header("x-ratelimit-reset", &reset_sec.to_string()),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&per_page=30&page=1",
                304,
            )
            .expect_header("if-none-match", "\"issues-etag\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4998")
            .header("x-ratelimit-reset", &reset_sec.to_string()),
        ];
        let server = ReplayServer::start(exchanges, TOKEN).await;
        let backend = testkit::backend(server.origin(), None);
        let identity = testkit::identity("github.com", "octocat");
        let token = SecretValue::new(TOKEN);
        let params = json!({
            "cwd": "/synthetic",
            "host": "github.com",
            "repository": "acme/web",
        });

        let first = GitHubBackend::call(
            backend
                .test_context(&identity, &token, "github.com")
                .unwrap(),
            "repo.activity_feed",
            params.clone(),
        )
        .await
        .unwrap();
        let second = GitHubBackend::call(
            backend
                .test_context(&identity, &token, "github.com")
                .unwrap(),
            "repo.activity_feed",
            params,
        )
        .await
        .unwrap();
        server.finish().unwrap();

        assert_eq!(first, second);
        let spend = GitHubBackend::call(
            backend
                .test_context(&identity, &token, "github.com")
                .unwrap(),
            "quota.spend",
            json!({}),
        )
        .await
        .unwrap();
        let ops = spend["windows"][0]["operations"].as_array().unwrap();
        let pulls_op = ops
            .iter()
            .find(|o| o["operation"] == "repoActivityPulls")
            .unwrap();
        let issues_op = ops
            .iter()
            .find(|o| o["operation"] == "repoActivityIssues")
            .unwrap();
        assert_eq!(pulls_op["restCalls"], json!(1));
        assert_eq!(pulls_op["notModified"], json!(1));
        assert_eq!(issues_op["restCalls"], json!(1));
        assert_eq!(issues_op["notModified"], json!(1));
    }

    #[tokio::test]
    async fn enforces_background_ten_percent_reserve() {
        let reset_sec = (FIXED_NOW / 1000) + 3600;
        let reset_ms = reset_sec * 1000;
        let exchanges = vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                200,
            )
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "499")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([])),
        ];
        let server = ReplayServer::start(exchanges, TOKEN).await;
        let backend = testkit::backend(server.origin(), None);
        let identity = testkit::identity("github.com", "octocat");
        let token = SecretValue::new(TOKEN);
        let err = GitHubBackend::call(
            backend
                .test_context(&identity, &token, "github.com")
                .unwrap(),
            "repo.activity_feed",
            json!({
                "cwd": "/synthetic",
                "host": "github.com",
                "repository": "acme/web",
            }),
        )
        .await
        .unwrap_err();
        server.finish().unwrap();
        assert_eq!(
            err,
            ForgeError::RateLimited {
                retry_at: Some(reset_ms)
            }
        );
        assert_eq!(
            server.received().len(),
            1,
            "issues request must be held once core remaining drops below 10% reserve"
        );
    }
}
