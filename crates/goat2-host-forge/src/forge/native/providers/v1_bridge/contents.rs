//! Path-scoped file contents (`apps/forge-helper/src/drivers/pr-reads.ts:62-74`).

use std::collections::HashSet;

use serde_json::Value;

use super::{Call, ContentsInput, DiffInput, Optional, V1Provider, V1Result, diff_paths, timeline};
use crate::forge::ForgeError;

/// Locate the exact old/new path pair in this pull request before fetching its contents.
pub(crate) async fn contents<P: V1Provider>(
    provider: &P,
    call: &Call,
    input: &ContentsInput,
) -> V1Result<Value> {
    if provider.capabilities().get("diff") != Some(&Value::Bool(true))
        || !provider.supports(Optional::DiffFileContents)
    {
        return Err(ForgeError::Unavailable.into());
    }
    let mut input = input.clone();
    if let Some(commit) = &input.commit {
        input.commit = Some(timeline::scoped_commit(provider, call, input.number, commit).await?);
    }
    let mut cursor: Option<String> = None;
    let mut seen = HashSet::new();
    loop {
        if let Some(current) = &cursor {
            if seen.len() >= 100 || !seen.insert(current.clone()) {
                return Err(ForgeError::PayloadTooLarge.into());
            }
        }
        let (matched, next) = if provider.supports(Optional::DiffFilePaths) {
            let page = provider
                .diff_file_paths(
                    call,
                    input.number,
                    cursor.as_deref(),
                    input.commit.as_deref(),
                )
                .await?;
            let files = page
                .get("files")
                .and_then(Value::as_array)
                .ok_or(ForgeError::Transport)?;
            let matched = files.iter().any(|file| {
                file.get("oldPath").and_then(Value::as_str) == Some(input.old_path.as_str())
                    && file.get("newPath").and_then(Value::as_str) == Some(input.new_path.as_str())
            });
            (
                matched,
                page.get("nextCursor")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
        } else {
            let page = provider
                .diff(
                    call,
                    &DiffInput {
                        number: input.number,
                        cursor: cursor.clone(),
                        commit: input.commit.clone(),
                        ..DiffInput::default()
                    },
                )
                .await?;
            let patch = page
                .get("patch")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?;
            let matched = diff_paths::parse_diff_file_paths(patch)
                .into_iter()
                .any(|(old, new)| {
                    let old_path = old.as_deref().or(new.as_deref()).unwrap_or("");
                    let new_path = new.as_deref().or(old.as_deref()).unwrap_or("");
                    old_path == input.old_path && new_path == input.new_path
                });
            (
                matched,
                page.get("nextCursor")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
        };
        if matched {
            return provider.diff_file_contents(call, &input).await;
        }
        cursor = Some(next.ok_or(ForgeError::NotFound)?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::timeline::tests::{Fake, call};
    use serde_json::json;

    fn input(old: &str, new: &str) -> ContentsInput {
        ContentsInput {
            number: 1,
            commit: None,
            change_type: "change".into(),
            old_path: old.into(),
            new_path: new.into(),
        }
    }

    #[tokio::test]
    async fn patch_fallback_requires_the_exact_pair() {
        let provider = Fake {
            first: json!({}),
            page: json!({"patch":"diff --git a/old b/new\nrename from old\nrename to new\n", "nextCursor":null}),
        };
        assert_eq!(
            contents(&provider, &call(), &input("old", "new"))
                .await
                .unwrap(),
            json!({"oldPath":"old", "newPath":"new"})
        );
        assert_eq!(
            contents(&provider, &call(), &input("other", "new")).await,
            Err(ForgeError::NotFound.into())
        );
    }

    #[tokio::test]
    async fn refuses_repeated_pagination_cursor() {
        let provider = Fake {
            first: json!({}),
            page: json!({"patch":"", "nextCursor":"repeat"}),
        };
        assert_eq!(
            contents(&provider, &call(), &input("a", "b")).await,
            Err(ForgeError::PayloadTooLarge.into())
        );
    }
}
