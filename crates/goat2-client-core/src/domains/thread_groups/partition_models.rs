//! Shared data models for Thread List V2 partitioning, launch-fold grouping,
//! project view blocks, Priority read plans, and search layout.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::bot_visibility::{BotLaunchOrigin, BotRosterEntry, BotVisibilityThread};
use super::list_fill::{FillGroupId, FillState};
use super::summary::GroupCounts;
use super::thread_order::ThreadOrder;
use crate::composer_subagent::{LaunchLift, OrganizedParentMode};
use crate::domains::project_sections::{SectionCheckout, SectionMachine, SectionProject};

/// Ordinary rows shown on page 1 (`THREAD_LIST_V2_SETTLED_INITIAL_COUNT`).
pub const THREAD_LIST_V2_PREVIEW_COUNT: u32 = 10;
/// Ordinary rows added per Show more (`PROJECT_THREAD_PAGE_COUNT`).
pub const THREAD_LIST_V2_PAGE_COUNT: u32 = 20;
/// Projects initially expanded in a long project list (`openAtFirst` in web `ThreadSidebarProjectsView`).
pub const PROJECT_VIEW_OPEN_AT_FIRST: usize = 3;
/// Thread-count threshold above which a project view auto-collapses past `PROJECT_VIEW_OPEN_AT_FIRST`.
pub const PROJECT_VIEW_LONG_LIST: usize = 30;
/// Maximum running status dots shown in the `> Bots · N running` header.
pub const BOTS_FOLD_MAX_DOTS: usize = 8;

/// Thread row status shared by web sidebar, iOS, and Android (`ThreadListStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionThreadStatus {
    Approval,
    Input,
    Request,
    Working,
    Waiting,
    Failed,
    Limited,
    #[default]
    Ready,
}

/// Visual density variant of a thread row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionRowVariant {
    Card,
    Slim,
}

/// Collapsible shelf kind in the standard (non-project) list view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionShelfKind {
    Working,
    Settled,
    Snoozed,
}

/// Logical section assigned to a root thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionSectionKind {
    Snoozed,
    Pinned,
    Priority,
    Active,
    Working,
    Settled,
}

/// Materialized per-launcher non-archived child counts (`shell_launcher_counts` / live rollup).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherCountRollup {
    pub total_cards: u32,
    /// Exclusive of `needs_you_cards`.
    pub running_cards: u32,
    pub needs_you_cards: u32,
    /// True for SQLite/host rollups that include pinned/detached children under `launcher_key`;
    /// false for in-memory candidate rollups that already exclude pinned/detached rows.
    pub includes_pinned_or_detached: bool,
}

impl LauncherCountRollup {
    pub fn clamped(
        total_cards: u32,
        running_cards: u32,
        needs_you_cards: u32,
        includes_pinned_or_detached: bool,
    ) -> Self {
        let clamped_attention = needs_you_cards.min(total_cards);
        let clamped_running = running_cards.min(total_cards.saturating_sub(clamped_attention));
        Self {
            total_cards,
            running_cards: clamped_running,
            needs_you_cards: clamped_attention,
            includes_pinned_or_detached,
        }
    }
}

/// Host `launch_pages/1` or `launch_pages/2` metadata per launcher row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPageMetadata {
    pub parent_id: String,
    pub machine_id: Option<String>,
    pub unsent: u32,
    pub host_total: Option<u32>,
    pub cross_machine_launch_children: bool,
}

/// Exact resolved launcher child totals combining loaded children, SQLite rollup, and host launch pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLauncherChildCounts {
    pub local_total: u32,
    pub host_unsent: u32,
    pub total_count: u32,
}

/// Main-list fill group kind (mirrors `FfiMainGroupKind` for project view completeness accounting).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionFillGroupKind {
    Project,
    Other,
    Bot,
    OwnerMissing,
}

/// One fill group entry passed into Project View partitioning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionProjectFillGroup {
    pub host_id: String,
    pub node_id: Option<String>,
    pub group_key: String,
    pub machine_id: String,
    pub kind: PartitionFillGroupKind,
    pub project_id: Option<String>,
    pub total: u64,
    pub state: PartitionFillState,
    pub is_stale: bool,
}

/// Serializable mirror of [`FillState`] for partition input/output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionFillState {
    Open,
    Reading,
    Failed,
    Done,
}

impl From<FillState> for PartitionFillState {
    fn from(state: FillState) -> Self {
        match state {
            FillState::Open => Self::Open,
            FillState::Reading => Self::Reading,
            FillState::Failed => Self::Failed,
            FillState::Done => Self::Done,
        }
    }
}

