//! MCP `thread.list` input contract, including optional `clientRequestId` for read-only
//! reconciliation of earlier `thread.launch` / `thread.start` calls.

use super::*;

/// Detail level for `thread.list` items.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadListDetail {
    #[default]
    Summary,
    Full,
}

/// MCP `thread.list` input contract.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadListMcpInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_finished: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub all_projects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub all_hosts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub statuses: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub settled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snoozed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_subagents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<ThreadListDetail>,
    /// Optional idempotency key from an earlier `thread.launch` / `thread.start` / `task.create`
    /// call by this caller; filters read-only to the matching thread if it landed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_request_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_list_mcp_input_roundtrips_client_request_id_and_omits_when_absent() {
        let empty = ThreadListMcpInput::default();
        let encoded_empty = serde_json::to_value(&empty).unwrap();
        assert_eq!(encoded_empty, serde_json::json!({}));

        let input: ThreadListMcpInput = serde_json::from_value(serde_json::json!({
            "clientRequestId": "launch-req-42",
            "detail": "summary",
            "limit": 10
        }))
        .unwrap();
        assert_eq!(input.client_request_id.as_deref(), Some("launch-req-42"));
        assert_eq!(input.detail, Some(ThreadListDetail::Summary));
        assert_eq!(input.limit, Some(10));

        let roundtrip = serde_json::to_value(&input).unwrap();
        assert_eq!(roundtrip["clientRequestId"], "launch-req-42");

        // Unknown fields are rejected.
        assert!(
            serde_json::from_value::<ThreadListMcpInput>(serde_json::json!({
                "clientRequestId": "launch-req-42",
                "unknownField": true
            }))
            .is_err()
        );
    }
}
