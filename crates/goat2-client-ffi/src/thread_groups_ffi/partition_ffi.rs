//! Synchronous, panic-contained UniFFI output models and exported entry points for
//! Thread List V2 partitioning, launch-fold helpers, count resolution, and search ranking.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::domains::thread_groups as core;

use super::partition_types_ffi::{
    FfiResolvedLauncherChildCounts, FfiThreadListKeyIds, FfiThreadListKeyValue,
    FfiThreadListParentLift, FfiThreadListPartitionInput, FfiThreadListRowVariant,
    FfiThreadListSectionKind, FfiThreadListShelfKind, FfiThreadListStatus,
    FfiThreadListThreadInput,
};
use crate::composer_subagent_ffi::FfiLaunchLift;
use crate::thread_groups_ffi::FfiGroupCounts;
use crate::thread_list_ffi::FfiFillGroupId;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListRowModel {
    pub thread_id: String,
    pub section: FfiThreadListSectionKind,
    pub variant: FfiThreadListRowVariant,
    pub effective_status: FfiThreadListStatus,
    pub snoozed: bool,
    pub pinned: bool,
    pub settled: bool,
    pub is_unread: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
    pub depth: u32,
    pub lift: Option<FfiLaunchLift>,
    pub has_launch_group: bool,
    pub priority_rank: Option<u8>,
}

/// The threads that one listed coordinator started, also when it is folded itself.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListLaunchGroup {
    pub parent_id: String,
    pub machine_id: String,
    pub counts: FfiGroupCounts,
    pub child_ids: Vec<String>,
}

/// One row of Priority, drawn or behind Show more, with what holds it next time.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListPriorityRoot {
    pub thread_id: String,
    pub scope_key: String,
    pub settled: bool,
}