impl PartitionProjectFillGroup {
    pub fn fill_group_id(&self) -> FillGroupId {
        FillGroupId {
            host_id: self.host_id.clone(),
            node_id: self.node_id.clone(),
            group_key: self.group_key.clone(),
        }
    }
}

/// External job placement for a thread standing behind an external client job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionJobPlacement {
    #[default]
    OwnRow,
    HiddenBehindJob,
}

/// Complete, flat input describing one thread card for Thread List V2 partitioning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PartitionThreadInput {
    pub id: String,
    pub machine_id: String,
    pub machine_name: String,
    pub title: String,
    pub project_id: String,
    pub project_name: String,
    /// Canonical unified project/repository filter key matched against `PartitionInput::project_key`.
    pub project_filter_key: Option<String>,
    /// The group of the main list that this thread's machine counts it in.
    pub group_key: Option<String>,
    /// Optional snippet preview for search tier 3 matching.
    pub last_message_preview: String,
    pub is_archived: bool,
    pub is_pinned: bool,
    pub pin_order_key: Option<String>,
    pub active_order_key: Option<String>,
    pub side_chat_of_thread_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub lineage_parent_thread_id: Option<String>,
    pub lineage_relationship: Option<String>,
    pub is_provider_native: bool,
    #[serde(default = "default_organized_parent_mode")]
    pub organized_parent_mode: OrganizedParentMode,
    pub organized_parent_thread_id: Option<String>,
    pub launch_origin: Option<BotLaunchOrigin>,
    pub launched_by: Option<String>,
    pub launched_by_via: Option<String>,
    pub launched_by_environment_id: Option<String>,
    pub bot_session: bool,
    pub bot_work_kind: Option<String>,
    pub bot_id: Option<String>,
    pub is_hidden_bot_observation: bool,
    pub status: PartitionThreadStatus,
    pub needs_input: bool,
    pub has_child_attention: bool,
    pub is_working: bool,
    pub is_waiting: bool,
    pub has_queued_send: bool,
    pub unread_count: u32,
    pub is_marked_unread: bool,
    pub is_woke: bool,
    pub is_kept_active: bool,
    pub settled: bool,
    pub snoozed_until_ms: Option<i64>,
    pub raised_hand_while_snoozed: bool,
    pub supports_snooze: bool,
    pub supports_settlement: bool,
    pub can_operate: bool,
    /// A read of this thread is kept until its machine takes it, also while `can_operate` is false.
    pub keeps_reads: bool,
    /// Host-reported child counts (`ThreadCard.children`).
    pub host_children_total: u32,
    pub host_children_running: u32,
    pub host_children_needs_you: u32,
    /// Authoritative host-reported thread group counts when the host supports `group_rollups`.
    #[serde(default, with = "super::partition_serde::group_counts_opt_serde")]
    pub host_group_counts: Option<GroupCounts>,
    /// External job placement (`HiddenBehindJob` hides this root and promotes non-job children).
    pub job_placement: PartitionJobPlacement,
    /// Timestamps in epoch milliseconds.
    pub created_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub card_updated_at_ms: Option<i64>,
    pub last_prompt_at_ms: Option<i64>,
    pub unsettled_at_ms: Option<i64>,
    pub active_run_started_at_ms: Option<i64>,
    /// Project section placement fields (used only when `project_view` is active).
    pub workspace_root: Option<String>,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub has_checkout_report: bool,
    pub checkout_main_root: Option<String>,
    pub repository_key: Option<String>,
    pub root_commit_sha: Option<String>,
    pub latest_user_message_ms: Option<i64>,
    /// True when host search matched this thread by message content.
    pub has_message_search_match: bool,
}

