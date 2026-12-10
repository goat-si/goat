//! Closed helper DTO mapping and URL validation (`drivers/mapping.ts`, `safeHttpUrl.ts`).

use crate::forge::ForgeError;
use serde_json::{Value, json};

/// A validated helper pull request key.
pub(crate) struct Key<'a> {
    pub host: &'a str,
    pub repository: &'a str,
    pub number: u64,
}

pub(crate) fn key(params: &Value) -> Result<Key<'_>, ForgeError> {
    let object = params.as_object().ok_or(ForgeError::Transport)?;
    if object
        .keys()
        .any(|k| !["cwd", "host", "repository", "number"].contains(&k.as_str()))
    {
        return Err(ForgeError::Transport);
    }
    let string = |k: &str| {
        object
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(ForgeError::Transport)
    };
    string("cwd")?;
    let number = object
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
        .ok_or(ForgeError::Transport)?;
    Ok(Key {
        host: string("host")?,
        repository: string("repository")?,
        number,
    })
}

/// Helper URL validation, including credential and whitespace rejection.
pub(crate) fn safe_http_url(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| c <= '\u{1f}' || c == '\u{7f}' || c.is_whitespace() || c == '\u{feff}')
    {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed.to_string())
}

/// Convert a v1 provider summary or detail into the helper's summary DTO.
pub(crate) fn to_summary(
    key: &Key<'_>,
    value: &Value,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    if value["number"].as_u64() != Some(key.number) {
        return Err(ForgeError::Transport);
    }
    let url = safe_http_url(&value["url"]).ok_or(ForgeError::Transport)?;
    let mut result = json!({"host":key.host,"repository":key.repository,"number":key.number,"url":url,
        "state":value["state"],"title":value["title"],"headBranch":value["headBranch"],
        "baseBranch":value["baseBranch"],"isDraft":value["isDraft"].as_bool().unwrap_or(false),
        "updatedAt":value["updatedAt"],"syncedAt":synced_at});
    for field in [
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
    ] {
        if let Some(v) = value.get(field)
            && (!v.is_null() || !["author", "reviewDecision", "checksState"].contains(&field))
        {
            result[field] = v.clone();
        }
    }
    if let Some(author) = value.get("author").filter(|a| !a.is_null()) {
        let mut actor = json!({"login":author["login"], "name":author["name"], "avatarUrl":author["avatarUrl"]});
        if let Some(bot) = author.get("isBot") {
            actor["isBot"] = bot.clone();
        }
        result["author"] = actor;
    }
    if let Some(labels) = value.get("labels").and_then(Value::as_array) {
        let labels: Vec<Value> = labels
            .iter()
            .take(20)
            .filter_map(|label| {
                let name = label.get("name")?.as_str()?;
                let color = label.get("color").unwrap_or(&Value::Null);
                let valid_color = color.is_null()
                    || color
                        .as_str()
                        .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()));
                (!name.trim().is_empty()
                    && name.len() <= 512
                    && !name.chars().any(char::is_control)
                    && valid_color)
                    .then(|| json!({"name":name.trim(),"color":color}))
            })
            .collect();
        result["labels"] = json!(labels);
    }
    Ok(result)
}

/// Convert a v1 provider detail into the helper's closed detail DTO.
pub(crate) fn to_detail(
    key: &Key<'_>,
    value: &Value,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    let reviewers = value["reviewers"].as_array().ok_or(ForgeError::Transport)?;
    let actors: Vec<Value> = reviewers.iter().map(|actor| {
        let mut out = json!({"login": actor["login"], "name": actor["name"], "avatarUrl": actor["avatarUrl"]});
        if let Some(bot) = actor.get("isBot") { out["isBot"] = bot.clone(); }
        out
    }).collect();
    let caps = &value["mergeCapabilities"];
    let mut capabilities =
        json!({"merge":caps["merge"], "squash":caps["squash"], "rebase":caps["rebase"]});
    if let Some(ff) = caps.get("fast-forward") {
        capabilities["fast-forward"] = ff.clone();
    }
    let checks = value["checks"].as_array().ok_or(ForgeError::Transport)?;
    let checks: Vec<Value> = checks.iter().map(|check| {
        let mut out = json!({"name":check["name"], "status":check["status"], "description":check["description"], "url":safe_http_url(&check["url"])});
        for field in ["required", "placeholder"] {
            if let Some(v) = check.get(field) { out[field] = v.clone(); }
        }
        out
    }).collect();
    let mut result = json!({"summary":to_summary(key, value, synced_at)?, "body":value["body"], "reviewers":actors, "checks":checks, "mergeCapabilities":capabilities});
    for field in ["mergeStateStatus", "behindBy", "headSha"] {
        if let Some(v) = value.get(field)
            && !(field == "headSha" && v.is_null())
        {
            result[field] = v.clone();
        }
    }
    if key.host.eq_ignore_ascii_case("github.com")
        && let Some(r) = value.get("mergeQueueRemoval")
    {
        result["mergeQueueRemoval"] =
            json!({"id":r["id"], "removedAt":r["removedAt"], "reason":r["reason"]});
    }
    Ok(result)
}

#[cfg(test)]
#[path = "mapping_tests.rs"]
mod tests;
