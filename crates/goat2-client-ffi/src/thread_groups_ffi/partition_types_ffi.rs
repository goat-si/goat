//! UniFFI record and enum definitions for Thread List V2 partitioning, launch-fold grouping,
//! project view blocks, and Priority read plans.

use std::collections::{BTreeMap, BTreeSet};

use goat2_client_core::domains::project_sections as core_ps;
use goat2_client_core::domains::thread_groups as core;

use super::bot_visibility_ffi::{FfiBotLaunchOrigin, FfiBotRosterEntry};
use crate::composer_subagent_ffi::{FfiLaunchLift, FfiOrganizedParentMode};
use crate::project_sections_ffi::{FfiSectionMachine, FfiSectionProject};
use crate::thread_groups_ffi::FfiGroupCounts;
use crate::thread_list_ffi::{FfiFillGroupId, FfiFillState, FfiMainGroupKind, FfiThreadOrder};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListStatus {
    Approval,
    Input,
    Request,
    Working,
    Waiting,
    Failed,
    Limited,
    Ready,
}

impl From<FfiThreadListStatus> for core::PartitionThreadStatus {
    fn from(status: FfiThreadListStatus) -> Self {
        match status {
            FfiThreadListStatus::Approval => Self::Approval,
            FfiThreadListStatus::Input => Self::Input,
            FfiThreadListStatus::Request => Self::Request,
            FfiThreadListStatus::Working => Self::Working,
            FfiThreadListStatus::Waiting => Self::Waiting,
            FfiThreadListStatus::Failed => Self::Failed,
            FfiThreadListStatus::Limited => Self::Limited,
            FfiThreadListStatus::Ready => Self::Ready,
        }
    }
}