impl Default for PartitionThreadInput {
    fn default() -> Self {
        Self {
            id: String::new(),
            machine_id: String::new(),
            machine_name: String::new(),
            title: String::new(),
            project_id: String::new(),
            project_name: String::new(),
            project_filter_key: None,
            group_key: None,
            last_message_preview: String::new(),
            is_archived: false,
            is_pinned: false,
            pin_order_key: None,
            active_order_key: None,
            side_chat_of_thread_id: None,
            parent_thread_id: None,
            lineage_parent_thread_id: None,
            lineage_relationship: None,
            is_provider_native: false,
            organized_parent_mode: OrganizedParentMode::Unspecified,
            organized_parent_thread_id: None,
            launch_origin: None,
            launched_by: None,
            launched_by_via: None,
            launched_by_environment_id: None,
            bot_session: false,
            bot_work_kind: None,
            bot_id: None,
            is_hidden_bot_observation: false,
            status: PartitionThreadStatus::default(),
            needs_input: false,
            has_child_attention: false,
            is_working: false,
            is_waiting: false,
            has_queued_send: false,
            unread_count: 0,
            is_marked_unread: false,
            is_woke: false,
            is_kept_active: false,
            settled: false,
            snoozed_until_ms: None,
            raised_hand_while_snoozed: false,
            supports_snooze: false,
            supports_settlement: false,
            can_operate: false,
            keeps_reads: false,
            host_children_total: 0,
            host_children_running: 0,
            host_children_needs_you: 0,
            host_group_counts: None,
            job_placement: PartitionJobPlacement::default(),
            created_at_ms: None,
            updated_at_ms: None,
            card_updated_at_ms: None,
            last_prompt_at_ms: None,
            unsettled_at_ms: None,
            active_run_started_at_ms: None,
            workspace_root: None,
            cwd: String::new(),
            worktree_path: None,
            has_checkout_report: false,
            checkout_main_root: None,
            repository_key: None,
            root_commit_sha: None,
            latest_user_message_ms: None,
            has_message_search_match: false,
        }
    }
}

fn default_organized_parent_mode() -> OrganizedParentMode {
    OrganizedParentMode::Unspecified
}

impl PartitionThreadInput {
    /// Projects this thread into a [`BotVisibilityThread`] using explicit `now_ms`.
    pub fn to_bot_visibility(&self, now_ms: i64) -> BotVisibilityThread {
        let is_snoozed = self.supports_snooze
            && !self.raised_hand_while_snoozed
            && self.snoozed_until_ms.is_some_and(|until| until > now_ms);
        BotVisibilityThread {
            id: self.id.clone(),
            machine_id: self.machine_id.clone(),
            is_archived: self.is_archived,
            is_pinned: self.is_pinned,
            is_snoozed,
            side_chat_of_thread_id: self.side_chat_of_thread_id.clone(),
            parent_thread_id: self.parent_thread_id.clone(),
            lineage_parent_thread_id: self.lineage_parent_thread_id.clone(),
            lineage_relationship: self.lineage_relationship.clone(),
            launch_origin: self.launch_origin.clone(),
            launched_by: self.launched_by.clone(),
            bot_session: self.bot_session,
            bot_work_kind: self.bot_work_kind.clone(),
            bot_id: self.bot_id.clone(),
            is_hidden_bot_observation: self.is_hidden_bot_observation,
            status: self.status,
            is_working: self.is_working,
            is_waiting: self.is_waiting,
            active_run_started_at_ms: self.active_run_started_at_ms,
            updated_at_ms: self.updated_at_ms,
            last_prompt_at_ms: self.last_prompt_at_ms,
        }
    }

    pub(crate) fn section_checkout(&self) -> SectionCheckout {
        if !self.has_checkout_report {
            SectionCheckout::NotReported
        } else if let Some(root) = self.checkout_main_root.as_deref().filter(|r| !r.is_empty()) {
            SectionCheckout::MainRoot(root.to_owned())
        } else {
            SectionCheckout::OutsideRepository
        }
    }
}

/// Shelf visibility and sort preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionShelfPreferences {
    pub working_shelf_enabled: bool,
    pub working_shelf_expanded: bool,
    pub snoozed_shelf_expanded: bool,
    pub settled_shelf_expanded: bool,
    #[serde(with = "super::partition_serde::thread_order_serde")]
    pub sort: ThreadOrder,
}

impl Default for PartitionShelfPreferences {
    fn default() -> Self {
        Self {
            working_shelf_enabled: true,
            working_shelf_expanded: false,
            snoozed_shelf_expanded: false,
            settled_shelf_expanded: false,
            sort: ThreadOrder::LastActivity,
        }
    }
}

/// The project filter key of one project, so a project without a listed thread stays in a filtered view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionProjectFilterKey {
    pub machine_id: String,
    pub project_id: String,
    pub key: String,
}

/// Project-view state passed into `partition_thread_list_v2` when listing threads by project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartitionProjectViewInput {
    pub home_id: Option<String>,
    pub projects: Vec<SectionProject>,
    pub machines: Vec<SectionMachine>,
    /// `None` until the user (or the `3`/`30` rule) collapses a section.
    pub closed_keys: Option<BTreeSet<String>>,
    /// Per-project quiet-row page limits (defaults to [`THREAD_LIST_V2_PREVIEW_COUNT`]).
    pub limits: BTreeMap<String, u32>,
    pub has_unloaded_pages: bool,
    pub fill_groups: Vec<PartitionProjectFillGroup>,
    pub fill_machines: BTreeSet<String>,
    pub fill_top_level_machines: BTreeSet<String>,
    pub fill_is_loading: bool,
    pub project_filter_keys: Vec<PartitionProjectFilterKey>,
}

