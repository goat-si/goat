//! Group rollups: exact thread counts per group, sent instead of the group's idle threads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{BotId, ProjectId, ThreadId};

/// The host answers `projectPage.initial.zeroIdleChildren` with active cards, a small recent window and
/// `group_rollups`, pages one group with `projectPage.group`, and takes `mark_group_read`. Advertised in
/// `phone_hello.hello.capabilities` and as `host_status.zeroIdleBootstrap`. A client sends none of these to a host
/// that does not advertise it.
pub const ZERO_IDLE_BOOTSTRAP_CAPABILITY: &str = "zero_idle_bootstrap/1";
/// Cards that are not active in a first answer when the client names no budget.
pub const ZERO_IDLE_BUDGET_DEFAULT: u32 = 50;
/// Largest budget a client may ask for.
pub const ZERO_IDLE_BUDGET_MAX: u32 = 200;
/// Threads one `projectPage.group` read answers when the client names no limit.
pub const GROUP_PAGE_DEFAULT: u32 = 25;
/// Largest `projectPage.group` page.
pub const GROUP_PAGE_MAX: u32 = 100;
/// Most rows one `group_rollups` frame carries.
pub const GROUP_ROLLUP_ROWS_MAX: usize = 500;

/// What a group's threads have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    /// Threads under one thread: its launches, delegated tasks, side chats and threads moved there.
    Thread,
    /// Threads of one bot that are under no thread.
    Bot,
    /// Top-level threads of one project.
    Project,
    /// Top-level threads without a project.
    Other,
}

/// Which of a group's threads a `projectPage.group` read answers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupPageFilter {
    #[default]
    All,
    /// Running, queued or needing the person.
    Active,
    /// Everything else.
    Completed,
}

/// Counts over threads that are not archived. A thread that needs the person is not also running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupRollupCounts {
    pub total: u32,
    /// Running or queued.
    pub running: u32,
    pub needs_you: u32,
    /// Failed threads the person has not read.
    pub failed_unread: u32,
    pub unread: u32,
}

/// One group's row. It replaces the row with the same machine and `groupKey`; `total` 0 removes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupRollupSummary {
    /// Opaque; unique on one machine.
    pub group_key: String,
    pub kind: GroupKind,
    /// The thread these threads are under (kind `thread`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub owner_thread_id: Option<ThreadId>,
    /// The owner's machine when these threads were launched from another one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub owner_node_id: Option<String>,
    /// The owner belongs on this machine but is archived or deleted. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub owner_missing: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "BotId")]
    pub bot_id: Option<BotId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectId")]
    pub project_id: Option<ProjectId>,
    pub total: u32,
    /// Running or queued.
    pub running: u32,
    pub needs_you: u32,
    /// Failed threads the person has not read.
    pub failed_unread: u32,
    pub unread: u32,
    /// Newest update of a counted thread, RFC 3339.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub latest_activity_at: Option<String>,
    /// The rollup sequence of the group's last change: what `mark_group_read` takes as `untilSeq`.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub latest_seq: u64,
}

impl GroupRollupSummary {
    pub fn counts(&self) -> GroupRollupCounts {
        GroupRollupCounts {
            total: self.total,
            running: self.running,
            needs_you: self.needs_you,
            failed_unread: self.failed_unread,
            unread: self.unread,
        }
    }
}

/// The answer to `mark_group_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupReadResult {
    pub group_key: String,
    /// Threads this read changed from unread to read.
    pub marked: u32,
    /// The group's unread count afterwards.
    pub unread: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub latest_seq: u64,
}
