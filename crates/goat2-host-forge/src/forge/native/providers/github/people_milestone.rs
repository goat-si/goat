//! Milestone operations, including identity checks before and after writes.
use super::super::api::ApiUrls;
use super::super::transport::{Ctx, Graphql, Rest, raw_failure};
use crate::forge::ForgeError;
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

const PERMISSION: &str = "query AssigneePermission($owner:String!$name:String!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){viewerPermission}}";

struct Key<'a> {
    repo: &'a str,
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
            repo,
            owner,
            name,
            number,
        })
    }
    fn base(&self) -> String {
        format!("repos/{}", self.repo)
    }
    fn issue(&self) -> String {
        format!("{}/issues/{}", self.base(), self.number)
    }
}
fn parsed_milestone(row: &Value) -> Result<Value, ForgeError> {
    let number = row["number"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let title = row["title"].as_str().ok_or(ForgeError::Transport)?;
    let description = row
        .get("description")
        .filter(|v| v.is_null() || v.is_string())
        .ok_or(ForgeError::Transport)?;
    let due = row
        .get("due_on")
        .filter(|v| v.is_null() || v.is_string())
        .ok_or(ForgeError::Transport)?;
    Ok(json!({"number":number,"title":title,"description":description,"dueOn":due}))
}
fn valid_url(cx: &Ctx, route: &str, value: &Value) -> bool {
    let Some(url) = value.as_str().and_then(|v| url::Url::parse(v).ok()) else {
        return false;
    };
    let mut urls = ApiUrls::for_host(&cx.host);
    if let Some(origin) = &cx.shared.origin_override {
        urls = urls.with_origin(origin);
    }
    let expected = urls.rest_url(route);
    let Ok(expected) = url::Url::parse(&expected) else {
        return false;
    };
    url.scheme() == expected.scheme()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.origin() == expected.origin()
        && url.path().eq_ignore_ascii_case(expected.path())
}
fn current(cx: &Ctx, key: &Key<'_>, body: &Value) -> Result<Value, ForgeError> {
    if body["number"].as_u64() != Some(key.number) || !valid_url(cx, &key.issue(), &body["url"]) {
        return Err(ForgeError::Transport);
    }
    let selected = body.get("milestone").ok_or(ForgeError::Transport)?;
    if selected.is_null() {
        Ok(Value::Null)
    } else {
        parsed_milestone(selected)
    }
}
async fn selected(cx: &Ctx, key: &Key<'_>) -> Result<Value, ForgeError> {
    let reply = cx
        .rest(Rest::get("readMilestone", key.issue()))
        .await
        .map_err(|e| raw_failure(&e))?;
    current(cx, key, &reply.json().ok_or(ForgeError::Transport)?)
}
async fn permission(cx: &Ctx, key: &Key<'_>) -> Result<bool, ForgeError> {
    let mut request = Graphql::new(
        "assigneeCandidates",
        PERMISSION,
        "AssigneePermission",
        json!({"owner":key.owner,"name":key.name}),
    );
    request.allow_reserve = true;
    let data = cx.graphql(request).await.map_err(|e| raw_failure(&e))?;
    let repo = data["repository"]
        .as_object()
        .ok_or(ForgeError::Transport)?;
    Ok(matches!(
        repo.get("viewerPermission").and_then(Value::as_str),
        Some("WRITE" | "MAINTAIN" | "ADMIN")
    ))
}
async fn open(cx: &Ctx, key: &Key<'_>, page: usize) -> Result<(Vec<Value>, bool), ForgeError> {
    let route = format!(
        "{}/milestones?state=open&per_page=50&page={page}",
        key.base()
    );
    let reply = cx
        .rest(Rest::get("milestoneCandidates", route))
        .await
        .map_err(|e| raw_failure(&e))?;
    let next = reply.header("link").is_some_and(|s| {
        s.split(',').any(|part| {
            part.to_ascii_lowercase().contains("rel=\"next\"")
                || part.to_ascii_lowercase().contains("rel=next")
        })
    });
    let body = reply.json().ok_or(ForgeError::Transport)?;
    let rows = body
        .as_array()
        .filter(|v| v.len() <= 50)
        .ok_or(ForgeError::Transport)?;
    let mut values = Vec::new();
    for row in rows {
        if row["state"] != "open" {
            return Err(ForgeError::Transport);
        }
        values.push(parsed_milestone(row)?);
    }
    Ok((values, next))
}
pub(super) async fn candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    let query = match params.get("query") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .filter(|s| !s.is_empty() && s.trim() == *s && s.encode_utf16().count() <= 100)
                .ok_or(ForgeError::Transport)?;
            Some(s.to_lowercase())
        }
    };
    let max = if query.is_some() { 10 } else { 1 };
    let mut values = Vec::new();
    let mut truncated = false;
    for page in 1..=max {
        let (rows, next) = open(cx, &key, page).await?;
        let matches: Vec<_> = rows
            .into_iter()
            .filter(|item| {
                query.as_ref().is_none_or(|q| {
                    format!(
                        "{} {}",
                        item["title"].as_str().unwrap_or_default(),
                        item["description"].as_str().unwrap_or_default()
                    )
                    .to_lowercase()
                    .contains(q)
                })
            })
            .collect();
        let room = 50usize.saturating_sub(values.len());
        if matches.len() > room {
            truncated = true;
        }
        values.extend(matches.into_iter().take(room));
        if truncated || !next {
            break;
        }
        if values.len() == 50 || page == max {
            truncated = true;
            break;
        }
    }
    let selected = selected(cx, &key).await?;
    for item in &mut values {
        item["isCurrent"] = json!(!selected.is_null() && item["number"] == selected["number"]);
    }
    Ok(json!({"candidates":values,"truncated":truncated}))
}
pub(super) async fn set(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    let value = params.get("milestone").ok_or(ForgeError::Transport)?;
    if !value.is_null()
        && !value
            .as_u64()
            .is_some_and(|n| n > 0 && n <= u32::MAX as u64)
    {
        return Err(ForgeError::Transport);
    }
    if !permission(cx, &key).await.unwrap_or(false) {
        return Err(ForgeError::WritePrecondition);
    }
    if !value.is_null() {
        let route = format!("{}/milestones/{}", key.base(), value);
        let reply = cx
            .rest(Rest::get("validateMilestone", &route))
            .await
            .map_err(|_| ForgeError::WritePrecondition)?;
        let body = reply.json().ok_or(ForgeError::WritePrecondition)?;
        let parsed = parsed_milestone(&body).map_err(|_| ForgeError::WritePrecondition)?;
        if body["state"] != "open"
            || parsed["number"] != *value
            || !valid_url(cx, &route, &body["url"])
        {
            return Err(ForgeError::WritePrecondition);
        }
    }
    let request =
        Rest::new("setMilestone", ForgeMethod::Patch, key.issue()).body(json!({"milestone":value}));
    let reply = cx.rest(request).await.map_err(|e| raw_failure(&e))?;
    let result = current(cx, &key, &reply.json().ok_or(ForgeError::Transport)?)?;
    if if value.is_null() {
        !result.is_null()
    } else {
        result["number"] != *value
    } {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

pub(super) async fn read(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = Key::parse(params)?;
    Ok(json!({"current": selected(cx, &key).await?}))
}
