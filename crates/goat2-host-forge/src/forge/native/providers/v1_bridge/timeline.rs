//! Complete paginated thread comments like `apps/forge-helper/src/drivers/pr-reads.ts:23-46`.

use std::collections::HashSet;

use serde_json::Value;

use super::{Call, Optional, V1Provider, V1Result};
use crate::forge::ForgeError;

/// `review-hunks.ts:7-26`: bound optional hunk metadata without dropping comments.
pub(crate) fn bound_review_hunks(activity: &mut Value) -> Result<(), ForgeError> {
    let Some(object) = activity.as_object_mut() else {
        return Ok(());
    };
    let mut budget = 128 * 1024usize;
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = object.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for thread in threads {
            let Some(comments) = thread.get_mut("comments").and_then(Value::as_array_mut) else {
                continue;
            };
            for comment in comments {
                let Some(comment) = comment.as_object_mut() else {
                    continue;
                };
                let Some(hunk) = comment.get("diffHunk").and_then(Value::as_str) else {
                    continue;
                };
                let size = if hunk.len() > 8192 {
                    None
                } else {
                    Some(
                        serde_json::to_string(hunk)
                            .map_err(|_| ForgeError::Transport)?
                            .len()
                            + 96,
                    )
                };
                if size.is_none_or(|size| size > budget) {
                    comment.remove("diffHunk");
                    comment.remove("originalStartLine");
                    comment.remove("originalLine");
                } else if let Some(size) = size {
                    budget -= size;
                }
            }
        }
    }
    Ok(())
}

/// Complete each review and overview thread, retaining the provider result's other fields.
pub(crate) async fn timeline<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: u32,
) -> V1Result<Value> {
    let mut activity = provider.activity(call, number).await?;
    let object = activity.as_object_mut().ok_or(ForgeError::Transport)?;
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = object.get_mut(key) else {
            if key == "reviewThreads" {
                return Err(ForgeError::Transport.into());
            }
            continue;
        };
        if key == "overviewThreads" && threads.is_null() {
            *threads = Value::Array(Vec::new());
        }
        let threads = threads.as_array_mut().ok_or(ForgeError::Transport)?;
        for thread in threads {
            complete(provider, call, number, thread).await?;
        }
    }
    Ok(activity)
}

/// `pr-reads.ts:47-55`: only a unique commit on the PR can scope a diff or contents read.
pub(crate) async fn scoped_commit<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: u32,
    commit: &str,
) -> V1Result<String> {
    if !(7..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ForgeError::NotFound.into());
    }
    let wanted = commit.to_ascii_lowercase();
    let activity = timeline(provider, call, number).await?;
    let commits = activity
        .get("commits")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    let mut matches = commits.iter().filter_map(|item| {
        item.get("oid")
            .and_then(Value::as_str)
            .filter(|oid| oid.to_ascii_lowercase().starts_with(&wanted))
    });
    let found = matches.next().ok_or(ForgeError::NotFound)?;
    if matches.next().is_some() {
        return Err(ForgeError::NotFound.into());
    }
    Ok(found.to_owned())
}

