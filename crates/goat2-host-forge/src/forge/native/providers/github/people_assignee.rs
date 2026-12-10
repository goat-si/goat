//! Assignee identity, bounded candidates and writes.
use super::super::transport::{Ctx, Graphql, Rest, raw_failure};
use crate::forge::ForgeError;
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

const CANDIDATES: &str = "query AssigneeCandidates($owner:String!$name:String!$number:Int!$query:String){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){assignableUsers(first:100 query:$query){nodes{id login name avatarUrl}pageInfo{hasNextPage}}pullRequest(number:$number){assignees(first:100){nodes{id login name avatarUrl}pageInfo{hasNextPage}}}}}";
const PERMISSION: &str = "query AssigneePermission($owner:String!$name:String!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){viewerPermission}}";
const IDENTITY: &str = "query AssigneeIdentity($id:ID!){goatRateLimit:rateLimit{cost} node(id:$id){__typename ...on User{id login}}}";
struct Key<'a> {
    owner: &'a str,
    name: &'a str,
    number: u64,
}
impl<'a> Key<'a> {
    fn parse(params: &'a Value) -> Result<Self, ForgeError> {
        let repo = params["repository"].as_str().ok_or(ForgeError::Transport)?;
        let (owner, name) = repo.split_once('/').ok_or(ForgeError::Transport)?;
        if [owner, name].iter().any(|v| {
            v.is_empty()
                || *v == "."
                || *v == ".."
                || !v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        }) {
            return Err(ForgeError::Transport);
        }
        let number = params["number"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 2_147_483_647)
            .ok_or(ForgeError::Transport)?;
        Ok(Self {
            owner,
            name,
            number,
        })
    }
}
fn id_valid(id: &str) -> bool {
    !id.is_empty()
        && id.encode_utf16().count() <= 512
        && id.trim() == id
        && !id.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
}
fn login_valid(login: &str) -> bool {
    if login.is_empty() || login.len() > 100 {
        return false;
    }
    let login = login.strip_suffix("[bot]").unwrap_or(login);
    login
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
async fn graph(
    cx: &Ctx,
    doc: &'static str,
    name: &'static str,
    variables: Value,
) -> Result<Value, ForgeError> {
    let mut request = Graphql::new("assigneeCandidates", doc, name, variables);
    request.allow_reserve = true;
    cx.graphql(request).await.map_err(|e| raw_failure(&e))
}
fn actor(value: &Value) -> Result<Value, ForgeError> {
    let login = value["login"]
        .as_str()
        .filter(|v| login_valid(v))
        .ok_or(ForgeError::Transport)?;
    let name = value
        .get("name")
        .filter(|v| v.is_null() || v.is_string())
        .ok_or(ForgeError::Transport)?;
    let avatar = value
        .get("avatarUrl")
        .filter(|v| v.is_null() || v.is_string())
        .ok_or(ForgeError::Transport)?;
    let avatar = avatar
        .as_str()
        .filter(|v| !v.chars().any(|c| c.is_whitespace() || c.is_control()))
        .and_then(|v| url::Url::parse(v).ok())
        .filter(|v| {
            matches!(v.scheme(), "http" | "https")
                && v.host_str().is_some()
                && v.username().is_empty()
                && v.password().is_none()
        })
        .map(|v| v.to_string());
    Ok(json!({"login":login,"name":name,"avatarUrl":avatar}))
}
fn connection(value: &Value) -> Result<(Vec<Value>, bool), ForgeError> {
    let rows = value["nodes"]
        .as_array()
        .filter(|r| r.len() <= 100)
        .ok_or(ForgeError::Transport)?;
    let next = value["pageInfo"]["hasNextPage"]
        .as_bool()
        .ok_or(ForgeError::Transport)?;
    let mut out = Vec::new();
    for row in rows {
        let id = row["id"]
            .as_str()
            .filter(|id| id_valid(id))
            .ok_or(ForgeError::Transport)?;
        let mut item = actor(row)?;
        item["id"] = json!(id);
        item["isAssigned"] = json!(false);
        out.push(item);
    }
    Ok((out, next))
}
async fn fetch(
    cx: &Ctx,
    key: &Key<'_>,
    query: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>, bool), ForgeError> {
    let response = graph(
        cx,
        CANDIDATES,
        "AssigneeCandidates",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"query":query}),
    )
    .await?;
    let repo = &response["repository"];
    let (assigned, more) = connection(&repo["pullRequest"]["assignees"])?;
    if more {
        return Err(ForgeError::Transport);
    }
    let (assignable, truncated) = connection(&repo["assignableUsers"])?;
    Ok((assigned, assignable, truncated))
}
pub(super) async fn candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    let query = match params.get("query") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|v| !v.is_empty() && v.trim() == *v && v.encode_utf16().count() <= 100)
                .ok_or(ForgeError::Transport)?,
        ),
    };
    let (assigned, assignable, truncated) = fetch(cx, &key, query).await?;
    let mut result: Vec<Value> = Vec::new();
    for mut item in assignable.into_iter().chain(assigned.iter().cloned()) {
        if result.iter().any(|v| v["id"] == item["id"]) {
            continue;
        }
        item["isAssigned"] = json!(assigned.iter().any(|v| v["id"] == item["id"]));
        if query.is_none_or(|q| {
            item["login"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase()
                .contains(&q.to_lowercase())
                || item["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&q.to_lowercase())
        }) {
            result.push(item);
        }
    }
    Ok(json!({"candidates":result,"truncated":truncated}))
}
pub(super) async fn set(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    let assigned = params["assigned"].as_bool().ok_or(ForgeError::Transport)?;
    let ids = params["assignees"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= 25)
        .ok_or(ForgeError::Transport)?;
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        let id = id
            .as_str()
            .filter(|id| id_valid(id))
            .ok_or(ForgeError::Transport)?;
        if !seen.insert(id) {
            return Err(ForgeError::Transport);
        }
    }
    let perm = graph(
        cx,
        PERMISSION,
        "AssigneePermission",
        json!({"owner":key.owner,"name":key.name}),
    )
    .await;
    if !perm
        .ok()
        .and_then(|v| {
            v["repository"]["viewerPermission"]
                .as_str()
                .map(str::to_owned)
        })
        .is_some_and(|v| matches!(v.as_str(), "TRIAGE" | "WRITE" | "MAINTAIN" | "ADMIN"))
    {
        return Err(ForgeError::WritePrecondition);
    }
    let mut names = Vec::new();
    for id in ids {
        let identity = graph(cx, IDENTITY, "AssigneeIdentity", json!({"id":id})).await?;
        let node = &identity["node"];
        let login = node["login"]
            .as_str()
            .filter(|v| login_valid(v))
            .ok_or(ForgeError::WritePrecondition)?;
        if node["__typename"] != "User" || node["id"] != *id {
            return Err(ForgeError::WritePrecondition);
        }
        let (assigned_users, assignable, _) = fetch(cx, &key, Some(login)).await?;
        let mut pool = assignable;
        if !assigned {
            pool.extend(assigned_users);
        }
        let found = pool
            .iter()
            .find(|v| {
                v["id"] == *id
                    && v["login"]
                        .as_str()
                        .is_some_and(|v| v.eq_ignore_ascii_case(login))
            })
            .ok_or(ForgeError::WritePrecondition)?;
        names.push(found["login"].clone());
    }
    let method = if assigned {
        ForgeMethod::Post
    } else {
        ForgeMethod::Delete
    };
    let route = format!(
        "repos/{}/{}/issues/{}/assignees",
        key.owner, key.name, key.number
    );
    cx.rest(Rest::new("setAssignees", method, route).body(json!({"assignees":names})))
        .await
        .map_err(|e| raw_failure(&e))?;
    Ok(json!({}))
}

