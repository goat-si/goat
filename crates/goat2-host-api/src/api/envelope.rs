//! The v1 agent-surface result envelope (`packages/contracts/src/agentSurface/envelope.ts`),
//! reduced to the three shapes: `ok` + value, `error` + code/reason/retryable, `needs_human`.

use goat2_contracts::ControlPlanReview;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// v1 `AgentSurfaceErrorCode` (from goat2-contracts).
pub use goat2_contracts::AgentSurfaceErrorCode as ErrorCode;

/// v1 `AgentSurfaceError`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceError {
    pub code: ErrorCode,
    /// The domain's own reason, such as `child_budget` or `no_active_run`.
    pub reason: String,
    pub message: String,
    /// True only when repeating the call cannot duplicate an effect.
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl SurfaceError {
    pub fn new(
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            code,
            reason: reason.into(),
            message: message.into(),
            retryable,
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

/// Paging metadata keys preserved across outbound MCP truncation.
pub const PAGING_METADATA_KEYS: &[&str] = &[
    "nextCursor",
    "nextTextOffset",
    "nextOffset",
    "nextBefore",
    "afterSequence",
    "cursor",
    "total",
    "returned",
    "hasMore",
    "truncatedByBudget",
    "eof",
    "surfaceVersion",
];

/// Extract non-null paging metadata keys from a JSON object payload.
pub fn extract_paging_metadata(value: &Value) -> Option<serde_json::Map<String, Value>> {
    let obj = value.as_object()?;
    let mut out = serde_json::Map::new();
    for &key in PAGING_METADATA_KEYS {
        if let Some(v) = obj.get(key)
            && !v.is_null()
        {
            out.insert(key.to_owned(), v.clone());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// v1 `AgentSurfaceHandoff`: what a person has to finish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub handoff_id: String,
    /// What the person decides on, flattened into the handoff on the wire.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Box<HandoffApproval>>,
    pub kind: String,
    pub title: String,
    pub state: String,
    pub expires_at: Option<String>,
    pub target_path: String,
}

/// What a person decides on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum HandoffApproval {
    /// The durable request and digest of a message that waits for approval.
    Message {
        request_id: String,
        approval_digest: String,
    },
    /// A `control.run` plan with steps a person has to make. No request is open for it.
    ControlPlan { control_plan: ControlPlanReview },
}

impl HandoffApproval {
    /// The approval field of a handoff for a message.
    pub fn message(request_id: impl Into<String>, approval_digest: String) -> Option<Box<Self>> {
        Some(Box::new(Self::Message {
            request_id: request_id.into(),
            approval_digest,
        }))
    }
}

impl Handoff {
    /// True when no request is open for this handoff, so nothing will ever answer it.
    pub fn has_no_request(&self) -> bool {
        matches!(
            self.approval.as_deref(),
            Some(HandoffApproval::ControlPlan { .. })
        )
    }
}

/// v1 `AgentSurfaceNextCall`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextCall {
    pub after: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

/// The blocked tool call where a `goat_run` code cell paused for human approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellAbortBlockedCall {
    pub step_index: u32,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_summary: Option<String>,
}

/// Compact summary attached to `SurfaceResult::NeedsHuman` when a `goat_run` cell aborts on
/// approval so the caller can resume deterministically via `lineageId` within ACP's 8 KiB budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellAbortSummary {
    pub journal_id: String,
    pub lineage_id: String,
    pub completed_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_keys: Vec<String>,
    pub blocked_call: CellAbortBlockedCall,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub possibly_landed_call_ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated: Vec<String>,
}

/// v1 `AgentSurfaceResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SurfaceResult {
    Ok {
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
        /// Screenshots for the live tool result (screen_run). Never serialized, so they never
        /// reach a log, a stored line or a JSON reply; only the MCP edge turns them into image
        /// content.
        #[serde(skip)]
        images: Vec<crate::screen::app_port::AppImage>,
    },
    Error {
        error: SurfaceError,
    },
    /// Not a failure: retrying would start a second human flow.
    NeedsHuman {
        handoff: Handoff,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<NextCall>,
        #[serde(rename = "cellAbort", default, skip_serializing_if = "Option::is_none")]
        cell_abort: Option<Box<CellAbortSummary>>,
    },
}

impl SurfaceResult {
    pub fn ok(value: impl Serialize) -> Self {
        Self::Ok {
            value: serde_json::to_value(value).unwrap_or(Value::Null),
            meta: None,
            images: Vec::new(),
        }
    }

    pub fn ok_with_meta(value: impl Serialize, meta: impl Serialize) -> Self {
        Self::Ok {
            value: serde_json::to_value(value).unwrap_or(Value::Null),
            meta: Some(serde_json::to_value(meta).unwrap_or(Value::Null)),
            images: Vec::new(),
        }
    }

    pub fn needs_human(handoff: Handoff, next: Option<NextCall>) -> Self {
        Self::NeedsHuman {
            handoff,
            next,
            cell_abort: None,
        }
    }

    pub fn err(
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self::Error {
            error: SurfaceError::new(code, reason, message, retryable),
        }
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok { .. })
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }

    pub fn is_needs_human(&self) -> bool {
        matches!(self, Self::NeedsHuman { .. })
    }

    pub fn has_cell_abort(&self) -> bool {
        matches!(
            self,
            Self::NeedsHuman {
                cell_abort: Some(_),
                ..
            }
        )
    }

    pub fn error(&self) -> Option<&SurfaceError> {
        match self {
            Self::Error { error } => Some(error),
            _ => None,
        }
    }

    pub fn paging_metadata(&self) -> Option<serde_json::Map<String, Value>> {
        let Self::Ok { value, .. } = self else {
            return None;
        };
        extract_paging_metadata(value)
    }
}