impl From<core::PartitionThreadStatus> for FfiThreadListStatus {
    fn from(status: core::PartitionThreadStatus) -> Self {
        match status {
            core::PartitionThreadStatus::Approval => Self::Approval,
            core::PartitionThreadStatus::Input => Self::Input,
            core::PartitionThreadStatus::Request => Self::Request,
            core::PartitionThreadStatus::Working => Self::Working,
            core::PartitionThreadStatus::Waiting => Self::Waiting,
            core::PartitionThreadStatus::Failed => Self::Failed,
            core::PartitionThreadStatus::Limited => Self::Limited,
            core::PartitionThreadStatus::Ready => Self::Ready,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListRowVariant {
    Card,
    Slim,
}

impl From<core::PartitionRowVariant> for FfiThreadListRowVariant {
    fn from(variant: core::PartitionRowVariant) -> Self {
        match variant {
            core::PartitionRowVariant::Card => Self::Card,
            core::PartitionRowVariant::Slim => Self::Slim,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListShelfKind {
    Working,
    Settled,
    Snoozed,
}

impl From<core::PartitionShelfKind> for FfiThreadListShelfKind {
    fn from(shelf: core::PartitionShelfKind) -> Self {
        match shelf {
            core::PartitionShelfKind::Working => Self::Working,
            core::PartitionShelfKind::Settled => Self::Settled,
            core::PartitionShelfKind::Snoozed => Self::Snoozed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListSectionKind {
    Snoozed,
    Pinned,
    Priority,
    Active,
    Working,
    Settled,
}

impl From<core::PartitionSectionKind> for FfiThreadListSectionKind {
    fn from(section: core::PartitionSectionKind) -> Self {
        match section {
            core::PartitionSectionKind::Snoozed => Self::Snoozed,
            core::PartitionSectionKind::Pinned => Self::Pinned,
            core::PartitionSectionKind::Priority => Self::Priority,
            core::PartitionSectionKind::Active => Self::Active,
            core::PartitionSectionKind::Working => Self::Working,
            core::PartitionSectionKind::Settled => Self::Settled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadListJobPlacement {
    OwnRow,
    HiddenBehindJob,
}

impl From<FfiThreadListJobPlacement> for core::PartitionJobPlacement {
    fn from(place: FfiThreadListJobPlacement) -> Self {
        match place {
            FfiThreadListJobPlacement::OwnRow => Self::OwnRow,
            FfiThreadListJobPlacement::HiddenBehindJob => Self::HiddenBehindJob,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLauncherCountRollup {
    pub total_cards: u32,
    pub running_cards: u32,
    pub needs_you_cards: u32,
    pub includes_pinned_or_detached: bool,
}

impl From<FfiLauncherCountRollup> for core::LauncherCountRollup {
    fn from(r: FfiLauncherCountRollup) -> Self {
        core::LauncherCountRollup::clamped(
            r.total_cards,
            r.running_cards,
            r.needs_you_cards,
            r.includes_pinned_or_detached,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLauncherCountRollupEntry {
    pub parent_id: String,
    pub rollup: FfiLauncherCountRollup,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLaunchPageMetadata {
    pub parent_id: String,
    pub machine_id: Option<String>,
    pub unsent: u32,
    pub host_total: Option<u32>,
    pub cross_machine_launch_children: bool,
}

impl From<FfiLaunchPageMetadata> for core::LaunchPageMetadata {
    fn from(p: FfiLaunchPageMetadata) -> Self {
        Self {
            parent_id: p.parent_id,
            machine_id: p.machine_id,
            unsent: p.unsent,
            host_total: p.host_total,
            cross_machine_launch_children: p.cross_machine_launch_children,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiResolvedLauncherChildCounts {
    pub local_total: u32,
    pub host_unsent: u32,
    pub total_count: u32,
}

impl From<core::ResolvedLauncherChildCounts> for FfiResolvedLauncherChildCounts {
    fn from(r: core::ResolvedLauncherChildCounts) -> Self {
        Self {
            local_total: r.local_total,
            host_unsent: r.host_unsent,
            total_count: r.total_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListHoldEntry {
    pub key: String,
    pub settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListKeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListKeyIds {
    pub key: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListParentLift {
    pub parent_id: String,
    pub lift: FfiLaunchLift,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectLimit {
    pub key: String,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListFillGroup {
    pub id: FfiFillGroupId,
    pub machine_id: String,
    pub kind: FfiMainGroupKind,
    pub project_id: Option<String>,
    pub total: u64,
    pub state: FfiFillState,
    pub is_stale: bool,
}

impl From<FfiThreadListFillGroup> for core::PartitionProjectFillGroup {
    fn from(g: FfiThreadListFillGroup) -> Self {
        Self {
            host_id: g.id.host_id,
            node_id: g.id.node_id,
            group_key: g.id.group_key,
            machine_id: g.machine_id,
            kind: match g.kind {
                FfiMainGroupKind::Project => core::PartitionFillGroupKind::Project,
                FfiMainGroupKind::Other => core::PartitionFillGroupKind::Other,
                FfiMainGroupKind::Bot => core::PartitionFillGroupKind::Bot,
                FfiMainGroupKind::OwnerMissing => core::PartitionFillGroupKind::OwnerMissing,
            },
            project_id: g.project_id,
            total: g.total,
            state: match g.state {
                FfiFillState::Open => core::PartitionFillState::Open,
                FfiFillState::Reading => core::PartitionFillState::Reading,
                FfiFillState::Failed => core::PartitionFillState::Failed,
                FfiFillState::Done => core::PartitionFillState::Done,
            },
            is_stale: g.is_stale,
        }
    }
}

/// The project filter key of one project on one machine.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectFilterKey {
    pub machine_id: String,
    pub project_id: String,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListProjectViewInput {
    pub home_id: Option<String>,
    pub projects: Vec<FfiSectionProject>,
    pub machines: Vec<FfiSectionMachine>,
    pub closed_keys: Option<Vec<String>>,
    pub limits: Vec<FfiThreadListProjectLimit>,
    pub has_unloaded_pages: bool,
    pub fill_groups: Vec<FfiThreadListFillGroup>,
    pub fill_machines: Vec<String>,
    pub fill_top_level_machines: Vec<String>,
    pub fill_is_loading: bool,
    pub project_filter_keys: Vec<FfiThreadListProjectFilterKey>,
}

impl From<FfiThreadListProjectViewInput> for core::PartitionProjectViewInput {
    fn from(pv: FfiThreadListProjectViewInput) -> Self {
        Self {
            home_id: pv.home_id,
            projects: pv.projects.into_iter().map(Into::into).collect(),
            machines: pv
                .machines
                .into_iter()
                .map(|m| core_ps::SectionMachine {
                    node_id: m.node_id,
                    name: m.name,
                })
                .collect(),
            closed_keys: pv.closed_keys.map(|keys| keys.into_iter().collect()),
            limits: pv.limits.into_iter().map(|l| (l.key, l.limit)).collect(),
            has_unloaded_pages: pv.has_unloaded_pages,
            fill_groups: pv.fill_groups.into_iter().map(Into::into).collect(),
            fill_machines: pv.fill_machines.into_iter().collect(),
            fill_top_level_machines: pv.fill_top_level_machines.into_iter().collect(),
            fill_is_loading: pv.fill_is_loading,
            project_filter_keys: pv
                .project_filter_keys
                .into_iter()
                .map(|k| core::PartitionProjectFilterKey {
                    machine_id: k.machine_id,
                    project_id: k.project_id,
                    key: k.key,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListShelfPreferences {
    pub working_shelf_enabled: bool,
    pub working_shelf_expanded: bool,
    pub snoozed_shelf_expanded: bool,
    pub settled_shelf_expanded: bool,
    pub sort: FfiThreadOrder,
}

impl From<FfiThreadListShelfPreferences> for core::PartitionShelfPreferences {
    fn from(p: FfiThreadListShelfPreferences) -> Self {
        Self {
            working_shelf_enabled: p.working_shelf_enabled,
            working_shelf_expanded: p.working_shelf_expanded,
            snoozed_shelf_expanded: p.snoozed_shelf_expanded,
            settled_shelf_expanded: p.settled_shelf_expanded,
            sort: p.sort.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListThreadInput {
    pub id: String,
    pub machine_id: String,
    pub machine_name: String,
    pub title: String,
    pub project_id: String,
    pub project_name: String,
    pub project_filter_key: Option<String>,
    pub group_key: Option<String>,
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
    pub organized_parent_mode: FfiOrganizedParentMode,
    pub organized_parent_thread_id: Option<String>,
    pub launch_origin: Option<FfiBotLaunchOrigin>,
    pub launched_by: Option<String>,
    pub launched_by_via: Option<String>,
    pub launched_by_environment_id: Option<String>,
    pub bot_session: bool,
    pub bot_work_kind: Option<String>,
    pub bot_id: Option<String>,
    pub is_hidden_bot_observation: bool,
    pub status: FfiThreadListStatus,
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
    pub keeps_reads: bool,
    pub host_children_total: u32,
    pub host_children_running: u32,
    pub host_children_needs_you: u32,
    pub host_group_counts: Option<FfiGroupCounts>,
    pub job_placement: FfiThreadListJobPlacement,
    pub created_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub card_updated_at_ms: Option<i64>,
    pub last_prompt_at_ms: Option<i64>,
    pub unsettled_at_ms: Option<i64>,
    pub active_run_started_at_ms: Option<i64>,
    pub workspace_root: Option<String>,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub has_checkout_report: bool,
    pub checkout_main_root: Option<String>,
    pub repository_key: Option<String>,
    pub root_commit_sha: Option<String>,
    pub latest_user_message_ms: Option<i64>,
    pub has_message_search_match: bool,
}

impl From<FfiThreadListThreadInput> for core::PartitionThreadInput {
    fn from(t: FfiThreadListThreadInput) -> Self {
        Self {
            id: t.id,
            machine_id: t.machine_id,
            machine_name: t.machine_name,
            title: t.title,
            project_id: t.project_id,
            project_name: t.project_name,
            project_filter_key: t.project_filter_key,
            group_key: t.group_key,
            last_message_preview: t.last_message_preview,
            is_archived: t.is_archived,
            is_pinned: t.is_pinned,
            pin_order_key: t.pin_order_key,
            active_order_key: t.active_order_key,
            side_chat_of_thread_id: t.side_chat_of_thread_id,
            parent_thread_id: t.parent_thread_id,
            lineage_parent_thread_id: t.lineage_parent_thread_id,
            lineage_relationship: t.lineage_relationship,
            is_provider_native: t.is_provider_native,
            organized_parent_mode: t.organized_parent_mode.into(),
            organized_parent_thread_id: t.organized_parent_thread_id,
            launch_origin: t.launch_origin.map(Into::into),
            launched_by: t.launched_by,
            launched_by_via: t.launched_by_via,
            launched_by_environment_id: t.launched_by_environment_id,
            bot_session: t.bot_session,
            bot_work_kind: t.bot_work_kind,
            bot_id: t.bot_id,
            is_hidden_bot_observation: t.is_hidden_bot_observation,
            status: t.status.into(),
            needs_input: t.needs_input,
            has_child_attention: t.has_child_attention,
            is_working: t.is_working,
            is_waiting: t.is_waiting,
            has_queued_send: t.has_queued_send,
            unread_count: t.unread_count,
            is_marked_unread: t.is_marked_unread,
            is_woke: t.is_woke,
            is_kept_active: t.is_kept_active,
            settled: t.settled,
            snoozed_until_ms: t.snoozed_until_ms,
            raised_hand_while_snoozed: t.raised_hand_while_snoozed,
            supports_snooze: t.supports_snooze,
            supports_settlement: t.supports_settlement,
            can_operate: t.can_operate,
            keeps_reads: t.keeps_reads,
            host_children_total: t.host_children_total,
            host_children_running: t.host_children_running,
            host_children_needs_you: t.host_children_needs_you,
            host_group_counts: t.host_group_counts.map(|c| core::GroupCounts {
                total: c.total,
                running: c.running,
                needs_you: c.needs_you,
                unread: c.unread,
            }),
            job_placement: t.job_placement.into(),
            created_at_ms: t.created_at_ms,
            updated_at_ms: t.updated_at_ms,
            card_updated_at_ms: t.card_updated_at_ms,
            last_prompt_at_ms: t.last_prompt_at_ms,
            unsettled_at_ms: t.unsettled_at_ms,
            active_run_started_at_ms: t.active_run_started_at_ms,
            workspace_root: t.workspace_root,
            cwd: t.cwd,
            worktree_path: t.worktree_path,
            has_checkout_report: t.has_checkout_report,
            checkout_main_root: t.checkout_main_root,
            repository_key: t.repository_key,
            root_commit_sha: t.root_commit_sha,
            latest_user_message_ms: t.latest_user_message_ms,
            has_message_search_match: t.has_message_search_match,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListPartitionInput {
    pub threads: Vec<FfiThreadListThreadInput>,
    pub bots: Vec<FfiBotRosterEntry>,
    pub now_ms: i64,
    pub search_query: String,
    pub keeps_unmatched_search_rows: bool,
    pub machine_id: Option<String>,
    pub project_key: Option<String>,
    pub is_disjoint_scope: bool,
    pub keep_cross_project_active_work: bool,
    pub preferences: FfiThreadListShelfPreferences,
    pub selected_thread_id: Option<String>,
    pub on_screen_thread_ids: Vec<String>,
    pub kept_job_row_ids: Vec<String>,
    pub priority_holds: Vec<FfiThreadListHoldEntry>,
    pub priority_releases: Vec<String>,
    pub hides_goat_bot_threads: bool,
    pub known_bot_session_thread_ids: Vec<String>,
    pub held_bot_thread_ids: Vec<String>,
    pub bots_fold_expanded: bool,
    pub page_limit: u32,
    pub page_one_limit: Option<u32>,
    pub launch_pages: Vec<FfiLaunchPageMetadata>,
    pub launcher_rollups: Vec<FfiLauncherCountRollupEntry>,
    pub project_view: Option<FfiThreadListProjectViewInput>,
    pub shows_jobs: bool,
}

impl From<FfiThreadListPartitionInput> for core::PartitionInput {
    fn from(input: FfiThreadListPartitionInput) -> Self {
        let launch_pages: BTreeMap<String, core::LaunchPageMetadata> = input
            .launch_pages
            .into_iter()
            .map(|p| (p.parent_id.clone(), p.into()))
            .collect();
        let launcher_rollups: BTreeMap<String, core::LauncherCountRollup> = input
            .launcher_rollups
            .into_iter()
            .map(|r| (r.parent_id, r.rollup.into()))
            .collect();
        Self {
            threads: input.threads.into_iter().map(Into::into).collect(),
            bots: input.bots.into_iter().map(Into::into).collect(),
            now_ms: input.now_ms,
            search_query: input.search_query,
            keeps_unmatched_search_rows: input.keeps_unmatched_search_rows,
            machine_id: input.machine_id,
            project_key: input.project_key,
            is_disjoint_scope: input.is_disjoint_scope,
            keep_cross_project_active_work: input.keep_cross_project_active_work,
            preferences: input.preferences.into(),
            selected_thread_id: input.selected_thread_id,
            on_screen_thread_ids: input.on_screen_thread_ids.into_iter().collect(),
            kept_job_row_ids: input.kept_job_row_ids.into_iter().collect(),
            priority_holds: input
                .priority_holds
                .into_iter()
                .map(|h| (h.key, h.settled))
                .collect(),
            priority_releases: input.priority_releases.into_iter().collect(),
            hides_goat_bot_threads: input.hides_goat_bot_threads,
            known_bot_session_thread_ids: input
                .known_bot_session_thread_ids
                .into_iter()
                .collect::<BTreeSet<_>>(),
            held_bot_thread_ids: input.held_bot_thread_ids.into_iter().collect(),
            bots_fold_expanded: input.bots_fold_expanded,
            page_limit: input.page_limit,
            page_one_limit: input.page_one_limit,
            launch_pages,
            launcher_rollups,
            project_view: input.project_view.map(Into::into),
            shows_jobs: input.shows_jobs,
        }
    }
}
