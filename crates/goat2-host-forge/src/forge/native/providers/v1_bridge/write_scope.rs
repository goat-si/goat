//! Scope repository-wide comment and thread identifiers to the requested pull request.

use serde_json::{Map, Value};

use super::{Call, ProviderKind, V1Provider, V1Result};
use crate::forge::ForgeError;

/// `apps/forge-helper/src/drivers/provider-writes.ts:23-35`: check the provider's
/// activity before a mutation that accepts a repository-wide identifier.
pub(crate) async fn check_write_scope<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: u32,
    method: &str,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let global_thread =
        provider.kind() == ProviderKind::CursorOrigin && method == "pr.set_thread_resolution";
    let global_comment = matches!(
        provider.kind(),
        ProviderKind::Forgejo | ProviderKind::CursorOrigin
    ) && (method == "pr.update_comment"
        || (method == "pr.set_reaction" && input.contains_key("subjectId")));
    if !global_thread && !global_comment {
        return Ok(());
    }
    let key = if global_thread {
        "threadId"
    } else if method == "pr.update_comment" {
        "commentId"
    } else {
        "subjectId"
    };
    let id = input
        .get(key)
        .and_then(Value::as_str)
        .ok_or(ForgeError::BadRequest)?;
    let activity = provider.activity(call, number).await?;
    let threads = ["reviewThreads", "overviewThreads"]
        .into_iter()
        .filter_map(|name| activity.get(name).and_then(Value::as_array))
        .flatten();
    let belongs = if global_thread {
        threads
            .into_iter()
            .any(|thread| thread.get("id").and_then(Value::as_str) == Some(id))
    } else {
        let in_comments = |comments: &Vec<Value>| {
            comments
                .iter()
                .any(|comment| comment.get("id").and_then(Value::as_str) == Some(id))
        };
        activity
            .get("comments")
            .and_then(Value::as_array)
            .is_some_and(in_comments)
            || threads.into_iter().any(|thread| {
                thread
                    .get("comments")
                    .and_then(Value::as_array)
                    .is_some_and(in_comments)
            })
    };
    if !belongs {
        return Err(ForgeError::WritePrecondition.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::timeline::tests::{Fake, call};
    use serde_json::json;

    #[tokio::test]
    async fn scopes_global_comments_to_pull_request_activity() {
        let provider = Fake {
            first: json!({"comments":[{"id":"issue"}],"reviewThreads":[{"id":"thread","comments":[{"id":"review"}]}]}),
            page: json!({}),
        };
        for id in ["issue", "review"] {
            let input = json!({"commentId":id}).as_object().unwrap().clone();
            assert!(
                check_write_scope(&provider, &call(), 1, "pr.update_comment", &input)
                    .await
                    .is_ok()
            );
        }
        let input = json!({"commentId":"other"}).as_object().unwrap().clone();
        assert_eq!(
            check_write_scope(&provider, &call(), 1, "pr.update_comment", &input).await,
            Err(ForgeError::WritePrecondition.into())
        );
    }
}
