//! Award writes, ported from `gitLabAwards.ts` and `gitLabAwardEmoji.ts`.

use serde_json::{Value, json};

use super::Call;
use super::api::{GlError, encode_component, query};
use super::comments::encoded_id;
use super::model::Obj;
use super::reads::{mr_path, viewer_username};
use crate::forge::native::ForgeMethod;

/// v1 `makeGitLabAwards` `setReaction`.
pub(crate) async fn set_reaction(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let name = match input.get("content").and_then(Value::as_str) {
        Some("thumbs-up") => "thumbsup",
        Some("thumbs-down") => "thumbsdown",
        Some("laugh") => "laughing",
        Some("hooray") => "tada",
        Some("confused") => "confused",
        Some("heart") => "heart",
        Some("rocket") => "rocket",
        Some("eyes") => "eyes",
        _ => return Err(GlError::Decode),
    };
    let subject = match input.get("subjectId").and_then(Value::as_str) {
        Some(id) => format!(
            "{}/notes/{}/award_emoji",
            mr_path(call),
            encode_component(id)
        ),
        None => format!("{}/award_emoji", mr_path(call)),
    };
    if input
        .get("reacted")
        .and_then(Value::as_bool)
        .ok_or(GlError::Decode)?
    {
        if let Some(id) = input.get("subjectId").and_then(Value::as_str) {
            encoded_id(id)?;
        }
        let path = format!("{subject}?{}", query(&[("name", name)]));
        call.api.mutate(ForgeMethod::Post, &path, None).await?;
        return Ok(json!({}));
    }
    let viewer = viewer_username(call).await?;
    for page in 1..=100 {
        let page_string = page.to_string();
        let path = format!(
            "{subject}?{}",
            query(&[("per_page", "100"), ("page", &page_string)])
        );
        let value = call.api.get_json(&path).await?;
        let awards = value.as_array().ok_or(GlError::Decode)?;
        if awards.is_empty() {
            return Ok(json!({}));
        }
        for award in awards {
            let Some(object) = award.as_object() else {
                continue;
            };
            let Some(id) = object.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let award_name = match object.get("name") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.trim()),
                _ => continue,
            };
            let username = match object.get("user") {
                None | Some(Value::Null) => None,
                Some(Value::Object(user)) => match user.get("username") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.trim()),
                    _ => continue,
                },
                _ => continue,
            };
            if award_name.is_some_and(|s| s.to_lowercase() == name)
                && username == Some(viewer.as_str())
            {
                if id < 0 {
                    return Err(GlError::Decode);
                }
                if let Some(id) = input.get("subjectId").and_then(Value::as_str) {
                    encoded_id(id)?;
                }
                call.api
                    .mutate(ForgeMethod::Delete, &format!("{subject}/{id}"), None)
                    .await?;
                return Ok(json!({}));
            }
        }
    }
    Err(GlError::Decode)
}
