//! UniFFI facade for the main thread list (`goat2_client_core::domains::thread_groups`): its groups, the background fill
//! that reads them whole, and the order of its threads. The apps send the pages and keep the cards.

use std::sync::{Arc, Mutex};

use goat2_client_core::domains::thread_groups as core;

use crate::thread_groups_ffi::{FfiGroupCounts, lock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMainGroupKind {
    Project,
    /// Threads without a project.
    Other,
    /// Threads of one bot. No project's counts include them.
    Bot,
    /// Threads whose launcher is archived or deleted. Subagents, side chats and delegated tasks are among them and have
    /// no row of their own.
    OwnerMissing,
}

/// A group whose threads can have a row in the main list, as its machine counts it. The counts include settled and
/// snoozed threads.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMainGroup {
    pub group_key: String,
    pub kind: FfiMainGroupKind,
    pub project_id: Option<String>,
    pub bot_id: Option<String>,
    pub owner_thread_id: Option<String>,
    pub counts: FfiGroupCounts,
    /// Newest update of a thread in the group. None when not known.
    pub latest_activity_ms: Option<i64>,
    /// Moves when threads join or leave and when counts change. It does not move for a title, a settled, snoozed or
    /// pinned thread, so it never says that a group needs no reading.
    pub latest_seq: u64,
}

/// The groups of the main list on one machine.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMainGroups {
    /// None for the paired host.
    pub node_id: Option<String>,
    /// Whether the machine has reported its groups. Until then the other fields say nothing.
    pub is_known: bool,
    pub epoch: Option<String>,
    /// The machine is offline and these are its last known counts.
    pub is_stale: bool,
    /// Whether every group of the machine was reported. A host cuts a long first answer off. When false, a number made
    /// from these groups is not exact.
    pub has_every_group: bool,
    /// Whether at least every group of kind project, other and bot was reported.
    pub has_all_top_level: bool,
    pub groups: Vec<FfiMainGroup>,
}