const DETAIL: &str = "query PullRequestAssignees($owner:String!$name:String!$number:Int!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){assignees(first:100){nodes{login name avatarUrl}pageInfo{hasNextPage}}}}}";

pub(super) async fn read(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    let response = graph(
        cx,
        DETAIL,
        "PullRequestAssignees",
        json!({"owner":key.owner,"name":key.name,"number":key.number}),
    )
    .await?;
    let conn = &response["repository"]["pullRequest"]["assignees"];
    let rows = conn["nodes"]
        .as_array()
        .filter(|v| v.len() <= 100)
        .ok_or(ForgeError::Transport)?;
    if conn["pageInfo"]["hasNextPage"].as_bool() != Some(false) {
        return Err(ForgeError::Transport);
    }
    let values: Result<Vec<_>, _> = rows.iter().map(actor).collect();
    Ok(json!(values?))
}
pub(super) async fn permission(
    cx: &Ctx,
    params: &Value,
    milestone: bool,
) -> Result<bool, ForgeError> {
    let key = Key::parse(params)?;
    let response = graph(
        cx,
        PERMISSION,
        "AssigneePermission",
        json!({"owner":key.owner,"name":key.name}),
    )
    .await?;
    let repo = response["repository"]
        .as_object()
        .ok_or(ForgeError::Transport)?;
    Ok(match repo.get("viewerPermission").and_then(Value::as_str) {
        Some("WRITE" | "MAINTAIN" | "ADMIN") => true,
        Some("TRIAGE") => !milestone,
        _ => false,
    })
}
