#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pull_result_round_trips_v1_shape() {
        for value in [
            json!({"status":"pulled", "refName":"main", "upstreamRef":"origin/main"}),
            json!({"status":"skipped_up_to_date", "refName":"main", "upstreamRef":null}),
        ] {
            let result: GitPullResult = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(result).unwrap(), value);
        }
        assert!(
            serde_json::from_value::<GitPullResult>(json!({"status":"pulled", "refName":"main"}))
                .is_err()
        );
    }

    #[test]
    fn pull_request_round_trips_optional_thread() {
        for value in [
            json!({"cwd":"/repo"}),
            json!({"cwd":"/repo", "threadId":"t1"}),
        ] {
            let request: GitPullRequest = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), value);
        }
        assert!(
            serde_json::from_value::<GitPullRequest>(json!({"cwd":"/repo", "threadId":null}))
                .is_err()
        );
    }
}
// Git pull payloads, pending host wire integration.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// GOAT v1 `packages/contracts/src/git.ts:358-363` at 064e2b2814d.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitPullStatus {
    Pulled,
    SkippedUpToDate,
}

/// GOAT v1 `VcsPullResult`, `packages/contracts/src/git.ts:358-363` at 064e2b2814d.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitPullResult {
    pub status: GitPullStatus,
    pub ref_name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub upstream_ref: Option<String>,
}

/// Pull target, using the same cwd and optional thread id as `GitRunAction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitPullRequest {
    pub cwd: crate::ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadId")]
    pub thread_id: Option<crate::ThreadId>,
}
