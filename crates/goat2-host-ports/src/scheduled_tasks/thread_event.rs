//! The `thread_event` schedule model (B-15): thread lifecycle event kinds and the optional payload
//! filter. The event payload is the safe_generic projection built by the scheduler (ids, kinds,
//! status, outcome, request kind, pull request number and state), never thread content.

use serde::{Deserialize, Serialize};

use super::{ScheduleError, StoredWebhookFilter, validate_mcp_event_payload_filter};

/// Maximum payload predicates of one thread event trigger.
pub const MAX_THREAD_EVENT_PAYLOAD_FILTERS: usize = 16;

/// Thread lifecycle event that fires a `thread_event` scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StoredThreadEventKind {
    #[serde(rename = "thread.completed")]
    ThreadCompleted,
    #[serde(rename = "thread.needs_input")]
    ThreadNeedsInput,
    #[serde(rename = "thread.failed")]
    ThreadFailed,
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    #[serde(rename = "pr.updated")]
    PrUpdated,
}

impl StoredThreadEventKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 5] = [
        Self::ThreadCompleted,
        Self::ThreadNeedsInput,
        Self::ThreadFailed,
        Self::ApprovalRequested,
        Self::PrUpdated,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThreadCompleted => "thread.completed",
            Self::ThreadNeedsInput => "thread.needs_input",
            Self::ThreadFailed => "thread.failed",
            Self::ApprovalRequested => "approval.requested",
            Self::PrUpdated => "pr.updated",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }
}

/// Optional narrowing of a thread event trigger: predicates over the safe_generic payload.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredThreadEventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Vec<StoredWebhookFilter>>,
}

impl StoredThreadEventFilter {
    /// Bound and check the predicates; `None` when nothing is left to narrow by.
    pub fn validate_and_normalize(self) -> Result<Option<Self>, ScheduleError> {
        let Some(list) = self.payload.filter(|list| !list.is_empty()) else {
            return Ok(None);
        };
        if list.len() > MAX_THREAD_EVENT_PAYLOAD_FILTERS {
            return Err(ScheduleError::InvalidRequest(format!(
                "schedule.filter.payload must contain at most {MAX_THREAD_EVENT_PAYLOAD_FILTERS} predicates"
            )));
        }
        for (index, filter) in list.iter().enumerate() {
            validate_mcp_event_payload_filter(index, filter)?;
        }
        Ok(Some(Self {
            payload: Some(list),
        }))
    }
}

impl From<goat2_contracts::ScheduledTaskThreadEventKind> for StoredThreadEventKind {
    fn from(value: goat2_contracts::ScheduledTaskThreadEventKind) -> Self {
        use goat2_contracts::ScheduledTaskThreadEventKind as K;
        match value {
            K::ThreadCompleted => Self::ThreadCompleted,
            K::ThreadNeedsInput => Self::ThreadNeedsInput,
            K::ThreadFailed => Self::ThreadFailed,
            K::ApprovalRequested => Self::ApprovalRequested,
            K::PrUpdated => Self::PrUpdated,
        }
    }
}

impl From<StoredThreadEventKind> for goat2_contracts::ScheduledTaskThreadEventKind {
    fn from(value: StoredThreadEventKind) -> Self {
        use StoredThreadEventKind as K;
        match value {
            K::ThreadCompleted => Self::ThreadCompleted,
            K::ThreadNeedsInput => Self::ThreadNeedsInput,
            K::ThreadFailed => Self::ThreadFailed,
            K::ApprovalRequested => Self::ApprovalRequested,
            K::PrUpdated => Self::PrUpdated,
        }
    }
}