/// A coordinator whose host reads its whole group with one call, and its own unread children.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListReadGroup {
    pub coordinator_id: String,
    pub unseen_child_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListLaunchGroupRow {
    pub parent_id: String,
    pub machine_id: String,
    pub counts: FfiGroupCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectHeader {
    pub key: String,
    pub label: Option<String>,
    pub note: Option<String>,
    pub count: u32,
    pub is_at_least: bool,
    pub counts: FfiGroupCounts,
    pub is_expanded: bool,
    pub group_ids: Vec<FfiFillGroupId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectPaging {
    pub hidden: u32,
    pub remaining: u32,
    pub step: u32,
    pub is_loading: bool,
    pub is_failed: bool,
    pub can_show_less: bool,
    pub offers_more: bool,
    pub has_unknown_more: bool,
    pub is_at_least: bool,
    pub can_fill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectMoreRow {
    pub key: String,
    pub paging: FfiThreadListProjectPaging,
    pub group_ids: Vec<FfiFillGroupId>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListBotsFoldHeader {
    pub count: u32,
    pub running_thread_ids: Vec<String>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListBotsFoldRow {
    pub thread_id: String,
    pub exact_bot_id: Option<String>,
    pub resolved_bot_id: Option<String>,
    pub resolved_bot_machine_id: Option<String>,
    pub bot_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListItem {
    PinnedHeader {
        count: u32,
    },
    BotsFoldHeader {
        header: FfiThreadListBotsFoldHeader,
    },
    BotsFoldRow {
        row: FfiThreadListBotsFoldRow,
    },
    PriorityHeader {
        count: u32,
        can_mark_all_read: bool,
        can_clear_read: bool,
    },
    ThreadsDivider,
    Row {
        row: FfiThreadListRowModel,
    },
    LaunchGroup {
        group: FfiThreadListLaunchGroupRow,
    },
    ShelfHeader {
        shelf: FfiThreadListShelfKind,
        count: u32,
        expanded: bool,
    },
    ProjectHeader {
        header: FfiThreadListProjectHeader,
    },
    ProjectMore {
        more: FfiThreadListProjectMoreRow,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListPriorityReadPlan {
    pub mark_read_thread_ids: Vec<String>,
    pub groups: Vec<FfiThreadListReadGroup>,
    pub release_keys: Vec<String>,
    pub row_key_by_thread_id: Vec<FfiThreadListKeyValue>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectsState {
    pub closed_keys: Vec<String>,
    pub shows_failure: bool,
    pub has_more_outside: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListLayout {
    pub items: Vec<FfiThreadListItem>,
    pub priority_thread_ids: Vec<String>,
    /// None while the list shows no Priority, when the holds stay as they are.
    pub every_priority: Option<Vec<FfiThreadListPriorityRoot>>,
    pub launch_groups: Vec<FfiThreadListLaunchGroup>,
    pub working_count: u32,
    pub snoozed_count: u32,
    pub settled_count: u32,
    pub hidden_settled_count: u32,
    pub hidden_idle_count: u32,
    pub idle_count: u32,
    pub has_any_threads: bool,
    pub running_bot_thread_ids: Vec<String>,
    pub folded_unseen_by_parent_id: Vec<FfiThreadListKeyIds>,
    pub children_by_parent_id: Vec<FfiThreadListKeyIds>,
    pub parent_by_child_id: Vec<FfiThreadListKeyValue>,
    pub lift_by_parent_id: Vec<FfiThreadListParentLift>,
    pub mark_all_read_plan: FfiThreadListPriorityReadPlan,
    pub clear_read_plan: FfiThreadListPriorityReadPlan,
    pub projects_state: Option<FfiThreadListProjectsState>,
    /// True only when an unexpected Rust panic was caught at the FFI boundary (distinguishes a
    /// contained failure from a legitimately empty account).
    pub panic_recovered: bool,
}

fn to_ffi_group_counts(c: core::GroupCounts) -> FfiGroupCounts {
    FfiGroupCounts {
        total: c.total,
        running: c.running,
        needs_you: c.needs_you,
        unread: c.unread,
    }
}

fn to_ffi_read_plan(plan: core::PartitionPriorityReadPlan) -> FfiThreadListPriorityReadPlan {
    FfiThreadListPriorityReadPlan {
        mark_read_thread_ids: plan.mark_read_thread_ids,
        groups: plan
            .groups
            .into_iter()
            .map(|g| FfiThreadListReadGroup {
                coordinator_id: g.coordinator_id,
                unseen_child_ids: g.unseen_child_ids,
            })
            .collect(),
        release_keys: plan.release_keys,
        row_key_by_thread_id: plan
            .row_key_by_thread_id
            .into_iter()
            .map(|(key, value)| FfiThreadListKeyValue { key, value })
            .collect(),
    }
}

fn to_ffi_item(item: core::PartitionListItem) -> FfiThreadListItem {
    match item {
        core::PartitionListItem::PinnedHeader { count } => {
            FfiThreadListItem::PinnedHeader { count }
        }
        core::PartitionListItem::BotsFoldHeader(h) => FfiThreadListItem::BotsFoldHeader {
            header: FfiThreadListBotsFoldHeader {
                count: h.count,
                running_thread_ids: h.running_thread_ids,
                expanded: h.expanded,
            },
        },
        core::PartitionListItem::BotsFoldRow(r) => FfiThreadListItem::BotsFoldRow {
            row: FfiThreadListBotsFoldRow {
                thread_id: r.thread_id,
                exact_bot_id: r.exact_bot_id,
                resolved_bot_id: r.resolved_bot_id,
                resolved_bot_machine_id: r.resolved_bot_machine_id,
                bot_name: r.bot_name,
            },
        },
        core::PartitionListItem::PriorityHeader {
            count,
            can_mark_all_read,
            can_clear_read,
        } => FfiThreadListItem::PriorityHeader {
            count,
            can_mark_all_read,
            can_clear_read,
        },
        core::PartitionListItem::ThreadsDivider => FfiThreadListItem::ThreadsDivider,
        core::PartitionListItem::Row(r) => FfiThreadListItem::Row {
            row: FfiThreadListRowModel {
                thread_id: r.thread_id,
                section: r.section.into(),
                variant: r.variant.into(),
                effective_status: r.effective_status.into(),
                snoozed: r.snoozed,
                pinned: r.pinned,
                settled: r.settled,
                is_unread: r.is_unread,
                can_move_up: r.can_move_up,
                can_move_down: r.can_move_down,
                depth: r.depth,
                lift: r.lift.map(Into::into),
                has_launch_group: r.has_launch_group,
                priority_rank: r.priority_rank,
            },
        },
        core::PartitionListItem::LaunchGroup(g) => FfiThreadListItem::LaunchGroup {
            group: FfiThreadListLaunchGroupRow {
                parent_id: g.parent_id,
                machine_id: g.machine_id,
                counts: to_ffi_group_counts(g.counts),
            },
        },
        core::PartitionListItem::ShelfHeader {
            shelf,
            count,
            expanded,
        } => FfiThreadListItem::ShelfHeader {
            shelf: shelf.into(),
            count,
            expanded,
        },
        core::PartitionListItem::ProjectHeader(h) => FfiThreadListItem::ProjectHeader {
            header: FfiThreadListProjectHeader {
                key: h.key,
                label: h.label,
                note: h.note,
                count: h.count,
                is_at_least: h.is_at_least,
                counts: to_ffi_group_counts(h.counts),
                is_expanded: h.is_expanded,
                group_ids: h.group_ids.iter().map(Into::into).collect(),
            },
        },
        core::PartitionListItem::ProjectMore(m) => FfiThreadListItem::ProjectMore {
            more: FfiThreadListProjectMoreRow {
                key: m.key,
                paging: FfiThreadListProjectPaging {
                    hidden: m.paging.hidden,
                    remaining: m.paging.remaining,
                    step: m.paging.step,
                    is_loading: m.paging.is_loading,
                    is_failed: m.paging.is_failed,
                    can_show_less: m.paging.can_show_less,
                    offers_more: m.paging.offers_more,
                    has_unknown_more: m.paging.has_unknown_more,
                    is_at_least: m.paging.is_at_least,
                    can_fill: m.paging.can_fill,
                },
                group_ids: m.group_ids.iter().map(Into::into).collect(),
            },
        },
    }
}

impl From<core::PartitionLayout> for FfiThreadListLayout {
    fn from(layout: core::PartitionLayout) -> Self {
        Self {
            items: layout.items.into_iter().map(to_ffi_item).collect(),
            priority_thread_ids: layout.priority_thread_ids,
            every_priority: layout.every_priority.map(|roots| {
                roots
                    .into_iter()
                    .map(|r| FfiThreadListPriorityRoot {
                        thread_id: r.thread_id,
                        scope_key: r.scope_key,
                        settled: r.settled,
                    })
                    .collect()
            }),
            launch_groups: layout
                .launch_groups
                .into_iter()
                .map(|g| FfiThreadListLaunchGroup {
                    parent_id: g.parent_id,
                    machine_id: g.machine_id,
                    counts: to_ffi_group_counts(g.counts),
                    child_ids: g.child_ids,
                })
                .collect(),
            working_count: layout.working_count,
            snoozed_count: layout.snoozed_count,
            settled_count: layout.settled_count,
            hidden_settled_count: layout.hidden_settled_count,
            hidden_idle_count: layout.hidden_idle_count,
            idle_count: layout.idle_count,
            has_any_threads: layout.has_any_threads,
            running_bot_thread_ids: layout.running_bot_thread_ids,
            folded_unseen_by_parent_id: layout
                .folded_unseen_by_parent_id
                .into_iter()
                .map(|(key, ids)| FfiThreadListKeyIds { key, ids })
                .collect(),
            children_by_parent_id: layout
                .children_by_parent_id
                .into_iter()
                .map(|(key, ids)| FfiThreadListKeyIds { key, ids })
                .collect(),
            parent_by_child_id: layout
                .parent_by_child_id
                .into_iter()
                .map(|(key, value)| FfiThreadListKeyValue { key, value })
                .collect(),
            lift_by_parent_id: layout
                .lift_by_parent_id
                .into_iter()
                .map(|(parent_id, lift)| FfiThreadListParentLift {
                    parent_id,
                    lift: lift.into(),
                })
                .collect(),
            mark_all_read_plan: to_ffi_read_plan(layout.mark_all_read_plan),
            clear_read_plan: to_ffi_read_plan(layout.clear_read_plan),
            projects_state: layout.projects_state.map(|s| FfiThreadListProjectsState {
                closed_keys: s.closed_keys.into_iter().collect(),
                shows_failure: s.shows_failure,
                has_more_outside: s.has_more_outside,
            }),
            panic_recovered: false,
        }
    }
}

/// Canonical Thread List V2 partitioner (browse, search, launch-fold, bot visibility, project view).
#[uniffi::export]
pub fn thread_list_v2_partition(input: FfiThreadListPartitionInput) -> FfiThreadListLayout {
    catch_unwind(AssertUnwindSafe(|| {
        let core_input: core::PartitionInput = input.into();
        core::partition_thread_list_v2(&core_input).into()
    }))
    .unwrap_or_else(|_| FfiThreadListLayout {
        panic_recovered: true,
        ..FfiThreadListLayout::default()
    })
}

/// Resolves exact launcher child totals combining loaded children, SQLite rollups, and `launch_pages`.
#[uniffi::export]
pub fn thread_list_v2_resolve_launcher_child_counts(
    loaded_count: u32,
    sqlite_total: u32,
    unsent: u32,
    host_total: Option<u32>,
    host_cross_machine: bool,
    unfolded_count: u32,
    same_machine_loaded_count: u32,
) -> FfiResolvedLauncherChildCounts {
    catch_unwind(AssertUnwindSafe(|| {
        core::resolve_launcher_child_counts(
            loaded_count,
            sqlite_total,
            unsent,
            host_total,
            host_cross_machine,
            unfolded_count,
            same_machine_loaded_count,
        )
        .into()
    }))
    .unwrap_or(FfiResolvedLauncherChildCounts {
        local_total: loaded_count.max(sqlite_total),
        host_unsent: 0,
        total_count: loaded_count.max(sqlite_total),
    })
}

/// Collects foldable descendant IDs in `candidates` whose ancestor is already in `roots`.
#[uniffi::export]
pub fn thread_list_v2_collect_foldable_descendants(
    roots: Vec<FfiThreadListThreadInput>,
    candidates: Vec<FfiThreadListThreadInput>,
) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let roots: Vec<_> = roots.into_iter().map(Into::into).collect();
        let candidates: Vec<_> = candidates.into_iter().map(Into::into).collect();
        core::collect_foldable_descendant_ids(&roots, &candidates)
    }))
    .unwrap_or_default()
}

/// Collects missing launcher/parent ancestor IDs in `candidates` for any child already in `listed`.
#[uniffi::export]
pub fn thread_list_v2_collect_foldable_ancestors(
    listed: Vec<FfiThreadListThreadInput>,
    candidates: Vec<FfiThreadListThreadInput>,
    allowed_machine_id: Option<String>,
) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let listed: Vec<_> = listed.into_iter().map(Into::into).collect();
        let candidates: Vec<_> = candidates.into_iter().map(Into::into).collect();
        core::collect_foldable_ancestor_ids(&listed, &candidates, allowed_machine_id.as_deref())
    }))
    .unwrap_or_default()
}

/// The parent row of every thread that folds under another one (key: child, value: parent), in input order.
#[uniffi::export]
pub fn thread_list_v2_parent_links(
    threads: Vec<FfiThreadListThreadInput>,
) -> Vec<FfiThreadListKeyValue> {
    catch_unwind(AssertUnwindSafe(|| {
        let threads: Vec<_> = threads.into_iter().map(Into::into).collect();
        core::resolve_parent_links(&threads)
            .into_iter()
            .map(|(key, value)| FfiThreadListKeyValue { key, value })
            .collect()
    }))
    .unwrap_or_default()
}

/// Resolves a thread's own Priority rank (`0`, `1`, `2`, or `None`).
#[uniffi::export]
pub fn thread_list_v2_priority_rank(
    thread: FfiThreadListThreadInput,
    settled: bool,
    held_settled: Option<bool>,
    released: bool,
) -> Option<u8> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_thread: core::PartitionThreadInput = thread.into();
        core::resolve_priority_rank(&core_thread, settled, held_settled, released)
    }))
    .unwrap_or(None)
}

/// Applies folded-child [`FfiLaunchLift`] onto a thread's own Priority rank.
#[uniffi::export]
pub fn thread_list_v2_lifted_priority_rank(
    own_rank: Option<u8>,
    lift: Option<FfiLaunchLift>,
) -> Option<u8> {
    catch_unwind(AssertUnwindSafe(|| {
        core::lifted_priority_rank(own_rank, lift.map(Into::into))
    }))
    .unwrap_or(own_rank)
}

#[cfg(test)]
#[path = "partition_ffi_tests.rs"]
mod tests;