/// Complete deterministic input to [`super::partition::partition_thread_list_v2`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionInput {
    pub threads: Vec<PartitionThreadInput>,
    pub bots: Vec<BotRosterEntry>,
    pub now_ms: i64,
    pub search_query: String,
    /// The threads are the host's search page, so rows without a match of their own stay after the ranked ones.
    pub keeps_unmatched_search_rows: bool,
    pub machine_id: Option<String>,
    pub project_key: Option<String>,
    /// True when the active machine + project filters have an empty intersection (R5-07).
    pub is_disjoint_scope: bool,
    /// Web/iOS parity: keep active work from other projects listed when filtering by project while browsing.
    pub keep_cross_project_active_work: bool,
    pub preferences: PartitionShelfPreferences,
    pub selected_thread_id: Option<String>,
    /// All thread IDs currently open on screen (kept visible on closed shelves).
    pub on_screen_thread_ids: BTreeSet<String>,
    /// Job-backed thread IDs that already held a list row and keep it while open (opening a
    /// hidden job thread from its job sheet must NOT add it here or create a list row).
    pub kept_job_row_ids: BTreeSet<String>,
    /// Priority holds keyed by thread ID or canonical scope key (`settled_when_held`).
    pub priority_holds: BTreeMap<String, bool>,
    /// Keys explicitly released from Priority holds (e.g. after Mark all as read).
    pub priority_releases: BTreeSet<String>,
    pub hides_goat_bot_threads: bool,
    pub known_bot_session_thread_ids: BTreeSet<String>,
    pub held_bot_thread_ids: BTreeSet<String>,
    pub bots_fold_expanded: bool,
    pub page_limit: u32,
    /// Optional page-1 chronological cap with R5-07 needs-you/running/pinned retention.
    pub page_one_limit: Option<u32>,
    pub launch_pages: BTreeMap<String, LaunchPageMetadata>,
    pub launcher_rollups: BTreeMap<String, LauncherCountRollup>,
    pub project_view: Option<PartitionProjectViewInput>,
    /// Whether external jobs are shown in this scope (when true, `HiddenBehindJob` threads yield to their job row).
    pub shows_jobs: bool,
}

impl Default for PartitionInput {
    fn default() -> Self {
        Self {
            threads: Vec::new(),
            bots: Vec::new(),
            now_ms: 0,
            search_query: String::new(),
            keeps_unmatched_search_rows: true,
            machine_id: None,
            project_key: None,
            is_disjoint_scope: false,
            keep_cross_project_active_work: true,
            preferences: PartitionShelfPreferences::default(),
            selected_thread_id: None,
            on_screen_thread_ids: BTreeSet::new(),
            kept_job_row_ids: BTreeSet::new(),
            priority_holds: BTreeMap::new(),
            priority_releases: BTreeSet::new(),
            hides_goat_bot_threads: true,
            known_bot_session_thread_ids: BTreeSet::new(),
            held_bot_thread_ids: BTreeSet::new(),
            bots_fold_expanded: false,
            page_limit: THREAD_LIST_V2_PREVIEW_COUNT,
            page_one_limit: None,
            launch_pages: BTreeMap::new(),
            launcher_rollups: BTreeMap::new(),
            project_view: None,
            shows_jobs: true,
        }
    }
}

/// Output row model for a thread entry in the partitioned list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionRowModel {
    pub thread_id: String,
    pub section: PartitionSectionKind,
    pub variant: PartitionRowVariant,
    pub effective_status: PartitionThreadStatus,
    pub snoozed: bool,
    pub pinned: bool,
    pub settled: bool,
    pub is_unread: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
    pub depth: u32,
    pub lift: Option<LaunchLift>,
    pub has_launch_group: bool,
    /// 0 needs the person, 1 works, 2 has news or is held. `None` for a row that has no place in Priority.
    pub priority_rank: Option<u8>,
}

/// Output launch group summary row immediately following a coordinator row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionLaunchGroupRow {
    pub parent_id: String,
    pub machine_id: String,
    #[serde(with = "super::partition_serde::group_counts_serde")]
    pub counts: GroupCounts,
}

/// The threads that one listed coordinator started, also when the coordinator itself is folded or has no drawn row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionLaunchGroup {
    pub parent_id: String,
    pub machine_id: String,
    #[serde(with = "super::partition_serde::group_counts_serde")]
    pub counts: GroupCounts,
    pub child_ids: Vec<String>,
}

