//! `pr.diff`, `pr.diff_file_contents` (helper `prReaders.diff`/`contents`, v1 `gitHubPullRequestDiff.ts`).
//!

use serde_json::{Value, json};
use std::time::Duration;

use super::transport::{Ctx, GhError, Rest, fixed_failure};
use crate::forge::ForgeError;

#[path = "diff_batch.rs"]
mod batch;
#[path = "diff_frame.rs"]
mod frame;
#[path = "diff_page.rs"]
mod page;
#[path = "diff_paths.rs"]
mod paths;

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;

pub(crate) use batch::rpc_diff_batch;

fn request_route(params: &Value) -> Result<String, ForgeError> {
    for key in ["cwd", "host"] {
        if params
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(ForgeError::Transport);
        }
    }
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let mut pieces = repo.trim().split('/').filter(|p| !p.is_empty()).rev();
    let name = pieces.next().unwrap_or("");
    let owner = pieces.next().unwrap_or("");
    Ok(format!("repos/{owner}/{name}/pulls/{number}"))
}

async fn files_page(
    cx: &Ctx,
    route: &str,
    page_number: u32,
    commit: bool,
) -> Result<Value, GhError> {
    let path = if commit {
        format!("{route}?per_page=30&page={page_number}")
    } else {
        format!("{route}/files?per_page=30&page={page_number}")
    };
    let response = cx
        .rest(Rest::get("getPullRequestDiff", path).timeout(Duration::from_secs(60)))
        .await?;
    if response.truncated {
        return Err(GhError::Invalid);
    }
    let json = response.json().ok_or(GhError::Invalid)?;
    let rows = if commit {
        json["files"].as_array()
    } else {
        json.as_array()
    }
    .ok_or(GhError::Invalid)?;
    Ok(page::files_page(rows, page_number))
}

