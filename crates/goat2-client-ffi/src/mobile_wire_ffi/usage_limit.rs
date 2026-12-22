//! Usage limit recovery card UniFFI export.

use goat2_client_core::feed_projection::{
    ProjectedUsageLimitRecovery, project_usage_limit_recovery,
};
use serde_json::Value;

use super::FfiMobileWireError;

/// The usage limit card a thread shows now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireUsageLimitRecovery {
    /// The open request to dismiss; `None` when the host has nothing left to close.
    pub request_id: Option<String>,
    /// The run to retry.
    pub run_id: Option<String>,
    pub summary: String,
    pub reset_at: Option<String>,
    pub reset_unknown: bool,
    pub error_code: Option<String>,
    pub is_chatgpt_limit: bool,
    pub is_workspace_limit: bool,
    /// A reset time is known. Compare it with the clock before offering to resume then.
    pub can_schedule: bool,
    /// Only the ChatGPT plan guidance applies: offer no retry or dismiss.
    pub guidance_only: bool,
}

impl From<ProjectedUsageLimitRecovery> for FfiWireUsageLimitRecovery {
    fn from(v: ProjectedUsageLimitRecovery) -> Self {
        Self {
            request_id: v.request_id,
            run_id: v.run_id,
            summary: v.summary,
            reset_at: v.reset_at,
            reset_unknown: v.reset_unknown,
            error_code: v.error_code,
            is_chatgpt_limit: v.is_chatgpt_limit,
            is_workspace_limit: v.is_workspace_limit,
            can_schedule: v.can_schedule,
            guidance_only: v.guidance_only,
        }
    }
}

/// Projects the usage limit card from a JSON array of the thread's own log lines, in any order.
///
/// Pass the newest lines and leave out inherited history: an older page cannot know that a limit was
/// resolved later, and a fork must not show its parent's limit.
#[uniffi::export]
pub fn wire_project_usage_limit_recovery(
    lines_json: String,
) -> Result<Option<FfiWireUsageLimitRecovery>, FfiMobileWireError> {
    let lines: Vec<Value> =
        serde_json::from_str(&lines_json).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })?;
    let entries: Vec<_> = lines.iter().filter_map(Value::as_object).collect();
    Ok(project_usage_limit_recovery(&entries).map(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mobile_wire_usage_limit_card_and_errors() {
        let lines = json!([
            {"seq": 1, "type": "request.opened", "requestId": "usage_limit:1:r1", "kind": "usage_limit",
             "summary": "Limited", "errorCode": "chatgpt_usage_limit"},
            "not a line",
        ]);
        let card = wire_project_usage_limit_recovery(lines.to_string())
            .expect("valid JSON")
            .expect("card");
        assert_eq!(card.request_id.as_deref(), Some("usage_limit:1:r1"));
        assert_eq!(card.run_id.as_deref(), Some("r1"));
        assert!(card.is_chatgpt_limit && !card.can_schedule && !card.guidance_only);
        assert_eq!(wire_project_usage_limit_recovery("[]".into()), Ok(None));
        for bad in ["", "{}", "[1"] {
            assert!(matches!(
                wire_project_usage_limit_recovery(bad.into()),
                Err(FfiMobileWireError::InvalidJson { .. })
            ));
        }
    }
}
