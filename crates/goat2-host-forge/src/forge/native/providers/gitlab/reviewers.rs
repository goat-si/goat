//! Reviewer candidate and request writes (v1 `gitLabProjectUsers.ts`, `GitLabPullRequestCli.ts`).

use super::{
    Call,
    api::{GlError, encode_component},
    model::{self, Actor, Obj},
    reads,
};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

fn candidate(actor: &Actor, id: i64, requested: bool) -> Value {
    let mut value = actor.to_json();
    value["id"] = json!(id.to_string());
    value["kind"] = json!("user");
    value["isRequested"] = json!(requested);
    value
}

/// v1 `makeReviewerCandidates`.
pub(crate) async fn candidates(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let search = input
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let suffix = if search.encode_utf16().count() >= 3 {
        format!("&search={}", encode_component(search))
    } else {
        String::new()
    };
    let path = format!("{}/users?per_page=100{suffix}", reads::project(call));
    let (mr, users) =
        futures_util::try_join!(reads::merge_request(call), call.api.get_json(&path))?;
    let users = users.as_array().ok_or(GlError::Decode)?;
    let needle = search.to_lowercase();
    let local = !needle.is_empty() && needle.encode_utf16().count() < 3;
    let mut result = Vec::new();
    let mut listed = std::collections::HashSet::new();
    if search.is_empty() {
        for (actor, id) in &mr.reviewer_users {
            result.push(candidate(actor, *id, true));
            listed.insert(*id);
        }
    }
    for user in users {
        let Ok(raw) = model::decode_user(user) else {
            continue;
        };
        let (Some(id), Some(actor)) = (raw.id, model::to_actor(Some(&raw))) else {
            continue;
        };
        if mr
            .author
            .as_ref()
            .is_some_and(|author| author.login == actor.login)
            || listed.contains(&id)
        {
            continue;
        }
        if local
            && !actor.login.to_lowercase().contains(&needle)
            && !actor
                .name
                .as_ref()
                .is_some_and(|s| s.to_lowercase().contains(&needle))
        {
            continue;
        }
        result.push(candidate(&actor, id, mr.reviewer_ids.contains(&id)));
    }
    Ok(json!({"candidates": result, "truncated": users.len() >= 100}))
}

// JavaScript Number() accepts unsigned binary, octal and hexadecimal prefixes too.
fn reviewer_id(value: &str) -> Option<i64> {
    let value = value.trim();
    let number = match value.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => u64::from_str_radix(&value[2..], 16).ok().map(|v| v as f64),
        Some("0o") => u64::from_str_radix(&value[2..], 8).ok().map(|v| v as f64),
        Some("0b") => u64::from_str_radix(&value[2..], 2).ok().map(|v| v as f64),
        _ => value.parse::<f64>().ok(),
    }?;
    (number.is_finite()
        && number > 0.0
        && number <= 9_007_199_254_740_991.0
        && number.fract() == 0.0)
        .then_some(number as i64)
}

/// v1 `setReviewerRequest`.
pub(crate) async fn request_reviewers(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let mr = reads::merge_request(call).await?;
    let mut ids = Vec::new();
    for id in mr.reviewer_ids {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let requested = input
        .get("requested")
        .and_then(Value::as_bool)
        .ok_or(GlError::Decode)?;
    let reviewers = input
        .get("reviewers")
        .and_then(Value::as_array)
        .ok_or(GlError::Decode)?;
    for reviewer in reviewers {
        let Some(id) = reviewer
            .get("id")
            .and_then(Value::as_str)
            .and_then(reviewer_id)
        else {
            continue;
        };
        if requested {
            if !ids.contains(&id) {
                ids.push(id);
            }
        } else {
            ids.retain(|v| *v != id);
        }
    }
    call.api
        .mutate(
            ForgeMethod::Put,
            &reads::mr_path(call),
            Some(&json!({"reviewer_ids": ids})),
        )
        .await?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::reviewer_id;

    #[test]
    fn reviewer_ids_follow_javascript_number_rules() {
        assert_eq!(reviewer_id(" 2e1 "), Some(20));
        assert_eq!(reviewer_id("0x10"), Some(16));
        assert_eq!(reviewer_id("0b11"), Some(3));
        assert_eq!(reviewer_id("0o11"), Some(9));
        assert_eq!(reviewer_id("1.5"), None);
        assert_eq!(reviewer_id("9007199254740992"), None);
        assert_eq!(reviewer_id("+0x10"), None);
    }
}