async fn prefer_pinned(cx: &Ctx, route: &str, page: Value) -> Result<Value, ForgeError> {
    if page["omittedFileStats"]
        .as_array()
        .is_none_or(Vec::is_empty)
    {
        return Ok(page);
    }
    let attempt = async {
        let refs = cx.rest(Rest::get("getPullRequestDiff", route)).await?;
        if refs.truncated {
            return Err(GhError::Invalid);
        }
        let refs = refs.json().ok_or(GhError::Invalid)?;
        let sha = |v: &Value| {
            v.as_str()
                .filter(|s| {
                    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .map(str::to_ascii_lowercase)
        };
        let base = sha(&refs["base"]["sha"]).ok_or(GhError::Invalid)?;
        let head = sha(&refs["head"]["sha"]).ok_or(GhError::Invalid)?;
        let repo = route.split("/pulls/").next().ok_or(GhError::Invalid)?;
        let response = cx
            .rest(
                Rest::get(
                    "getPullRequestDiff",
                    format!("{repo}/compare/{base}...{head}?per_page=1"),
                )
                .timeout(Duration::from_secs(60)),
            )
            .await?;
        if response.truncated {
            return Err(GhError::Invalid);
        }
        let data = response.json().ok_or(GhError::Invalid)?;
        let rows = data["files"].as_array().ok_or(GhError::Invalid)?;
        if rows.is_empty() || rows.len() >= 300 {
            return Err(GhError::Invalid);
        }
        let mut result = page::files_page(rows, 1);
        result["nextCursor"] = Value::Null;
        result["revision"] = json!({"baseSha":base,"headSha":head});
        if result["omittedFileStats"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        {
            result["withheldFilesReadable"] = json!(true);
        }
        Ok(result)
    }
    .await;
    // The helper retains the file page when optional revision pinning fails.
    match attempt {
        Ok(value) => Ok(value),
        Err(GhError::Fence(error)) => Err(error),
        Err(_) => Ok(page),
    }
}

pub(crate) async fn rpc_diff(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    request_route(params)?;
    if params.as_object().is_none_or(|object| {
        object.keys().any(|key| {
            ![
                "cwd",
                "host",
                "repository",
                "number",
                "cursor",
                "commit",
                "path",
                "revision",
            ]
            .contains(&key.as_str())
        })
    }) {
        return Err(ForgeError::Transport);
    }
    for key in ["cursor", "commit"] {
        if params
            .get(key)
            .is_some_and(|value| value.as_str().is_none_or(|s| s.is_empty() || s.trim() != s))
        {
            return Err(ForgeError::Transport);
        }
    }
    if params.get("path").is_some_and(|value| {
        value
            .as_str()
            .is_none_or(|s| s.is_empty() || s.encode_utf16().count() > 4096)
    }) {
        return Err(ForgeError::Transport);
    }
    if let Some(revision) = params.get("revision") {
        let valid = revision.as_object().is_some_and(|object| {
            object.len() == 2
                && ["baseSha", "headSha"].iter().all(|key| {
                    object
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty() && s.trim() == s)
                })
        });
        if !valid {
            return Err(ForgeError::Transport);
        }
    }
    let resume = frame::resume(cx, params)?;
    let mut provider_params = params.clone();
    if let Some(resume) = resume {
        if let Some(source) = resume.source {
            provider_params["cursor"] = json!(source);
        } else if let Some(object) = provider_params.as_object_mut() {
            object.remove("cursor");
        }
    }
    provider_params = scoped_commit(cx, &provider_params).await?;
    let result = provider_diff(cx, &provider_params).await?;
    frame::frame(cx, params, result)
}

async fn scoped_commit(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let Some(commit) = params.get("commit") else {
        return Ok(params.clone());
    };
    let wanted = commit
        .as_str()
        .ok_or(ForgeError::Transport)?
        .to_ascii_lowercase();
    if !(7..=64).contains(&wanted.len()) || !wanted.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ForgeError::NotFound);
    }
    let timeline_params = json!({"cwd":params["cwd"],"host":params["host"],"repository":params["repository"],"number":params["number"]});
    let timeline = super::timeline::rpc_timeline(cx, &timeline_params).await?;
    let matches: Vec<_> = timeline["commits"]
        .as_array()
        .ok_or(ForgeError::Transport)?
        .iter()
        .filter_map(|row| row["oid"].as_str())
        .filter(|oid| oid.to_ascii_lowercase().starts_with(&wanted))
        .collect();
    if matches.len() != 1 {
        return Err(ForgeError::NotFound);
    }
    let mut result = params.clone();
    result["commit"] = json!(matches[0]);
    Ok(result)
}

