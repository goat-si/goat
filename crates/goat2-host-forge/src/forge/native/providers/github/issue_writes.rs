//! GitHub issue permissions and mutation handling.
use super::api::{repo_route, split_repository};
use super::transport::{Ctx, Graphql, Rest, raw_failure};
use crate::forge::ForgeError;
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

const PERMISSIONS: &str = "query IssueWritePermissions($owner:String!$name:String!$number:Int!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){viewerPermission viewerCanCreateIssues issue(number:$number){viewerCanUpdate viewerCanUpdateMetadata viewerCanClose viewerCanReopen}}viewer{id}}";
const CANDIDATES: &str = "query IssueWriteCandidates($owner:String!$name:String!$query:String){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){labels(first:30 query:$query){nodes{name}pageInfo{hasNextPage}} assignableUsers(first:30 query:$query){nodes{login}pageInfo{hasNextPage}}}}";

fn clean_string(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.encode_utf16().count() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}
fn key(params: &Value) -> Result<(&str, &str, u64), ForgeError> {
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = split_repository(repo).ok_or(ForgeError::Transport)?;
    if ![owner, name].iter().all(|part| {
        part.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return Err(ForgeError::Transport);
    }
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| (1..=2147483647).contains(n))
        .ok_or(ForgeError::Transport)?;
    Ok((owner, name, number))
}
pub(crate) fn parse_permissions(value: &Value) -> Result<Value, ForgeError> {
    let fail = || ForgeError::Transport;
    let account = value
        .pointer("/viewer/id")
        .and_then(Value::as_str)
        .filter(|s| clean_string(s, 512))
        .ok_or_else(fail)?;
    let repo = value
        .get("repository")
        .and_then(Value::as_object)
        .ok_or_else(fail)?;
    let permission = repo.get("viewerPermission").ok_or_else(fail)?;
    if !permission.is_null()
        && !matches!(
            permission.as_str(),
            Some("ADMIN" | "MAINTAIN" | "WRITE" | "TRIAGE" | "READ")
        )
    {
        return Err(fail());
    }
    let writer = matches!(
        permission.as_str(),
        Some("ADMIN" | "MAINTAIN" | "WRITE" | "TRIAGE")
    );
    let create = repo
        .get("viewerCanCreateIssues")
        .and_then(Value::as_bool)
        .ok_or_else(fail)?;
    let issue = repo.get("issue").ok_or_else(fail)?;
    let mut update = false;
    let mut close = false;
    let mut reopen = false;
    let mut metadata = writer;
    if !issue.is_null() {
        update = issue
            .get("viewerCanUpdate")
            .and_then(Value::as_bool)
            .ok_or_else(fail)?;
        close = issue
            .get("viewerCanClose")
            .and_then(Value::as_bool)
            .ok_or_else(fail)?;
        reopen = issue
            .get("viewerCanReopen")
            .and_then(Value::as_bool)
            .ok_or_else(fail)?;
        let meta = issue.get("viewerCanUpdateMetadata").ok_or_else(fail)?;
        if !meta.is_null() && !meta.is_boolean() {
            return Err(fail());
        }
        metadata |= meta.as_bool() == Some(true);
    }
    Ok(
        json!({"accountId":account,"create":create,"comment":!issue.is_null() && writer,"update":update,"close":close,"reopen":reopen,"metadata":metadata}),
    )
}
pub(crate) async fn permissions(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let (owner, name, number) = key(params)?;
    let mut query = Graphql::new(
        "issueWritePermissions",
        PERMISSIONS,
        "IssueWritePermissions",
        json!({"owner":owner,"name":name,"number":number}),
    );
    query.allow_reserve = true;
    let result = cx.graphql(query).await.map_err(|e| raw_failure(&e))?;
    parse_permissions(&result)
}
pub(crate) async fn rpc_issue_capabilities(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    super::issues::validate_params(params, &[])?;
    permissions(cx, params).await
}
pub(crate) async fn rpc_issue_candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    super::issues::validate_params(params, &["query"])?;
    let (owner, name, _) = key(params)?;
    let query = match params.get("query") {
        None => Value::Null,
        Some(Value::String(s)) if clean_string(s, 100) => json!(s),
        _ => return Err(ForgeError::Transport),
    };
    let mut request = Graphql::new(
        "issueWritePermissions",
        CANDIDATES,
        "IssueWriteCandidates",
        json!({"owner":owner,"name":name,"query":query}),
    );
    request.allow_reserve = true;
    let data = cx.graphql(request).await.map_err(|e| raw_failure(&e))?;
    let parse = |field: &str, name: &str| -> Result<(Vec<String>, bool), ForgeError> {
        let node = data
            .pointer(&format!("/repository/{field}"))
            .ok_or(ForgeError::Transport)?;
        let items = node
            .get("nodes")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 30)
            .ok_or(ForgeError::Transport)?;
        let mut names = Vec::new();
        for item in items {
            let s = item
                .get(name)
                .and_then(Value::as_str)
                .filter(|s| clean_string(s, 256))
                .ok_or(ForgeError::Transport)?;
            if names
                .iter()
                .any(|n: &String| n.to_lowercase() == s.to_lowercase())
            {
                return Err(ForgeError::Transport);
            }
            names.push(s.to_owned());
        }
        let more = node
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            .ok_or(ForgeError::Transport)?;
        Ok((names, more))
    };
    let (labels, a) = parse("labels", "name")?;
    let (assignees, b) = parse("assignableUsers", "login")?;
    Ok(json!({"labels":labels,"assignees":assignees,"truncated":a||b}))
}
pub(crate) async fn rpc_issue_write(
    cx: &Ctx,
    params: &Value,
    method: &str,
) -> Result<Value, ForgeError> {
    let extra = match method {
        "issue.create" | "issue.update" => &["title", "body", "labels", "assignees"][..],
        "issue.comment" => &["body"][..],
        "issue.state" => &["state", "stateReason"][..],
        _ => return Err(ForgeError::Transport),
    };
    super::issues::validate_params(params, extra)?;
    let fail = || ForgeError::Transport;
    let (_, _, number) = key(params)?;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or_else(fail)?;
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or_else(fail)?;
    let route = format!("{}/issues", repo_route(repo).ok_or_else(fail)?);
    let kind = method.strip_prefix("issue.").ok_or_else(fail)?;
    let title = params.get("title");
    let body = params.get("body");
    if let Some(v) = title
        && v.as_str()
            .is_none_or(|s| s.encode_utf16().count() > 1024 || s.trim().is_empty())
    {
        return Err(fail());
    }
    if let Some(v) = body
        && v.as_str().is_none_or(|s| s.encode_utf16().count() > 65536)
    {
        return Err(fail());
    }
    for (field, max) in [("labels", 256), ("assignees", 100)] {
        if let Some(value) = params.get(field) {
            let names = value
                .as_array()
                .filter(|v| v.len() <= 30)
                .ok_or_else(fail)?;
            let mut seen = std::collections::HashSet::new();
            for v in names {
                let name = v
                    .as_str()
                    .filter(|s| clean_string(s, max))
                    .ok_or_else(fail)?;
                if !seen.insert(name.to_lowercase()) {
                    return Err(fail());
                }
            }
        }
    }
    match kind {
        "create" if title.is_some() && body.is_some() => {}
        "comment"
            if body
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty()) => {}
        "update"
            if ["title", "body", "labels", "assignees"]
                .iter()
                .any(|k| params.get(*k).is_some()) => {}
        "state" => {
            let state = params
                .get("state")
                .and_then(Value::as_str)
                .ok_or_else(fail)?;
            let reason = match params.get("stateReason") {
                None => None,
                Some(v) => Some(v.as_str().ok_or_else(fail)?),
            };
            if !matches!(
                (state, reason),
                ("open", None | Some("reopened"))
                    | ("closed", None | Some("completed" | "not_planned"))
            ) {
                return Err(fail());
            }
        }
        _ => return Err(fail()),
    }
    let caps = permissions(cx, params)
        .await
        .map_err(|_| ForgeError::WritePrecondition)?;
    let grant = if kind == "state" {
        if params["state"] == "open" {
            "reopen"
        } else {
            "close"
        }
    } else {
        kind
    };
    if caps[grant] != true
        || ((params.get("labels").is_some() || params.get("assignees").is_some())
            && caps["metadata"] != true)
    {
        return Err(ForgeError::WritePrecondition);
    }
    if kind != "create" {
        let reply = cx
            .rest(Rest::get("issueVerify", format!("{route}/{number}")).max_bytes(262144))
            .await
            .map_err(|_| ForgeError::WritePrecondition)?;
        let v = reply.json().ok_or(ForgeError::WritePrecondition)?;
        if reply.status != 200
            || v["number"].as_u64() != Some(number)
            || v.get("pull_request").is_some()
        {
            return Err(ForgeError::WritePrecondition);
        }
    }
    let mut payload = serde_json::Map::new();
    for field in match kind {
        "create" | "update" => &["title", "body", "labels", "assignees"][..],
        "comment" => &["body"][..],
        _ => &["state"][..],
    } {
        if let Some(v) = params.get(*field) {
            payload.insert((*field).into(), v.clone());
        }
    }
    if let Some(reason) = params.get("stateReason") {
        payload.insert("state_reason".into(), reason.clone());
    }
    let (operation, http, path) = match kind {
        "create" => ("issueCreate", ForgeMethod::Post, route),
        "comment" => (
            "issueComment",
            ForgeMethod::Post,
            format!("{route}/{number}/comments"),
        ),
        "state" => (
            "issueState",
            ForgeMethod::Patch,
            format!("{route}/{number}"),
        ),
        _ => (
            "issueUpdate",
            ForgeMethod::Patch,
            format!("{route}/{number}"),
        ),
    };
    let reply = cx
        .rest(Rest::new(operation, http, path).body(Value::Object(payload)))
        .await
        .map_err(|_| fail())?;
    if reply.status
        != if matches!(kind, "create" | "comment") {
            201
        } else {
            200
        }
        || reply.body.len() > 262144
    {
        return Err(fail());
    }
    let value = reply.json().ok_or_else(fail)?;
    if kind == "comment" {
        if !value["id"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
        {
            return Err(fail());
        }
        return Ok(json!({}));
    }
    let returned = value["number"]
        .as_u64()
        .filter(|n| (1..=2147483647).contains(n))
        .ok_or_else(fail)?;
    if kind != "create" && returned != number {
        return Err(fail());
    }
    if kind == "update" {
        if let Some(title) = title
            && value.get("title") != Some(title)
        {
            return Err(fail());
        }
        if let Some(body) = body
            && value.get("body") != Some(body)
            && !(body == "" && value["body"].is_null())
        {
            return Err(fail());
        }
    }
    if matches!(kind, "create" | "update") {
        for (field, key) in [("labels", "name"), ("assignees", "login")] {
            if let Some(expected) = params.get(field).and_then(Value::as_array) {
                let actual = value
                    .get(field)
                    .and_then(Value::as_array)
                    .ok_or_else(fail)?;
                if actual.len() != expected.len() {
                    return Err(fail());
                }
                let mut names = std::collections::HashSet::new();
                for v in actual {
                    let name = v
                        .get(key)
                        .and_then(Value::as_str)
                        .ok_or_else(fail)?
                        .to_lowercase();
                    if !names.insert(name.clone())
                        || !expected
                            .iter()
                            .any(|e| e.as_str().is_some_and(|s| s.to_lowercase() == name))
                    {
                        return Err(fail());
                    }
                }
            }
        }
    }
    if kind == "state"
        && (value["state"] != params["state"]
            || params
                .get("stateReason")
                .is_some_and(|v| value.get("state_reason") != Some(v)))
    {
        return Err(fail());
    }
    if kind == "create" {
        let url =
            url::Url::parse(value["html_url"].as_str().ok_or_else(fail)?).map_err(|_| fail())?;
        let expected = url::Url::parse(&format!("https://{host}/{repo}/issues/{returned}"))
            .map_err(|_| fail())?;
        if url.scheme() != "https"
            || url.origin() != expected.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.path().eq_ignore_ascii_case(expected.path())
        {
            return Err(fail());
        }
        return Ok(json!({"number":returned,"url":url.as_str()}));
    }
    Ok(json!({}))
}

#[cfg(test)]
#[path = "issue_writes_tests.rs"]
mod tests;
