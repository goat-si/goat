//! Owned, flat data types for GOAT 2 Priority Inbox & Activity projection.

use serde::{Deserialize, Serialize};

/// Priority bucket assigned to an activity item (ordered from highest to lowest urgency).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityBucket {
    /// Blocking attention item: approval, user input, subagent request, guest message, proposed plan, or failure.
    NeedsYou,
    /// Actively executing work with no blocking user request.
    Running,
    /// Completed work with unread activity since the user's last visit/read.
    UnreadDone,
    /// Temporarily hidden until a snooze deadline unless an early hand-raise occurs.
    Snoozed,
    /// Explicitly settled or read finished work.
    Settled,
}

/// Specific reason an item requires immediate human attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedsYouReason {
    PendingApproval,
    PendingUserInput,
    PendingSubagentRequest,
    PendingGuestMessage,
    ActionableProposedPlan,
    RunFailed,
    RuntimeError,
}

/// Logical category of an activity item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityItemKind {
    Thread,
    BotTask,
    Approval,
    Decision,
}

/// Activity inbox tab partition for filtering and badge counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityTab {
    All,
    Threads,
    Bots,
    Approvals,
}

impl ActivityTab {
    /// Concrete non-aggregate tabs reported in per-tab badge summaries.
    pub const CONCRETE_TABS: [ActivityTab; 3] = [
        ActivityTab::Threads,
        ActivityTab::Bots,
        ActivityTab::Approvals,
    ];
}

/// Stable composite key uniquely identifying an activity item across environments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItemKey {
    pub environment_id: String,
    pub item_id: String,
}

impl ActivityItemKey {
    pub fn new(environment_id: impl Into<String>, item_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            item_id: item_id.into(),
        }
    }
}

/// Input snapshot describing an activity item ingested from host projections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItemInput {
    pub key: ActivityItemKey,
    pub kind: ActivityItemKind,
    pub tab: ActivityTab,
    pub title: String,
    /// True when the agent/thread belongs to the signed-in user (`OwnedAgentsOnly` filter).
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

/// Recorded snooze metadata preserving exact reverse state for deterministic unsnooze.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeRecord {
    /// Known snooze start timestamp; `None` when an imported snooze omits `snoozedAt`.
    pub snoozed_at_ms: Option<u64>,
    pub snoozed_until_ms: u64,
    /// Bucket the item occupied immediately before snoozing, restored on manual unsnooze.
    pub previous_bucket: ActivityBucket,
    /// Preserved read timestamp prior to snooze so unsnooze restores exact read/unread state.
    pub previous_last_read_at_ms: Option<u64>,
    /// Preserved settled flag prior to snooze so unsnooze never loses prior triage state.
    pub previous_is_settled: bool,
}

/// Projected activity item returned to native list views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItem {
    pub key: ActivityItemKey,
    pub kind: ActivityItemKind,
    pub tab: ActivityTab,
    pub title: String,
    pub owned_by_current_user: bool,
    pub bucket: ActivityBucket,
    pub needs_you_reasons: Vec<NeedsYouReason>,
    pub is_unread: bool,
    pub is_pinned: bool,
    pub is_archived: bool,
    pub last_activity_at_ms: u64,
    pub last_read_at_ms: Option<u64>,
    pub snooze: Option<SnoozeRecord>,
    pub woke_early_reason: Option<NeedsYouReason>,
}

/// Query filter for listing activity items or applying bulk read mutations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityFilter {
    pub tab: ActivityTab,
    pub owned_agents_only: bool,
    pub include_snoozed: bool,
    pub include_settled: bool,
    pub include_archived: bool,
    pub environment_id: Option<String>,
}

impl Default for ActivityFilter {
    fn default() -> Self {
        Self {
            tab: ActivityTab::All,
            owned_agents_only: false,
            include_snoozed: false,
            include_settled: false,
            include_archived: false,
            environment_id: None,
        }
    }
}

/// Per-tab badge counters for native tab bars and inbox headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTabBadges {
    pub tab: ActivityTab,
    pub needs_you_count: u32,
    pub running_count: u32,
    pub unread_done_count: u32,
    pub snoozed_count: u32,
    pub total_unread_count: u32,
}

impl ActivityTabBadges {
    pub fn empty(tab: ActivityTab) -> Self {
        Self {
            tab,
            needs_you_count: 0,
            running_count: 0,
            unread_done_count: 0,
            snoozed_count: 0,
            total_unread_count: 0,
        }
    }
}

/// Aggregate activity summary across all visible tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySummary {
    pub needs_you_count: u32,
    pub running_count: u32,
    pub unread_done_count: u32,
    pub snoozed_count: u32,
    pub total_unread_count: u32,
    pub by_tab: Vec<ActivityTabBadges>,
}

/// Incremental change emitted by [`crate::activity::ActivityInboxStore`] for pull-drain consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivityChange {
    ItemUpserted { item: ActivityItem, rev: u64 },
    ItemRemoved { key: ActivityItemKey, rev: u64 },
    SummaryUpdated { summary: ActivitySummary, rev: u64 },
}

/// Byte-budgeted change batch returned by [`crate::activity::ActivityInboxStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityChangeBatch {
    pub revision: u64,
    pub changes: Vec<ActivityChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}