async fn provider_diff(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let pr_route = request_route(params)?;
    let commit = params.get("commit").and_then(Value::as_str);
    let route = if let Some(commit) = commit {
        format!(
            "{}/commits/{commit}",
            pr_route
                .split("/pulls/")
                .next()
                .ok_or(ForgeError::Transport)?
        )
    } else {
        pr_route
    };
    if let Some(path) = params.get("path") {
        let path = path
            .as_str()
            .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 4096)
            .ok_or(ForgeError::Transport)?;
        let sha = |value: &Value| {
            value
                .as_str()
                .filter(|s| {
                    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .map(str::to_ascii_lowercase)
        };
        if commit.is_some() {
            let response = cx
                .rest(
                    Rest::get("getPullRequestDiff", &route)
                        .accept("application/vnd.github.diff")
                        .max_bytes(32 * 1024 * 1024)
                        .timeout(Duration::from_secs(60)),
                )
                .await
                .map_err(|e| fixed_failure(&e))?;
            if response.truncated || response.invalid_utf8() {
                return Err(ForgeError::Transport);
            }
            let patch = paths::file_section(&response.text(), path).ok_or(ForgeError::Transport)?;
            return Ok(json!({"patch":patch,"truncated":false,"nextCursor":null}));
        }
        let revision = params.get("revision").ok_or(ForgeError::Transport)?;
        let base = sha(&revision["baseSha"]).ok_or(ForgeError::Transport)?;
        let head = sha(&revision["headSha"]).ok_or(ForgeError::Transport)?;
        let response = cx
            .rest(Rest::get("getPullRequestDiff", &route))
            .await
            .map_err(|e| fixed_failure(&e))?;
        let refs = response.json().ok_or(ForgeError::Transport)?;
        if sha(&refs["base"]["sha"]).as_deref() != Some(base.as_str())
            || sha(&refs["head"]["sha"]).as_deref() != Some(head.as_str())
        {
            return Err(ForgeError::Transport);
        }
        let repo = route.split("/pulls/").next().ok_or(ForgeError::Transport)?;
        let response = cx
            .rest(
                Rest::get(
                    "getPullRequestDiff",
                    format!("{repo}/compare/{base}...{head}"),
                )
                .accept("application/vnd.github.diff")
                .max_bytes(32 * 1024 * 1024)
                .timeout(Duration::from_secs(60)),
            )
            .await
            .map_err(|e| fixed_failure(&e))?;
        if response.truncated || response.invalid_utf8() {
            return Err(ForgeError::Transport);
        }
        let patch = paths::file_section(&response.text(), path).ok_or(ForgeError::Transport)?;
        return Ok(json!({"patch":patch,"truncated":false,"nextCursor":null}));
    }
    if let Some(cursor) = params.get("cursor") {
        let cursor = cursor.as_str().ok_or(ForgeError::Transport)?;
        if cursor.is_empty()
            || cursor.len() > 7
            || cursor.starts_with('0')
            || !cursor.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(ForgeError::Transport);
        }
        let page_number = cursor.parse::<u32>().map_err(|_| ForgeError::Transport)?;
        if page_number > 100 {
            return Err(ForgeError::Transport);
        }
        return files_page(cx, &route, page_number, commit.is_some())
            .await
            .map_err(|e| fixed_failure(&e));
    }
    if commit.is_some() {
        let mut result = files_page(cx, &route, 1, true)
            .await
            .map_err(|e| fixed_failure(&e))?;
        result["withheldFilesReadable"] = json!(true);
        return Ok(result);
    }
    let response = cx
        .rest(
            Rest::get("getPullRequestDiff", &route)
                .accept("application/vnd.github.diff")
                .timeout(Duration::from_secs(60)),
        )
        .await;
    match response {
        Ok(response) if !response.truncated => {
            Ok(json!({"patch":response.text(),"truncated":false,"nextCursor":null}))
        }
        Ok(_) => {
            let page = files_page(cx, &route, 1, false)
                .await
                .map_err(|e| fixed_failure(&e))?;
            prefer_pinned(cx, &route, page).await
        }
        Err(error @ GhError::Failed { .. }) => files_page(cx, &route, 1, false)
            .await
            .map_err(|_| fixed_failure(&error)),
        Err(error) => Err(fixed_failure(&error)),
    }
}

