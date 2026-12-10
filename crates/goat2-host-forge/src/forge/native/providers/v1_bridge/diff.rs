//! Pull request diff admission and framing (`apps/forge-helper/src/drivers/pr-reads.ts:56-61`).

use serde_json::Value;

use super::{Call, DiffInput, V1Provider, V1Result, diff_frame, timeline};
use crate::forge::ForgeError;

/// Resolve a listed commit and split oversized pages at complete file boundaries.
pub(crate) async fn diff<P: V1Provider>(
    provider: &P,
    call: &Call,
    input: &DiffInput,
    frame_input: &Value,
) -> V1Result<Value> {
    // The helper parses resumes during request admission, including path-scoped diffs.
    let source = diff_frame::source_cursor(frame_input)?;
    let caps = provider.capabilities();
    if caps.get("diff") != Some(&Value::Bool(true))
        || (input.path.is_some() && caps.get("withheldFileDiff") != Some(&Value::Bool(true)))
    {
        return Err(ForgeError::Unavailable.into());
    }
    let mut upstream = input.clone();
    if let Some(commit) = &input.commit {
        upstream.commit =
            Some(timeline::scoped_commit(provider, call, input.number, commit).await?);
    }
    upstream.cursor = if input.path.is_some() { None } else { source };
    let result = provider.diff(call, &upstream).await?;
    Ok(diff_frame::frame_diff(frame_input, &result)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::timeline::tests::{Fake, call};
    use serde_json::json;

    #[tokio::test]
    async fn refuses_unavailable_path_diffs_and_frames_whole_files() {
        let provider = Fake {
            first: json!({}),
            page: json!({"patch":"diff --git a/x b/x\n+x\n", "nextCursor":null}),
        };
        let mut input = DiffInput {
            number: 1,
            path: Some("x".into()),
            ..DiffInput::default()
        };
        assert_eq!(
            diff(
                &provider,
                &call(),
                &input,
                &json!({"cursor":"goat2-diff-v1:bad"})
            )
            .await,
            Err(ForgeError::BadRequest.into())
        );
        assert_eq!(
            diff(&provider, &call(), &input, &json!({})).await,
            Err(ForgeError::Unavailable.into())
        );
        input.path = None;
        assert_eq!(
            diff(&provider, &call(), &input, &json!({})).await.unwrap(),
            provider.page
        );
    }
}