/// `pr-reads.ts:26-41`: bound cursors, deduplicate comments and enforce reported count.
async fn complete<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: u32,
    thread: &mut Value,
) -> V1Result<()> {
    let object = thread.as_object_mut().ok_or(ForgeError::Transport)?;
    let mut cursor = object
        .get("nextCommentsCursor")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if cursor.is_none() || !provider.supports(Optional::ReviewThreadComments) {
        return Ok(());
    }
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?
        .to_owned();
    let mut comments = object
        .get("comments")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?
        .clone();
    let mut hidden = 0u64;
    let mut seen = HashSet::new();
    while let Some(current) = cursor {
        if seen.len() >= 100 || !seen.insert(current.clone()) {
            return Err(ForgeError::PayloadTooLarge.into());
        }
        let page = provider
            .review_thread_comments(call, number, &id, &current)
            .await?;
        let items = page
            .get("comments")
            .and_then(Value::as_array)
            .ok_or(ForgeError::Transport)?;
        for item in items {
            let item_id = item.get("id").ok_or(ForgeError::Transport)?;
            if !comments.iter().any(|old| old.get("id") == Some(item_id)) {
                comments.push(item.clone());
            }
        }
        hidden = hidden
            .checked_add(page.get("hiddenCount").and_then(Value::as_u64).unwrap_or(0))
            .ok_or(ForgeError::Transport)?;
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if (comments.len() as u64).saturating_add(hidden)
        < object
            .get("commentCount")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    {
        return Err(ForgeError::Transport.into());
    }
    object.remove("nextCommentsCursor");
    object.insert("comments".into(), Value::Array(comments));
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::forge::credentials::CredentialIdentity;
    use crate::forge::native::providers::v1_bridge::{Clock, DiffInput, Failure, ProviderKind};
    use crate::secrets::SecretValue;
    use async_trait::async_trait;
    use serde_json::{Map, json};

    pub(crate) struct Fake {
        pub(crate) first: Value,
        pub(crate) page: Value,
    }
    #[async_trait]
    impl V1Provider for Fake {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Forgejo
        }
        fn capabilities(&self) -> Value {
            json!({"diff": true})
        }
        fn supports(&self, member: Optional) -> bool {
            matches!(
                member,
                Optional::ReviewThreadComments | Optional::DiffFileContents
            )
        }
        fn forge_error(&self, _: Failure, _: bool) -> ForgeError {
            ForgeError::Transport
        }
        fn admit(
            &self,
            _: &CredentialIdentity,
            _: &SecretValue,
            _: &str,
            _: Option<&str>,
        ) -> Result<String, ForgeError> {
            Err(ForgeError::Unavailable)
        }
        fn check_link(&self, _: &str, _: &str, _: u32, _: &str) -> Result<(), ForgeError> {
            Err(ForgeError::Unavailable)
        }
        async fn status(&self, _: &str, _: Option<&Call>) -> V1Result<Value> {
            Err(ForgeError::Unavailable.into())
        }
        async fn viewer(&self, _: &Call) -> V1Result<String> {
            Err(ForgeError::Unavailable.into())
        }
        async fn change_request(&self, _: &Call, _: u32) -> V1Result<Value> {
            Err(ForgeError::Unavailable.into())
        }
        async fn activity(&self, _: &Call, _: u32) -> V1Result<Value> {
            Ok(self.first.clone())
        }
        async fn review_thread_comments(
            &self,
            _: &Call,
            _: u32,
            _: &str,
            _: &str,
        ) -> V1Result<Value> {
            Ok(self.page.clone())
        }
        async fn viewer_permissions(&self, _: &Call, _: u32, _: bool) -> V1Result<Value> {
            Err(ForgeError::Unavailable.into())
        }
        async fn diff(&self, _: &Call, _: &DiffInput) -> V1Result<Value> {
            Ok(self.page.clone())
        }
        async fn diff_file_contents(
            &self,
            _: &Call,
            input: &super::super::ContentsInput,
        ) -> V1Result<Value> {
            Ok(json!({"oldPath": input.old_path, "newPath": input.new_path}))
        }
        async fn run_action(
            &self,
            _: &Call,
            _: u32,
            _: &Map<String, Value>,
        ) -> V1Result<Option<Value>> {
            Err(ForgeError::Unavailable.into())
        }
        async fn comment(&self, _: &Call, _: u32, _: &str) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
        async fn submit_review(&self, _: &Call, _: u32, _: &Map<String, Value>) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
        async fn reply_to_thread(&self, _: &Call, _: u32, _: &str, _: &str) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
        async fn set_thread_resolution(&self, _: &Call, _: u32, _: &str, _: bool) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
        async fn set_reaction(&self, _: &Call, _: u32, _: &Map<String, Value>) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
        async fn reviewer_candidates(&self, _: &Call, _: u32, _: Option<&str>) -> V1Result<Value> {
            Err(ForgeError::Unavailable.into())
        }
        async fn set_reviewer_request(
            &self,
            _: &Call,
            _: u32,
            _: &Map<String, Value>,
        ) -> V1Result<()> {
            Err(ForgeError::Unavailable.into())
        }
    }
    pub(crate) fn call() -> Call {
        Call {
            cwd: "/repo".into(),
            host: "example".into(),
            repository: "a/b".into(),
            origin: "https://example".into(),
            token: SecretValue::new("test"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        }
    }

    #[tokio::test]
    async fn completes_and_deduplicates_threads() {
        let provider = Fake {
            first: json!({"reviewThreads":[{"id":"t", "comments":[{"id":"1"}], "commentCount":2, "nextCommentsCursor":"next"}], "overviewThreads":null}),
            page: json!({"comments":[{"id":"1"}, {"id":"2"}], "nextCursor":null}),
        };
        let result = timeline(&provider, &call(), 1).await.unwrap();
        assert_eq!(
            result["reviewThreads"][0]["comments"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            result["reviewThreads"][0]
                .get("nextCommentsCursor")
                .is_none()
        );
        assert_eq!(result["overviewThreads"], json!([]));
    }

    #[tokio::test]
    async fn rejects_looping_cursor_and_missing_comments() {
        let mut provider = Fake {
            first: json!({"reviewThreads":[{"id":"t", "comments":[], "commentCount":1, "nextCommentsCursor":"next"}]}),
            page: json!({"comments":[], "nextCursor":"next"}),
        };
        assert_eq!(
            timeline(&provider, &call(), 1).await,
            Err(ForgeError::PayloadTooLarge.into())
        );
        provider.page["nextCursor"] = Value::Null;
        assert_eq!(
            timeline(&provider, &call(), 1).await,
            Err(ForgeError::Transport.into())
        );
    }

    #[tokio::test]
    async fn scoped_commit_requires_a_unique_listed_prefix() {
        let mut provider = Fake {
            first: json!({"reviewThreads":[], "commits":[{"oid":"abcdef0123456789"}]}),
            page: json!({}),
        };
        assert_eq!(
            scoped_commit(&provider, &call(), 1, "ABCDEF0")
                .await
                .unwrap(),
            "abcdef0123456789"
        );
        assert_eq!(
            scoped_commit(&provider, &call(), 1, "bad").await,
            Err(ForgeError::NotFound.into())
        );
        provider.first["commits"] = json!([{"oid":"abcdef0123456789"}, {"oid":"abcdef0999999999"}]);
        assert_eq!(
            scoped_commit(&provider, &call(), 1, "abcdef0").await,
            Err(ForgeError::NotFound.into())
        );
    }

    #[test]
    fn bound_hunks_keeps_comments_and_malformed_hunks() {
        let mut activity = json!({"reviewThreads":[{"comments":[
            {"id":"1", "diffHunk":"x".repeat(8193), "originalLine":3, "originalStartLine":2},
            {"id":"2", "diffHunk":42}, {"id":"3", "diffHunk":"short"}
        ]}]});
        bound_review_hunks(&mut activity).unwrap();
        let comments = activity["reviewThreads"][0]["comments"].as_array().unwrap();
        assert_eq!(comments.len(), 3);
        assert!(comments[0].get("diffHunk").is_none());
        assert!(comments[0].get("originalLine").is_none());
        assert_eq!(comments[1]["diffHunk"], 42);
        assert_eq!(comments[2]["diffHunk"], "short");
    }
}
