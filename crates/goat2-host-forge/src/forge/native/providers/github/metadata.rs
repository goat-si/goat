//! GitHub reviewer, label and base metadata, ported from the v1 pull request provider.
use super::api::{encode_component, repo_route, split_repository};
use super::transport::{Ctx, Graphql, Rest, fixed_failure, raw_failure};
use crate::forge::ForgeError;
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

const REVIEWERS: &str = "query ReviewerCandidates($owner:String!$name:String!$number:Int!$query:String){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){assignableUsers(first:100 query:$query){pageInfo{hasNextPage}nodes{login name avatarUrl}}pullRequest(number:$number){author{__typename login}reviewRequests(first:100){nodes{requestedReviewer{__typename...on User{login name avatarUrl}...on Team{slug combinedSlug teamName:name teamAvatarUrl:avatarUrl}...on Bot{login avatarUrl}}}}}}}";
const LABELS: &str = "query LabelCandidates($owner:String!$name:String!$number:Int!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){labels(first:100 orderBy:{field:NAME direction:ASC}){pageInfo{hasNextPage}nodes{name color description}}pullRequest(number:$number){labels(first:100){nodes{name}}}}}";

fn key(params: &Value) -> Result<(&str, &str, u64), ForgeError> {
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = split_repository(repository).ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
        .ok_or(ForgeError::Transport)?;
    Ok((owner, name, number))
}
fn allowed(params: &Value, fields: &[&str]) -> Result<(), ForgeError> {
    let object = params.as_object().ok_or(ForgeError::Transport)?;
    if !["cwd", "host", "repository"].iter().all(|k| {
        object
            .get(*k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    }) || !object
        .get("number")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0 && n <= u64::from(u32::MAX))
    {
        return Err(ForgeError::Transport);
    }
    if object.keys().any(|k| {
        !["cwd", "host", "repository", "number", "pauses"].contains(&k.as_str())
            && !fields.contains(&k.as_str())
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
fn valid_connection(value: &Value, fields: &[(&str, bool)], page: bool) -> bool {
    if value.is_null() {
        return true;
    }
    let Some(obj) = value.as_object() else {
        return false;
    };
    if page
        && obj
            .get("pageInfo")
            .and_then(|v| v.get("hasNextPage"))
            .and_then(Value::as_bool)
            .is_none()
    {
        return false;
    }
    let Some(list) = obj.get("nodes") else {
        return false;
    };
    if list.is_null() {
        return true;
    }
    list.as_array().is_some_and(|nodes| {
        nodes.iter().all(|node| {
            node.is_null()
                || node.as_object().is_some_and(|o| {
                    fields.iter().all(|(field, nullable)| {
                        o.get(*field)
                            .is_some_and(|v| v.is_string() || (*nullable && v.is_null()))
                    })
                })
        })
    })
}
fn reviewer_pr_valid(pr: &Value) -> bool {
    if pr.is_null() {
        return true;
    }
    let Some(author) = pr.get("author") else {
        return false;
    };
    if !author.is_null()
        && (!author.get("__typename").is_some_and(Value::is_string)
            || !author.get("login").is_some_and(Value::is_string))
    {
        return false;
    }
    let Some(requests) = pr.get("reviewRequests") else {
        return false;
    };
    if requests.is_null() {
        return true;
    }
    let Some(entries) = requests.get("nodes") else {
        return false;
    };
    if entries.is_null() {
        return true;
    }
    entries.as_array().is_some_and(|items| {
        items.iter().all(|item| {
            if item.is_null() {
                return true;
            }
            let Some(raw) = item.get("requestedReviewer") else {
                return false;
            };
            if raw.is_null() {
                return true;
            }
            let Some(kind) = raw.get("__typename").and_then(Value::as_str) else {
                return false;
            };
            let string = |field| raw.get(field).is_some_and(Value::is_string);
            let nullable = |field| raw.get(field).is_some_and(|v| v.is_null() || v.is_string());
            match kind {
                "User" => string("login") && string("avatarUrl") && nullable("name"),
                "Bot" => string("login") && string("avatarUrl"),
                "Team" => {
                    string("slug")
                        && string("combinedSlug")
                        && string("teamName")
                        && nullable("teamAvatarUrl")
                }
                _ => true,
            }
        })
    })
}
fn clean(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn valid(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.is_empty() && s.trim() == s)
}
fn nodes(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value
        .and_then(|v| v.get("nodes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| !v.is_null())
}
async fn query(cx: &Ctx, params: &Value, reviewer: bool) -> Result<Value, ForgeError> {
    let (owner, name, number) = key(params)?;
    let (operation, document, name_op) = if reviewer {
        ("listReviewerCandidates", REVIEWERS, "ReviewerCandidates")
    } else {
        ("listLabelCandidates", LABELS, "LabelCandidates")
    };
    let mut variables = json!({"owner":owner,"name":name,"number":number});
    if reviewer {
        variables["query"] = params.get("query").cloned().unwrap_or(Value::Null);
    }
    let mut request = Graphql::new(operation, document, name_op, variables);
    request.allow_reserve = true;
    let data = cx.graphql(request).await.map_err(|e| fixed_failure(&e))?;
    let repo = data.get("repository").ok_or(ForgeError::Transport)?;
    if repo.is_null() {
        return Err(ForgeError::NotFound);
    }
    Ok(repo.clone())
}

pub(crate) async fn rpc_reviewer_candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params
        .get("query")
        .is_some_and(|v| !valid(v) || v.as_str().is_some_and(|s| s.encode_utf16().count() > 100))
    {
        return Err(ForgeError::Transport);
    }
    allowed(params, &["query"])?;
    let repo = query(cx, params, true).await?;
    let users = repo.get("assignableUsers").ok_or(ForgeError::Transport)?;
    if users.is_null()
        || !valid_connection(
            users,
            &[("login", false), ("name", true), ("avatarUrl", false)],
            true,
        )
    {
        return Err(ForgeError::Transport);
    }
    let truncated = users
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    let pr_value = repo.get("pullRequest").ok_or(ForgeError::Transport)?;
    if !reviewer_pr_valid(pr_value) {
        return Err(ForgeError::Transport);
    }
    let pr = Some(pr_value);
    let author = clean(pr.and_then(|v| v.pointer("/author/login")));
    let mut candidates: Vec<Value> = Vec::new();
    for node in nodes(pr.and_then(|v| v.get("reviewRequests"))) {
        let raw = &node["requestedReviewer"];
        let slug = clean(raw.get("slug"));
        let Some(id) = slug.or_else(|| clean(raw.get("login"))) else {
            continue;
        };
        let kind = if slug.is_some() { "team" } else { "user" };
        let login = if slug.is_some() {
            clean(raw.get("combinedSlug")).unwrap_or(id)
        } else {
            id
        };
        let name = clean(raw.get(if slug.is_some() { "teamName" } else { "name" }));
        let avatar = clean(raw.get(if slug.is_some() {
            "teamAvatarUrl"
        } else {
            "avatarUrl"
        }));
        let candidate = json!({"id":id,"kind":kind,"login":login,"name":name,"avatarUrl":avatar,"isRequested":true});
        if let Some(index) = candidates
            .iter()
            .position(|c| c["id"] == id && c["kind"] == kind)
        {
            candidates[index] = candidate;
        } else {
            candidates.push(candidate);
        }
    }
    let mut matches = Vec::new();
    for user in nodes(Some(users)) {
        let Some(login) = clean(user.get("login")) else {
            continue;
        };
        matches.push(login.to_owned());
        if Some(login) == author
            || candidates
                .iter()
                .any(|c| c["id"] == login && c["kind"] == "user")
        {
            continue;
        }
        candidates.push(json!({"id":login,"kind":"user","login":login,"name":clean(user.get("name")),"avatarUrl":clean(user.get("avatarUrl")),"isRequested":false}));
    }
    if params
        .get("query")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        candidates.retain(|c| {
            c["kind"] == "user"
                && c["id"]
                    .as_str()
                    .is_some_and(|id| matches.iter().any(|m| m == id))
        });
    }
    Ok(json!({"candidates":candidates,"truncated":truncated}))
}

pub(crate) async fn rpc_label_candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    allowed(params, &[])?;
    let repo = query(cx, params, false).await?;
    let labels_value = repo.get("labels").ok_or(ForgeError::Transport)?;
    if !valid_connection(
        labels_value,
        &[("name", false), ("color", false), ("description", true)],
        true,
    ) {
        return Err(ForgeError::Transport);
    }
    let pr_value = repo.get("pullRequest").ok_or(ForgeError::Transport)?;
    if let Some(pr) = Some(pr_value).filter(|v| !v.is_null()) {
        let value = pr.get("labels").ok_or(ForgeError::Transport)?;
        if !valid_connection(value, &[("name", false)], false) {
            return Err(ForgeError::Transport);
        }
    }
    let labels = repo.get("labels");
    let truncated = labels
        .and_then(|v| v.pointer("/pageInfo/hasNextPage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut applied: Vec<String> = Vec::new();
    for item in nodes(repo.pointer("/pullRequest/labels")) {
        if let Some(name) = clean(item.get("name"))
            && !applied.iter().any(|v| v == name)
        {
            applied.push(name.to_owned());
        }
    }
    let mut found: Vec<Value> = Vec::new();
    for item in nodes(labels) {
        let Some(name) = clean(item.get("name")) else {
            continue;
        };
        let value = json!({"name":name,"color":clean(item.get("color")),"description":clean(item.get("description")),"isApplied":applied.iter().any(|v| v == name)});
        if let Some(index) = found.iter().position(|v| v["name"] == name) {
            found[index] = value;
        } else {
            found.push(value);
        }
    }
    let mut candidates: Vec<Value> = applied
        .into_iter()
        .filter(|name| !found.iter().any(|v| v["name"] == *name))
        .map(|name| json!({"name":name,"color":null,"description":null,"isApplied":true}))
        .collect();
    candidates.extend(found);
    Ok(json!({"candidates":candidates,"truncated":truncated}))
}

pub(crate) async fn rpc_base_candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    allowed(params, &[])?;
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .and_then(repo_route)
        .ok_or(ForgeError::Transport)?;
    let reply = cx
        .rest(Rest::get(
            "pullRequestBaseBranches",
            format!("{repository}/branches?per_page=100"),
        ))
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.truncated || reply.invalid_utf8() {
        return Err(ForgeError::Transport);
    }
    let body = reply.json().ok_or(ForgeError::Transport)?;
    let rows = body
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or(ForgeError::Transport)?;
    let mut candidates = Vec::new();
    for row in rows {
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| {
                !s.is_empty()
                    && s.encode_utf16().count() <= 255
                    && s.trim() == *s
                    && !s.chars().any(|c| c <= ' ' || c == '\u{7f}')
            })
            .ok_or(ForgeError::Transport)?;
        candidates.push(name);
    }
    Ok(json!({"candidates":candidates,"truncated":rows.len() == 100}))
}

pub(crate) async fn rpc_request_reviewers(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    allowed(params, &["reviewers", "requested"])?;
    let (owner, name, number) = key(params)?;
    let requested = params
        .get("requested")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    let reviewers = params
        .get("reviewers")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty() && v.len() <= 25)
        .ok_or(ForgeError::Transport)?;
    let mut users = Vec::new();
    let mut teams = Vec::new();
    for item in reviewers {
        let obj = item
            .as_object()
            .filter(|o| o.len() == 2)
            .ok_or(ForgeError::Transport)?;
        let id = obj
            .get("id")
            .filter(|v| valid(v))
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?;
        match obj.get("kind").and_then(Value::as_str) {
            Some("user") => users.push(id),
            Some("team") => teams.push(id),
            _ => return Err(ForgeError::Transport),
        }
    }
    let method = if requested {
        ForgeMethod::Post
    } else {
        ForgeMethod::Delete
    };
    let route = format!("repos/{owner}/{name}/pulls/{number}/requested_reviewers");
    cx.rest(
        Rest::new("setReviewerRequest", method, route)
            .body(json!({"reviewers":users,"team_reviewers":teams})),
    )
    .await
    .map_err(|e| raw_failure(&e))?;
    Ok(json!({}))
}

pub(crate) async fn rpc_set_labels(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    allowed(params, &["labels", "applied"])?;
    let (owner, name, number) = key(params)?;
    let applied = params
        .get("applied")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    let labels = params
        .get("labels")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty() && v.len() <= 25 && v.iter().all(valid))
        .ok_or(ForgeError::Transport)?;
    let route = format!("repos/{owner}/{name}/issues/{number}/labels");
    if applied {
        cx.rest(Rest::new("setLabels", ForgeMethod::Post, route).body(json!({"labels":labels})))
            .await
            .map_err(|e| raw_failure(&e))?;
    } else {
        for label in labels {
            let label = label.as_str().ok_or(ForgeError::Transport)?;
            cx.rest(Rest::new(
                "setLabels",
                ForgeMethod::Delete,
                format!("{route}/{}", encode_component(label)),
            ))
            .await
            .map_err(|e| raw_failure(&e))?;
        }
    }
    Ok(json!({}))
}

#[cfg(test)]
#[path = "metadata_tests.rs"]
mod tests;
