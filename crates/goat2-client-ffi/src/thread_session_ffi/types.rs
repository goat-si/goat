//! Flat UniFFI records, enums, errors, and wake listener for `thread_session_ffi`.

use goat2_client_core::activity::{
    ActivityBucket, ActivityChange, ActivityChangeBatch, ActivityError, ActivityFilter,
    ActivityItem, ActivityItemInput, ActivityItemKey, ActivityItemKind, ActivitySummary,
    ActivityTab, ActivityTabBadges, NeedsYouReason, SnoozeRecord,
};
use goat2_client_core::contracts::CoreContractError;

use crate::listener::ListenerError;

/// Error surface exported across UniFFI for [`crate::thread_session_ffi::ThreadSessionHandle`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiActivityError {
    #[error("thread session `{thread_id}` is not open")]
    SessionNotOpen { thread_id: String },
    #[error("invalid activity payload: {reason}")]
    InvalidPayload { reason: String },
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("{entity} `{id}` was not found")]
    NotFound { entity: String, id: String },
    #[error("state conflict: {reason}")]
    Conflict { reason: String },
    #[error("capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error("activity engine lock poisoned")]
    Poisoned,
    #[error("internal activity error: {reason}")]
    Internal { reason: String },
}

impl From<ActivityError> for FfiActivityError {
    fn from(err: ActivityError) -> Self {
        match err {
            ActivityError::SessionNotOpen { thread_id } => Self::SessionNotOpen { thread_id },
            ActivityError::InvalidPayload { reason } => Self::InvalidPayload { reason },
            ActivityError::Contract(contract) => match contract {
                CoreContractError::InvalidInput { field, reason } => {
                    Self::InvalidInput { field, reason }
                }
                CoreContractError::NotFound { entity, id } => Self::NotFound { entity, id },
                CoreContractError::Conflict { reason } => Self::Conflict { reason },
                CoreContractError::CapacityExceeded { resource, limit } => {
                    Self::CapacityExceeded { resource, limit }
                }
                other => Self::Internal {
                    reason: other.to_string(),
                },
            },
        }
    }
}

/// One-shot wake signal emitted to Swift/Kotlin when activity changes are queued for pull-drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityWakeSignal {
    pub revision: u64,
    pub pending_changes: u64,
}

