use super::super::super::{
    api,
    transport::{Ctx, Rest},
};
use crate::forge::{ForgeError, native::http::ForgeMethod};
use serde_json::{Map, Value, json};

#[path = "actions_v1_stack_rebase.rs"]
mod rebase;
#[cfg(test)]
#[path = "actions_v1_stack_tests.rs"]
mod tests;

pub(super) async fn run(
    cx: &Ctx,
    params: &Value,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if action == "update-branch" {
        return rebase::run(cx, params, input).await;
    }
    if action != "merge" {
        return Err(ForgeError::Unavailable);
    }
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .and_then(api::repo_route)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let reply = cx
        .rest(Rest::get(
            "runGitHubStackAction",
            format!("{repo}/stacks?pull_request={number}"),
        ))
        .await
        .map_err(|_| ForgeError::Transport)?;
    let body = reply.json().ok_or(ForgeError::Transport)?;
    let stack = body
        .as_array()
        .and_then(|a| a.first())
        .ok_or(ForgeError::Transport)?;
    if stack.get("number") != input.get("stackNumber")
        || stack.get("url").and_then(Value::as_str).is_none()
        || stack.get("base").is_none()
    {
        return Err(ForgeError::Transport);
    }
    let layers = stack
        .get("pull_requests")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    let index = layers
        .iter()
        .position(|p| p.get("number").and_then(Value::as_u64) == Some(number))
        .ok_or(ForgeError::Transport)?;
    let target = &layers[index];
    if target
        .get("state")
        .and_then(Value::as_str)
        .is_none_or(|s| !s.eq_ignore_ascii_case("open"))
    {
        return Err(ForgeError::Transport);
    }
    let open: Vec<_> = layers[..=index]
        .iter()
        .filter(|p| {
            p.get("merged_at").and_then(Value::as_str).is_none()
                && p.get("state").and_then(Value::as_str) != Some("merged")
        })
        .collect();
    let expected = input
        .get("expectedStackHeads")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    if open.is_empty()
        || open.len() != expected.len()
        || open.iter().any(|p| {
            let n = p.get("number").and_then(Value::as_u64);
            let sha = p.pointer("/head/sha").and_then(Value::as_str);
            n.is_none()
                || sha.is_none()
                || p.pointer("/head/ref").and_then(Value::as_str).is_none()
                || p.get("draft").and_then(Value::as_bool) == Some(true)
                || p.get("state")
                    .and_then(Value::as_str)
                    .is_none_or(|s| !s.eq_ignore_ascii_case("open"))
                || expected
                    .iter()
                    .filter(|e| {
                        e.get("number").and_then(Value::as_u64) == n
                            && e.get("headSha").and_then(Value::as_str) == sha
                    })
                    .count()
                    != 1
        })
    {
        return Err(ForgeError::Transport);
    }
    let sha = target
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let result = cx.rest(Rest::new("runGitHubStackAction", ForgeMethod::Put, format!("{repo}/pulls/{number}/merge-async")).body(json!({"merge_method":input.get("mergeMethod").and_then(Value::as_str).unwrap_or("merge"),"merge_action":"default","sha":sha}))).await.map_err(|_| ForgeError::Transport)?;
    let mut value = result.json().ok_or(ForgeError::Transport)?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    let mut attempt = 0u32;
    loop {
        if !value.get("details").is_some_and(Value::is_object) {
            return Err(ForgeError::Transport);
        }
        match value.get("status").and_then(Value::as_str) {
            Some("merged" | "enqueued") => return Ok(json!({})),
            Some("pending") if tokio::time::Instant::now() < deadline => {
                let uuid = value
                    .pointer("/details/uuid")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or(ForgeError::Transport)?;
                let uuid: String = url::form_urlencoded::byte_serialize(uuid.as_bytes()).collect();
                let delay =
                    std::time::Duration::from_millis((1000u64 << attempt.min(4)).min(10000));
                attempt = attempt.saturating_add(1);
                tokio::time::sleep(delay).await;
                let reply = cx
                    .rest(Rest::get(
                        "runGitHubStackAction",
                        format!("{repo}/pulls/{number}/merge-async/{uuid}"),
                    ))
                    .await
                    .map_err(|_| ForgeError::Transport)?;
                value = reply.json().ok_or(ForgeError::Transport)?;
            }
            _ => return Err(ForgeError::Transport),
        }
    }
}