pub(crate) fn main_groups_of(held: &core::GroupRollups, node: Option<&str>) -> FfiMainGroups {
    let group = |row: &core::RollupRow| {
        let kind = match row.kind {
            core::RollupKind::Project => FfiMainGroupKind::Project,
            core::RollupKind::Other => FfiMainGroupKind::Other,
            core::RollupKind::Bot => FfiMainGroupKind::Bot,
            core::RollupKind::Thread => FfiMainGroupKind::OwnerMissing,
            core::RollupKind::Unknown => return None,
        };
        Some(FfiMainGroup {
            group_key: row.group_key.clone(),
            kind,
            project_id: row.project_id.clone(),
            bot_id: row.bot_id.clone(),
            owner_thread_id: row.owner_thread_id.clone(),
            counts: FfiGroupCounts {
                total: row.total,
                running: row.running,
                needs_you: row.needs_you,
                unread: row.unread,
            },
            latest_activity_ms: row.latest_activity_ms(),
            latest_seq: row.latest_seq,
        })
    };
    FfiMainGroups {
        node_id: node.map(str::to_owned),
        is_known: held.is_known(node),
        epoch: held.epoch(node).map(str::to_owned),
        is_stale: held.is_stale(node),
        has_every_group: held.has_every_group(node),
        has_all_top_level: held.has_all_top_level(node),
        groups: held.main_list(node).filter_map(group).collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFillGroupId {
    /// The paired host to ask.
    pub host_id: String,
    /// The linked machine, None for the paired host itself.
    pub node_id: Option<String>,
    pub group_key: String,
}

impl From<FfiFillGroupId> for core::FillGroupId {
    fn from(id: FfiFillGroupId) -> Self {
        Self {
            host_id: id.host_id,
            node_id: id.node_id,
            group_key: id.group_key,
        }
    }
}

impl From<&core::FillGroupId> for FfiFillGroupId {
    fn from(id: &core::FillGroupId) -> Self {
        Self {
            host_id: id.host_id.clone(),
            node_id: id.node_id.clone(),
            group_key: id.group_key.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFillGroup {
    pub id: FfiFillGroupId,
    /// The same for a machine that is paired and also linked to another host. Its first group is read, others are not,
    /// so put the machine's own report first.
    pub machine_id: String,
    pub total: u64,
    pub latest_activity_ms: Option<i64>,
    pub is_owner_missing: bool,
    /// The machine or its paired host is offline.
    pub is_stale: bool,
}

/// A page to ask for with `subscribe_cards`. Hand the token back with the answer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFillRead {
    pub token: u64,
    pub id: FfiFillGroupId,
    pub project_page_json: String,
}

/// A group that was read to its end.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFilledGroup {
    pub id: FfiFillGroupId,
    /// Every thread it holds. Remove others the app still shows in this group, but never a running, pinned or open one.
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiFillStatus {
    /// Every thread of the main list was read. Only then is a number made from it exact.
    pub is_complete: bool,
    pub is_loading: bool,
    pub has_failed: bool,
    /// Pages past the limit wait for `load_more`.
    pub can_load_more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFillState {
    Open,
    Reading,
    Failed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFillGroupState {
    pub id: FfiFillGroupId,
    pub state: FfiFillState,
}

/// Reads every group of the main list in the background, once per connection. One for the list, over all paired hosts.
///
/// Call `next_reads` after each change, and send what it returns. Start after the first answer of a host is on screen.
#[derive(uniffi::Object)]
pub struct FillPlannerHandle {
    inner: Mutex<core::FillPlanner>,
}

#[uniffi::export]
impl FillPlannerHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    /// The groups as they are now. `has_every_row`: every machine in reach has reported, each with `has_every_group`.
    pub fn set_groups(&self, groups: Vec<FfiFillGroup>, has_every_row: bool) {
        let groups = groups
            .into_iter()
            .map(|group| core::FillGroup {
                id: group.id.into(),
                machine_id: group.machine_id,
                total: group.total,
                latest_activity_ms: group.latest_activity_ms,
                is_owner_missing: group.is_owner_missing,
                is_stale: group.is_stale,
            })
            .collect();
        lock(&self.inner).set_groups(groups, has_every_row);
    }

    /// For a new connection to a paired host, and a `cards_reset` without a machine.
    pub fn restart_host(&self, host_id: String) {
        lock(&self.inner).restart_host(&host_id);
    }

    /// For a `cards_reset` that names a machine.
    pub fn restart_machine(&self, host_id: String, node_id: Option<String>) {
        lock(&self.inner).restart_machine(&host_id, node_id.as_deref());
    }

    pub fn next_reads(&self) -> Vec<FfiFillRead> {
        lock(&self.inner)
            .next_reads()
            .into_iter()
            .map(|read| FfiFillRead {
                token: read.token,
                id: (&read.id).into(),
                project_page_json: core::fill_page_request(&read).to_string(),
            })
            .collect()
    }

    /// The end of a page: its threads, `before` of its `card_page` and the oldest update time among the threads. Returns
    /// the group when this was its last page.
    pub fn finish_read(
        &self,
        token: u64,
        thread_ids: Vec<String>,
        next_cursor: Option<String>,
        oldest_ms: Option<i64>,
    ) -> Option<FfiFilledGroup> {
        let filled = lock(&self.inner).finish_read(token, thread_ids, next_cursor, oldest_ms)?;
        Some(FfiFilledGroup {
            id: (&filled.id).into(),
            thread_ids: filled.thread_ids,
        })
    }

    pub fn fail_read(&self, token: u64) {
        lock(&self.inner).fail_read(token);
    }

    /// Past the limit: the next page of these groups, or of the group with the newest unread threads when none is given.
    pub fn load_more(&self, only: Vec<FfiFillGroupId>) {
        let only: Vec<core::FillGroupId> = only.into_iter().map(Into::into).collect();
        lock(&self.inner).load_more(&only);
    }

    pub fn retry(&self) {
        lock(&self.inner).retry();
    }

    pub fn status(&self) -> FfiFillStatus {
        let status = lock(&self.inner).status();
        FfiFillStatus {
            is_complete: status.is_complete,
            is_loading: status.is_loading,
            has_failed: status.has_failed,
            can_load_more: status.can_load_more,
        }
    }

    pub fn group_states(&self) -> Vec<FfiFillGroupState> {
        lock(&self.inner)
            .groups()
            .map(|(group, state)| FfiFillGroupState {
                id: (&group.id).into(),
                state: match state {
                    core::FillState::Open => FfiFillState::Open,
                    core::FillState::Reading => FfiFillState::Reading,
                    core::FillState::Failed => FfiFillState::Failed,
                    core::FillState::Done => FfiFillState::Done,
                },
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadOrder {
    LastActivity,
    Created,
}

impl From<FfiThreadOrder> for core::ThreadOrder {
    fn from(order: FfiThreadOrder) -> Self {
        match order {
            FfiThreadOrder::LastActivity => Self::LastActivity,
            FfiThreadOrder::Created => Self::Created,
        }
    }
}

/// What places a thread. A time is None when the card has none.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOrderedThread {
    pub id: String,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
}

/// The places of `threads` in the order of the Settled shelf and of a project section. Other sections keep their own.
#[uniffi::export]
pub fn order_threads(threads: Vec<FfiOrderedThread>, order: FfiThreadOrder) -> Vec<u32> {
    let threads: Vec<core::OrderedThread> = threads
        .into_iter()
        .map(|thread| core::OrderedThread {
            id: thread.id,
            created_ms: thread.created_ms,
            updated_ms: thread.updated_ms,
        })
        .collect();
    core::order_threads(&threads, order.into())
        .into_iter()
        .map(|place| u32::try_from(place).unwrap_or(u32::MAX))
        .collect()
}