/// One row of Priority, drawn or behind Show more, with what holds it next time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionPriorityRoot {
    pub thread_id: String,
    pub scope_key: String,
    pub settled: bool,
}

/// Output project header row in project view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionProjectHeader {
    pub key: String,
    /// `None` for the `NoProject` section.
    pub label: Option<String>,
    pub note: Option<String>,
    pub count: u32,
    pub is_at_least: bool,
    #[serde(with = "super::partition_serde::group_counts_serde")]
    pub counts: GroupCounts,
    pub is_expanded: bool,
    #[serde(with = "super::partition_serde::fill_group_id_vec_serde")]
    pub group_ids: Vec<FillGroupId>,
}

/// Paging metadata for a project section's `Show more` / `Show less` row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionProjectPaging {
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

/// Trailing `Show more` / `Show less` row for an expanded project section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionProjectMoreRow {
    pub key: String,
    pub paging: PartitionProjectPaging,
    #[serde(with = "super::partition_serde::fill_group_id_vec_serde")]
    pub group_ids: Vec<FillGroupId>,
}

/// Collapsible `> Bots · N running` header entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionBotsFoldHeader {
    pub count: u32,
    pub running_thread_ids: Vec<String>,
    pub expanded: bool,
}

/// Expanded child row inside `> Bots · N running`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionBotsFoldRow {
    pub thread_id: String,
    pub exact_bot_id: Option<String>,
    pub resolved_bot_id: Option<String>,
    pub resolved_bot_machine_id: Option<String>,
    pub bot_name: String,
}

/// One flat virtualized entry of the partitioned Threads list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PartitionListItem {
    PinnedHeader {
        count: u32,
    },
    BotsFoldHeader(PartitionBotsFoldHeader),
    BotsFoldRow(PartitionBotsFoldRow),
    PriorityHeader {
        count: u32,
        can_mark_all_read: bool,
        can_clear_read: bool,
    },
    ThreadsDivider,
    Row(PartitionRowModel),
    LaunchGroup(PartitionLaunchGroupRow),
    ShelfHeader {
        shelf: PartitionShelfKind,
        count: u32,
        expanded: bool,
    },
    ProjectHeader(PartitionProjectHeader),
    ProjectMore(PartitionProjectMoreRow),
}

/// A coordinator whose host reads its whole group with one call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionReadGroup {
    pub coordinator_id: String,
    /// Its own unread children. The group read covers them, so they are not in `mark_read_thread_ids`.
    pub unseen_child_ids: Vec<String>,
}

/// Action plan for Priority's `Mark all as read` and `Clear read` controls.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionPriorityReadPlan {
    pub mark_read_thread_ids: Vec<String>,
    pub groups: Vec<PartitionReadGroup>,
    pub release_keys: Vec<String>,
    pub row_key_by_thread_id: BTreeMap<String, String>,
}

impl PartitionPriorityReadPlan {
    pub fn has_reads(&self) -> bool {
        !self.mark_read_thread_ids.is_empty() || !self.groups.is_empty()
    }
}

/// Aggregate project-view state returned alongside items.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionProjectsState {
    pub closed_keys: BTreeSet<String>,
    pub shows_failure: bool,
    pub has_more_outside: bool,
}

/// Full deterministic output of [`super::partition::partition_thread_list_v2`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionLayout {
    pub items: Vec<PartitionListItem>,
    pub priority_thread_ids: Vec<String>,
    /// Every row of Priority in order, also those behind Show more. `None` while the list shows no Priority
    /// (a search or the project view), when the holds stay as they are.
    pub every_priority: Option<Vec<PartitionPriorityRoot>>,
    pub launch_groups: Vec<PartitionLaunchGroup>,
    pub working_count: u32,
    pub snoozed_count: u32,
    pub settled_count: u32,
    pub hidden_settled_count: u32,
    pub hidden_idle_count: u32,
    pub idle_count: u32,
    pub has_any_threads: bool,
    pub running_bot_thread_ids: Vec<String>,
    pub folded_unseen_by_parent_id: BTreeMap<String, Vec<String>>,
    pub children_by_parent_id: BTreeMap<String, Vec<String>>,
    pub parent_by_child_id: BTreeMap<String, String>,
    pub lift_by_parent_id: BTreeMap<String, LaunchLift>,
    pub mark_all_read_plan: PartitionPriorityReadPlan,
    pub clear_read_plan: PartitionPriorityReadPlan,
    pub projects_state: Option<PartitionProjectsState>,
}