impl From<SurfaceError> for SurfaceResult {
    fn from(error: SurfaceError) -> Self {
        Self::Error { error }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cell_abort_notification_truncation_is_optional_and_round_trips() {
        let mut summary = CellAbortSummary {
            journal_id: "journal".into(),
            lineage_id: "lineage".into(),
            completed_count: 0,
            recent_keys: Vec::new(),
            blocked_call: CellAbortBlockedCall {
                step_index: 0,
                path: "thread.start".into(),
                line: None,
                args_summary: None,
            },
            possibly_landed_call_ids: Vec::new(),
            truncated: Vec::new(),
        };
        let old_wire = serde_json::to_value(&summary).unwrap();
        assert!(old_wire.get("truncated").is_none());
        assert_eq!(
            serde_json::from_value::<CellAbortSummary>(old_wire).unwrap(),
            summary
        );
        summary.truncated.push("notifications".into());
        let wire = serde_json::to_value(&summary).unwrap();
        assert_eq!(wire["truncated"], json!(["notifications"]));
        assert_eq!(
            serde_json::from_value::<CellAbortSummary>(wire).unwrap(),
            summary
        );
    }

    #[test]
    fn surface_error_with_details_attaches_details() {
        let err = SurfaceError::new(ErrorCode::NotFound, "unknown_path", "missing", false)
            .with_details(json!({"nearest": ["thread.send"]}));
        assert_eq!(err.details, Some(json!({"nearest": ["thread.send"]})));
        let res: SurfaceResult = err.into();
        assert!(res.is_error());
        assert!(!res.is_ok());
        assert!(!res.is_needs_human());
        assert_eq!(res.error().unwrap().reason, "unknown_path");
    }

    #[test]
    fn surface_result_constructors_and_predicates_work() {
        let ok = SurfaceResult::ok_with_meta(
            json!({
                "items": [1, 2],
                "nextCursor": "cur-1",
                "total": 10,
                "returned": 2,
                "hasMore": true,
                "cursor": null
            }),
            json!({"operation": {"kind": "task"}}),
        );
        assert!(ok.is_ok());
        assert!(!ok.is_error());
        assert!(!ok.is_needs_human());
        assert!(ok.error().is_none());
        let paging = ok.paging_metadata().expect("paging metadata present");
        assert_eq!(paging.get("nextCursor"), Some(&json!("cur-1")));
        assert_eq!(paging.get("total"), Some(&json!(10)));
        assert_eq!(paging.get("returned"), Some(&json!(2)));
        assert_eq!(paging.get("hasMore"), Some(&json!(true)));
        assert!(!paging.contains_key("cursor"));

        let serialized = serde_json::to_value(&ok).unwrap();
        assert_eq!(serialized["status"], "ok");
        assert_eq!(serialized["meta"]["operation"]["kind"], "task");

        let handoff = Handoff {
            handoff_id: "h1".into(),
            approval: None,
            kind: "approval".into(),
            title: "Approve action".into(),
            state: "open".into(),
            expires_at: None,
            target_path: "thread.launch".into(),
        };
        let next = NextCall {
            after: "approval".into(),
            path: "thread.launch".into(),
            args: Some(json!({"title": "t"})),
        };
        let nh = SurfaceResult::needs_human(handoff, Some(next));
        assert!(nh.is_needs_human());
        assert!(!nh.is_ok());
        assert!(!nh.is_error());
        assert!(nh.error().is_none());
        assert!(nh.paging_metadata().is_none());
        let nh_json = serde_json::to_value(&nh).unwrap();
        assert_eq!(nh_json["status"], "needs_human");
        assert_eq!(nh_json["handoff"]["handoffId"], "h1");
        assert!(nh_json["handoff"].get("requestId").is_none());
        assert!(nh_json["handoff"].get("approvalDigest").is_none());
        let decoded: SurfaceResult = serde_json::from_value(nh_json.clone()).unwrap();
        assert_eq!(decoded, nh);
        let approval = Handoff {
            handoff_id: "escalation-id".into(),
            approval: HandoffApproval::message("escalation-id", "digest".into()),
            kind: "approval".into(),
            title: "Approve message".into(),
            state: "pending".into(),
            expires_at: None,
            target_path: "thread.send".into(),
        };
        let approval_json = serde_json::to_value(&approval).unwrap();
        assert_eq!(approval_json["requestId"], "escalation-id");
        assert_eq!(approval_json["approvalDigest"], "digest");
        assert_eq!(
            serde_json::from_value::<Handoff>(approval_json).unwrap(),
            approval
        );
        assert_eq!(nh_json["next"]["path"], "thread.launch");
        assert!(!approval.has_no_request());

        // A plan review travels in the same place and reads back as itself.
        let plan: goat2_contracts::ActionPlan = serde_json::from_value(json!({
            "schema": 1, "maxParallel": 1,
            "steps": [{"id": "a", "action": {"type": "update_setting", "key": "finalConfirm", "value": false}}],
        }))
        .unwrap();
        let review = ControlPlanReview {
            plan_hash: plan.plan_hash_hex(),
            highest_risk: plan.highest_risk(),
            needs_human: true,
            plan,
            batches: vec![vec!["a".into()]],
            steps: Vec::new(),
            skipped: Vec::new(),
        };
        let handoff = Handoff {
            approval: Some(Box::new(HandoffApproval::ControlPlan {
                control_plan: review,
            })),
            ..approval
        };
        assert!(handoff.has_no_request());
        let wire = serde_json::to_value(&handoff).unwrap();
        assert_eq!(wire["controlPlan"]["highestRisk"], "R2Sensitive");
        assert!(wire.get("requestId").is_none());
        assert_eq!(serde_json::from_value::<Handoff>(wire).unwrap(), handoff);
    }
}
