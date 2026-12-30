//! Groups of threads on the phone: the summary line of a group in the Priority list, the sheet behind it,
//! and the canonical Thread List V2 partitioning, launch-fold grouping, and GOAT Bot visibility rules.
//!
//! Pure state without I/O or clocks, shared by the iOS and Android apps. Text and number formats belong to the apps.

mod bot_visibility;
#[cfg(test)]
mod bot_visibility_tests;
mod bots_fold;
mod list_fill;
#[cfg(test)]
mod list_fill_tests;
mod partition;
#[cfg(test)]
mod partition_cutover_tests;
mod partition_launch_counts;
mod partition_launch_fold;
mod partition_launch_joins;
#[cfg(test)]
mod partition_list_rules_tests;
mod partition_models;
mod partition_projects;
mod partition_rank;
mod partition_serde;
#[cfg(test)]
mod partition_tests;
mod rollups;
mod sheet;
mod summary;
#[cfg(test)]
mod tests;
mod thread_order;
mod thread_ref;
#[cfg(test)]
mod top_level_tests;
mod wire;
#[cfg(test)]
mod wire_tests;

pub use bot_visibility::{
    BOT_CONVERSATION_PREFIXES, BOT_WORKER_PREFIXES, BotLaunchOrigin, BotRosterEntry,
    BotVisibilityThread, CHANNEL_CHILD_WORK_PREFIX, hidden_bot_thread_ids, is_bot_dispatched_work,
    is_channel_worker_thread_id, is_goat_bot_conversation_thread_id, is_goat_bot_launch,
    is_goat_bot_own_work, is_goat_bot_thread_id, is_promoted_bot_thread,
    is_running_bot_coding_thread, known_bot_session_keys, matches_known_bot_session,
    running_bot_coding_threads,
};
pub use bots_fold::{
    BOT_CODING_HOLD_MS, BotsFoldHoldEntry, DispatchingBotResolution, bots_fold_hold_expire,
    bots_fold_hold_next_expiry, bots_fold_hold_note, resolve_dispatching_bot,
};
pub use list_fill::{
    FILL_LIMIT, FILL_PAGE_SIZE, FillGroup, FillGroupId, FillPlanner, FillRead, FillState,
    FillStatus, FilledGroup,
};
pub use partition::partition_thread_list_v2;
pub use partition_launch_counts::{
    ancestor_ids, collect_folded_unseen_ids, resolve_launcher_child_counts, rollup_lift,
    summarize_launcher_group_counts, without_job_threads,
};
pub use partition_launch_fold::{
    PartitionFoldResult, classification_input_for, effective_settled, effective_snoozed,
    fold_partition_children, is_hidden_lineage_child, is_remote_delegated_thread, is_thread_unread,
    more_urgent_launch_lift,
};
pub use partition_launch_joins::{
    collect_foldable_ancestor_ids, collect_foldable_descendant_ids, join_foldable_descendants,
    resolve_parent_links,
};
pub use partition_models::{
    BOTS_FOLD_MAX_DOTS, LaunchPageMetadata, LauncherCountRollup, PROJECT_VIEW_LONG_LIST,
    PROJECT_VIEW_OPEN_AT_FIRST, PartitionBotsFoldHeader, PartitionBotsFoldRow,
    PartitionFillGroupKind, PartitionFillState, PartitionInput, PartitionJobPlacement,
    PartitionLaunchGroup, PartitionLaunchGroupRow, PartitionLayout, PartitionListItem,
    PartitionPriorityReadPlan, PartitionPriorityRoot, PartitionProjectFillGroup,
    PartitionProjectFilterKey, PartitionProjectHeader, PartitionProjectMoreRow,
    PartitionProjectPaging, PartitionProjectViewInput, PartitionProjectsState, PartitionReadGroup,
    PartitionRowModel, PartitionRowVariant, PartitionSectionKind, PartitionShelfKind,
    PartitionShelfPreferences, PartitionThreadInput, PartitionThreadStatus,
    ResolvedLauncherChildCounts, THREAD_LIST_V2_PAGE_COUNT, THREAD_LIST_V2_PREVIEW_COUNT,
};
pub use partition_rank::{
    is_active_thread_work, lift_thread_status, lifted_priority_rank, rank_search_threads,
    resolve_priority_rank, retain_page_one_needs_you_and_running, sort_active_threads,
    sort_pinned_threads,
};
pub use rollups::{GroupRollups, SeenGroup};
pub use sheet::{GROUP_PAGE_SIZE, GroupFilter, GroupLoad, GroupPage, GroupSheet};
pub use summary::{GroupCounts, GroupKind, SummaryPart, group_summary};
pub use thread_order::{OrderedThread, ThreadOrder, order_threads};
pub use thread_ref::{
    ParsedThreadRef, canonical_scope_key, explicit_environment_id, format_host_scoped_id,
    parse_thread_ref, raw_thread_id,
};
pub(crate) use wire::ZERO_IDLE_CAPABILITY;
pub use wire::{
    GroupPageFilter, GroupRollupsFrame, INITIAL_CARD_BUDGET, PagingSupport, RollupKind, RollupRow,
    fill_page_request, group_page_request, initial_page_request, mark_group_read_request,
};