/// Foreign wake listener implemented by Swift/Kotlin to schedule serial `drain_activity_changes`.
#[uniffi::export(foreign)]
pub trait ActivityWakeListener: Send + Sync {
    fn on_activity_wake(&self, signal: FfiActivityWakeSignal) -> Result<(), ListenerError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActivityBucket {
    NeedsYou,
    Running,
    UnreadDone,
    Snoozed,
    Settled,
}

impl From<ActivityBucket> for FfiActivityBucket {
    fn from(value: ActivityBucket) -> Self {
        match value {
            ActivityBucket::NeedsYou => Self::NeedsYou,
            ActivityBucket::Running => Self::Running,
            ActivityBucket::UnreadDone => Self::UnreadDone,
            ActivityBucket::Snoozed => Self::Snoozed,
            ActivityBucket::Settled => Self::Settled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNeedsYouReason {
    PendingApproval,
    PendingUserInput,
    PendingSubagentRequest,
    PendingGuestMessage,
    ActionableProposedPlan,
    RunFailed,
    RuntimeError,
}

impl From<NeedsYouReason> for FfiNeedsYouReason {
    fn from(value: NeedsYouReason) -> Self {
        match value {
            NeedsYouReason::PendingApproval => Self::PendingApproval,
            NeedsYouReason::PendingUserInput => Self::PendingUserInput,
            NeedsYouReason::PendingSubagentRequest => Self::PendingSubagentRequest,
            NeedsYouReason::PendingGuestMessage => Self::PendingGuestMessage,
            NeedsYouReason::ActionableProposedPlan => Self::ActionableProposedPlan,
            NeedsYouReason::RunFailed => Self::RunFailed,
            NeedsYouReason::RuntimeError => Self::RuntimeError,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActivityItemKind {
    Thread,
    BotTask,
    Approval,
    Decision,
}

impl From<ActivityItemKind> for FfiActivityItemKind {
    fn from(value: ActivityItemKind) -> Self {
        match value {
            ActivityItemKind::Thread => Self::Thread,
            ActivityItemKind::BotTask => Self::BotTask,
            ActivityItemKind::Approval => Self::Approval,
            ActivityItemKind::Decision => Self::Decision,
        }
    }
}

impl From<FfiActivityItemKind> for ActivityItemKind {
    fn from(value: FfiActivityItemKind) -> Self {
        match value {
            FfiActivityItemKind::Thread => Self::Thread,
            FfiActivityItemKind::BotTask => Self::BotTask,
            FfiActivityItemKind::Approval => Self::Approval,
            FfiActivityItemKind::Decision => Self::Decision,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActivityTab {
    All,
    Threads,
    Bots,
    Approvals,
}

impl From<ActivityTab> for FfiActivityTab {
    fn from(value: ActivityTab) -> Self {
        match value {
            ActivityTab::All => Self::All,
            ActivityTab::Threads => Self::Threads,
            ActivityTab::Bots => Self::Bots,
            ActivityTab::Approvals => Self::Approvals,
        }
    }
}

impl From<FfiActivityTab> for ActivityTab {
    fn from(value: FfiActivityTab) -> Self {
        match value {
            FfiActivityTab::All => Self::All,
            FfiActivityTab::Threads => Self::Threads,
            FfiActivityTab::Bots => Self::Bots,
            FfiActivityTab::Approvals => Self::Approvals,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityItemKey {
    pub environment_id: String,
    pub item_id: String,
}

impl From<ActivityItemKey> for FfiActivityItemKey {
    fn from(value: ActivityItemKey) -> Self {
        Self {
            environment_id: value.environment_id,
            item_id: value.item_id,
        }
    }
}

impl From<FfiActivityItemKey> for ActivityItemKey {
    fn from(value: FfiActivityItemKey) -> Self {
        Self {
            environment_id: value.environment_id,
            item_id: value.item_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityItemInput {
    pub key: FfiActivityItemKey,
    pub kind: FfiActivityItemKind,
    pub tab: FfiActivityTab,
    pub title: String,
    pub owned_by_current_user: bool,
    pub has_pending_approvals: bool,
    pub has_pending_user_input: bool,
    pub pending_user_input_at_ms: Option<u64>,
    pub has_pending_subagent_request: bool,
    pub pending_guest_message_count: u32,
    pub has_actionable_proposed_plan: bool,
    pub is_running: bool,
    pub is_failed: bool,
    pub failed_at_ms: Option<u64>,
    pub has_runtime_error: bool,
    pub is_settled: bool,
    pub is_archived: bool,
    pub is_pinned: bool,
    pub snoozed_at_ms: Option<u64>,
    pub snoozed_until_ms: Option<u64>,
    pub last_activity_at_ms: u64,
    pub last_read_at_ms: Option<u64>,
}

impl From<FfiActivityItemInput> for ActivityItemInput {
    fn from(v: FfiActivityItemInput) -> Self {
        Self {
            key: v.key.into(),
            kind: v.kind.into(),
            tab: v.tab.into(),
            title: v.title,
            owned_by_current_user: v.owned_by_current_user,
            has_pending_approvals: v.has_pending_approvals,
            has_pending_user_input: v.has_pending_user_input,
            pending_user_input_at_ms: v.pending_user_input_at_ms,
            has_pending_subagent_request: v.has_pending_subagent_request,
            pending_guest_message_count: v.pending_guest_message_count,
            has_actionable_proposed_plan: v.has_actionable_proposed_plan,
            is_running: v.is_running,
            is_failed: v.is_failed,
            failed_at_ms: v.failed_at_ms,
            has_runtime_error: v.has_runtime_error,
            is_settled: v.is_settled,
            is_archived: v.is_archived,
            is_pinned: v.is_pinned,
            snoozed_at_ms: v.snoozed_at_ms,
            snoozed_until_ms: v.snoozed_until_ms,
            last_activity_at_ms: v.last_activity_at_ms,
            last_read_at_ms: v.last_read_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSnoozeRecord {
    pub snoozed_at_ms: Option<u64>,
    pub snoozed_until_ms: u64,
    pub previous_bucket: FfiActivityBucket,
    pub previous_last_read_at_ms: Option<u64>,
    pub previous_is_settled: bool,
}

impl From<SnoozeRecord> for FfiSnoozeRecord {
    fn from(v: SnoozeRecord) -> Self {
        Self {
            snoozed_at_ms: v.snoozed_at_ms,
            snoozed_until_ms: v.snoozed_until_ms,
            previous_bucket: v.previous_bucket.into(),
            previous_last_read_at_ms: v.previous_last_read_at_ms,
            previous_is_settled: v.previous_is_settled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityItem {
    pub key: FfiActivityItemKey,
    pub kind: FfiActivityItemKind,
    pub tab: FfiActivityTab,
    pub title: String,
    pub owned_by_current_user: bool,
    pub bucket: FfiActivityBucket,
    pub needs_you_reasons: Vec<FfiNeedsYouReason>,
    pub is_unread: bool,
    pub is_pinned: bool,
    pub is_archived: bool,
    pub last_activity_at_ms: u64,
    pub last_read_at_ms: Option<u64>,
    pub snooze: Option<FfiSnoozeRecord>,
    pub woke_early_reason: Option<FfiNeedsYouReason>,
}

impl From<ActivityItem> for FfiActivityItem {
    fn from(v: ActivityItem) -> Self {
        Self {
            key: v.key.into(),
            kind: v.kind.into(),
            tab: v.tab.into(),
            title: v.title,
            owned_by_current_user: v.owned_by_current_user,
            bucket: v.bucket.into(),
            needs_you_reasons: v.needs_you_reasons.into_iter().map(Into::into).collect(),
            is_unread: v.is_unread,
            is_pinned: v.is_pinned,
            is_archived: v.is_archived,
            last_activity_at_ms: v.last_activity_at_ms,
            last_read_at_ms: v.last_read_at_ms,
            snooze: v.snooze.map(Into::into),
            woke_early_reason: v.woke_early_reason.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityFilter {
    pub tab: FfiActivityTab,
    pub owned_agents_only: bool,
    pub include_snoozed: bool,
    pub include_settled: bool,
    pub include_archived: bool,
    pub environment_id: Option<String>,
}

impl From<FfiActivityFilter> for ActivityFilter {
    fn from(v: FfiActivityFilter) -> Self {
        Self {
            tab: v.tab.into(),
            owned_agents_only: v.owned_agents_only,
            include_snoozed: v.include_snoozed,
            include_settled: v.include_settled,
            include_archived: v.include_archived,
            environment_id: v.environment_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityTabBadges {
    pub tab: FfiActivityTab,
    pub needs_you_count: u32,
    pub running_count: u32,
    pub unread_done_count: u32,
    pub snoozed_count: u32,
    pub total_unread_count: u32,
}

impl From<ActivityTabBadges> for FfiActivityTabBadges {
    fn from(v: ActivityTabBadges) -> Self {
        Self {
            tab: v.tab.into(),
            needs_you_count: v.needs_you_count,
            running_count: v.running_count,
            unread_done_count: v.unread_done_count,
            snoozed_count: v.snoozed_count,
            total_unread_count: v.total_unread_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivitySummary {
    pub needs_you_count: u32,
    pub running_count: u32,
    pub unread_done_count: u32,
    pub snoozed_count: u32,
    pub total_unread_count: u32,
    pub by_tab: Vec<FfiActivityTabBadges>,
}

impl From<ActivitySummary> for FfiActivitySummary {
    fn from(v: ActivitySummary) -> Self {
        Self {
            needs_you_count: v.needs_you_count,
            running_count: v.running_count,
            unread_done_count: v.unread_done_count,
            snoozed_count: v.snoozed_count,
            total_unread_count: v.total_unread_count,
            by_tab: v.by_tab.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActivityChange {
    ItemUpserted {
        item: FfiActivityItem,
        rev: u64,
    },
    ItemRemoved {
        key: FfiActivityItemKey,
        rev: u64,
    },
    SummaryUpdated {
        summary: FfiActivitySummary,
        rev: u64,
    },
}

impl From<ActivityChange> for FfiActivityChange {
    fn from(v: ActivityChange) -> Self {
        match v {
            ActivityChange::ItemUpserted { item, rev } => Self::ItemUpserted {
                item: item.into(),
                rev,
            },
            ActivityChange::ItemRemoved { key, rev } => Self::ItemRemoved {
                key: key.into(),
                rev,
            },
            ActivityChange::SummaryUpdated { summary, rev } => Self::SummaryUpdated {
                summary: summary.into(),
                rev,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityChangeBatch {
    pub revision: u64,
    pub changes: Vec<FfiActivityChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

impl From<ActivityChangeBatch> for FfiActivityChangeBatch {
    fn from(v: ActivityChangeBatch) -> Self {
        Self {
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
            approx_bytes: v.approx_bytes,
        }
    }
}