pub(crate) async fn rpc_diff_file_contents(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    use super::api::encode_component;
    use std::collections::HashSet;
    request_route(params)?;
    if params.as_object().is_none_or(|object| {
        object.keys().any(|key| {
            ![
                "cwd",
                "host",
                "repository",
                "number",
                "commit",
                "changeType",
                "oldPath",
                "newPath",
            ]
            .contains(&key.as_str())
        })
    }) {
        return Err(ForgeError::Transport);
    }
    if params
        .get("commit")
        .is_some_and(|value| value.as_str().is_none_or(|s| s.is_empty() || s.trim() != s))
    {
        return Err(ForgeError::Transport);
    }
    let old_path = params
        .get("oldPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(ForgeError::Transport)?;
    let new_path = params
        .get("newPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(ForgeError::Transport)?;
    let change = params
        .get("changeType")
        .and_then(Value::as_str)
        .filter(|s| ["change", "rename-pure", "rename-changed", "new", "deleted"].contains(s))
        .ok_or(ForgeError::Transport)?;
    let scoped = scoped_commit(cx, params).await?;
    let params = &scoped;
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        if let Some(c) = &cursor
            && (!seen.insert(c.clone()) || seen.len() > 100)
        {
            return Err(ForgeError::PayloadTooLarge);
        }
        let mut input = params.clone();
        if let Some(c) = &cursor {
            input["cursor"] = json!(c);
        }
        let result = provider_diff(cx, &input).await?;
        let patch = result["patch"].as_str().ok_or(ForgeError::Transport)?;
        if paths::paths(patch).iter().any(|(old, new)| {
            old.as_deref().or(new.as_deref()) == Some(old_path)
                && new.as_deref().or(old.as_deref()) == Some(new_path)
        }) {
            break;
        }
        cursor = result["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            return Err(ForgeError::NotFound);
        }
    }
    let pr_route = request_route(params)?;
    let commit = params.get("commit").and_then(Value::as_str);
    let repo = pr_route
        .split("/pulls/")
        .next()
        .ok_or(ForgeError::Transport)?;
    let route = if let Some(commit) = commit {
        format!("{repo}/commits/{commit}")
    } else {
        pr_route.clone()
    };
    let refs = cx
        .rest(Rest::get("getPullRequestDiffFileContents", &route).timeout(Duration::from_secs(60)))
        .await
        .map_err(|e| fixed_failure(&e))?
        .json()
        .ok_or(ForgeError::Transport)?;
    let is_sha = |s: &str| (7..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit());
    let base = if commit.is_some() {
        refs.pointer("/parents/0/sha")
            .and_then(Value::as_str)
            .unwrap_or("")
    } else {
        refs.pointer("/base/sha")
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    if !(is_sha(base) || commit.is_some() && change == "new" && base.is_empty()) {
        return Err(ForgeError::Transport);
    }
    let head = (if commit.is_some() {
        refs.get("sha")
    } else {
        refs.pointer("/head/sha")
    })
    .and_then(Value::as_str)
    .filter(|s| is_sha(s))
    .ok_or(ForgeError::Transport)?;
    let old_ref = if commit.is_none() && change != "new" {
        match cx
            .rest(
                Rest::get(
                    "getPullRequestDiffFileContents",
                    format!("{repo}/compare/{base}...{head}?per_page=1&page=2"),
                )
                .timeout(Duration::from_secs(60)),
            )
            .await
        {
            Ok(response) => response
                .json()
                .and_then(|v| {
                    v.pointer("/merge_base_commit/sha")
                        .and_then(Value::as_str)
                        .filter(|s| is_sha(s))
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| base.to_owned()),
            Err(GhError::Fence(e)) => return Err(e),
            Err(_) => base.to_owned(),
        }
    } else {
        base.to_owned()
    };
    async fn read_file(
        cx: &Ctx,
        repo: &str,
        path: &str,
        revision: &str,
    ) -> Result<String, ForgeError> {
        let path = path
            .split('/')
            .map(encode_component)
            .collect::<Vec<_>>()
            .join("/");
        let request = Rest::get(
            "getPullRequestDiffFileContents",
            format!("{repo}/contents/{path}?ref={}", encode_component(revision)),
        )
        .accept("application/vnd.github.raw+json")
        .max_bytes(1024 * 1024)
        .timeout(Duration::from_secs(60));
        let response = cx.rest(request).await.map_err(|e| fixed_failure(&e))?;
        if response.truncated || response.invalid_utf8() || response.body.contains(&0) {
            return Err(ForgeError::Transport);
        }
        Ok(response.text())
    }
    // The helper starts both reads concurrently; replay preserves the recorded old-then-new order.
    let old = if change == "new" {
        String::new()
    } else {
        read_file(cx, repo, old_path, &old_ref).await?
    };
    let new = if change == "deleted" {
        String::new()
    } else {
        read_file(cx, repo, new_path, head).await?
    };
    Ok(json!({"oldContents":old,"newContents":new}))
}
