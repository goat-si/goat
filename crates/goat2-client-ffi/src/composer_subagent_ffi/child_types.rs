//! UniFFI record/enum bindings for Wave 20-R R-20C.

use std::collections::HashMap;

use goat2_client_core::composer_subagent as core;

// ============================================================================
// R-20C UniFFI Types
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadChildKind {
    Root,
    SideChat,
    Subagent,
    LaunchedSubthread,
}

impl From<core::ThreadChildKind> for FfiThreadChildKind {
    fn from(v: core::ThreadChildKind) -> Self {
        match v {
            core::ThreadChildKind::Root => Self::Root,
            core::ThreadChildKind::SideChat => Self::SideChat,
            core::ThreadChildKind::Subagent => Self::Subagent,
            core::ThreadChildKind::LaunchedSubthread => Self::LaunchedSubthread,
        }
    }
}

impl From<FfiThreadChildKind> for core::ThreadChildKind {
    fn from(v: FfiThreadChildKind) -> Self {
        match v {
            FfiThreadChildKind::Root => Self::Root,
            FfiThreadChildKind::SideChat => Self::SideChat,
            FfiThreadChildKind::Subagent => Self::Subagent,
            FfiThreadChildKind::LaunchedSubthread => Self::LaunchedSubthread,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSubagentOrigin {
    LocalParent,
    LineageSubagent,
    RemoteDelegated,
    ProviderNative,
}

impl From<core::SubagentOrigin> for FfiSubagentOrigin {
    fn from(v: core::SubagentOrigin) -> Self {
        match v {
            core::SubagentOrigin::LocalParent => Self::LocalParent,
            core::SubagentOrigin::LineageSubagent => Self::LineageSubagent,
            core::SubagentOrigin::RemoteDelegated => Self::RemoteDelegated,
            core::SubagentOrigin::ProviderNative => Self::ProviderNative,
        }
    }
}

impl From<FfiSubagentOrigin> for core::SubagentOrigin {
    fn from(v: FfiSubagentOrigin) -> Self {
        match v {
            FfiSubagentOrigin::LocalParent => Self::LocalParent,
            FfiSubagentOrigin::LineageSubagent => Self::LineageSubagent,
            FfiSubagentOrigin::RemoteDelegated => Self::RemoteDelegated,
            FfiSubagentOrigin::ProviderNative => Self::ProviderNative,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOrganizedParentMode {
    Unspecified,
    Detached,
    Parent,
}

impl From<FfiOrganizedParentMode> for core::OrganizedParentMode {
    fn from(v: FfiOrganizedParentMode) -> Self {
        match v {
            FfiOrganizedParentMode::Unspecified => Self::Unspecified,
            FfiOrganizedParentMode::Detached => Self::Detached,
            FfiOrganizedParentMode::Parent => Self::Parent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadChildClassificationInput {
    pub thread_id: String,
    pub parent_thread_id: Option<String>,
    pub lineage_relationship: Option<String>,
    pub side_chat_of: Option<String>,
    pub launched_by_kind: Option<String>,
    pub launched_by_via: Option<String>,
    pub launched_by_thread_id: Option<String>,
    pub launched_by_environment_id: Option<String>,
    pub is_provider_native: bool,
    pub is_pinned: bool,
    pub organized_parent_mode: FfiOrganizedParentMode,
    pub organized_parent_thread_id: Option<String>,
}

impl From<FfiThreadChildClassificationInput> for core::ThreadChildClassificationInput {
    fn from(v: FfiThreadChildClassificationInput) -> Self {
        Self {
            thread_id: v.thread_id,
            parent_thread_id: v.parent_thread_id,
            lineage_relationship: v.lineage_relationship,
            side_chat_of: v.side_chat_of,
            launched_by_kind: v.launched_by_kind,
            launched_by_via: v.launched_by_via,
            launched_by_thread_id: v.launched_by_thread_id,
            launched_by_environment_id: v.launched_by_environment_id,
            is_provider_native: v.is_provider_native,
            is_pinned: v.is_pinned,
            organized_parent_mode: v.organized_parent_mode.into(),
            organized_parent_thread_id: v.organized_parent_thread_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadChildClassification {
    pub kind: FfiThreadChildKind,
    pub subagent_origin: Option<FfiSubagentOrigin>,
    pub is_remote_delegated: bool,
    pub folds_under_launcher_row: bool,
    pub hidden_from_top_level_list: bool,
    pub target_parent_thread_id: Option<String>,
    pub target_parent_environment_id: Option<String>,
}

impl From<core::ThreadChildClassification> for FfiThreadChildClassification {
    fn from(v: core::ThreadChildClassification) -> Self {
        Self {
            kind: v.kind.into(),
            subagent_origin: v.subagent_origin.map(Into::into),
            is_remote_delegated: v.is_remote_delegated,
            folds_under_launcher_row: v.folds_under_launcher_row,
            hidden_from_top_level_list: v.hidden_from_top_level_list,
            target_parent_thread_id: v.target_parent_thread_id,
            target_parent_environment_id: v.target_parent_environment_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLaunchChildState {
    Attention,
    Working,
    Finished,
}

impl From<core::LaunchChildState> for FfiLaunchChildState {
    fn from(v: core::LaunchChildState) -> Self {
        match v {
            core::LaunchChildState::Attention => Self::Attention,
            core::LaunchChildState::Working => Self::Working,
            core::LaunchChildState::Finished => Self::Finished,
        }
    }
}

impl From<FfiLaunchChildState> for core::LaunchChildState {
    fn from(v: FfiLaunchChildState) -> Self {
        match v {
            FfiLaunchChildState::Attention => Self::Attention,
            FfiLaunchChildState::Working => Self::Working,
            FfiLaunchChildState::Finished => Self::Finished,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLaunchLift {
    Approval,
    Input,
    Working,
    Unseen,
}

impl From<core::LaunchLift> for FfiLaunchLift {
    fn from(v: core::LaunchLift) -> Self {
        match v {
            core::LaunchLift::Approval => Self::Approval,
            core::LaunchLift::Input => Self::Input,
            core::LaunchLift::Working => Self::Working,
            core::LaunchLift::Unseen => Self::Unseen,
        }
    }
}

impl From<FfiLaunchLift> for core::LaunchLift {
    fn from(v: FfiLaunchLift) -> Self {
        match v {
            FfiLaunchLift::Approval => Self::Approval,
            FfiLaunchLift::Input => Self::Input,
            FfiLaunchLift::Working => Self::Working,
            FfiLaunchLift::Unseen => Self::Unseen,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadFoldNodeInput {
    pub scoped_id: String,
    pub raw_thread_id: String,
    pub machine_id: String,
    pub classification: FfiThreadChildClassificationInput,
    pub is_archived: bool,
    pub is_snoozed: bool,
    pub is_settled: bool,
    pub has_pending_approval: bool,
    pub has_pending_input: bool,
    pub has_child_attention: bool,
    pub is_running: bool,
    pub is_unread_or_woke: bool,
    pub updated_at_ms: i64,
    pub host_child_running: u32,
    pub host_child_needs_you: u32,
}

impl From<FfiThreadFoldNodeInput> for core::ThreadFoldNodeInput {
    fn from(v: FfiThreadFoldNodeInput) -> Self {
        Self {
            scoped_id: v.scoped_id,
            raw_thread_id: v.raw_thread_id,
            machine_id: v.machine_id,
            classification: v.classification.into(),
            is_archived: v.is_archived,
            is_snoozed: v.is_snoozed,
            is_settled: v.is_settled,
            has_pending_approval: v.has_pending_approval,
            has_pending_input: v.has_pending_input,
            has_child_attention: v.has_child_attention,
            is_running: v.is_running,
            is_unread_or_woke: v.is_unread_or_woke,
            updated_at_ms: v.updated_at_ms,
            host_child_running: v.host_child_running,
            host_child_needs_you: v.host_child_needs_you,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadFoldOptions {
    pub include_active_local_subagents: bool,
    pub max_indent_depth: u32,
}

impl From<FfiThreadFoldOptions> for core::ThreadFoldOptions {
    fn from(v: FfiThreadFoldOptions) -> Self {
        Self {
            include_active_local_subagents: v.include_active_local_subagents,
            max_indent_depth: v.max_indent_depth,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFoldedNestedChild {
    pub scoped_id: String,
    pub parent_scoped_id: String,
    pub root_scoped_id: String,
    pub kind: FfiThreadChildKind,
    pub subagent_origin: Option<FfiSubagentOrigin>,
    pub depth: u32,
    pub visual_indent_depth: u32,
    pub state: FfiLaunchChildState,
    pub lift: Option<FfiLaunchLift>,
}

impl From<core::FoldedNestedChild> for FfiFoldedNestedChild {
    fn from(v: core::FoldedNestedChild) -> Self {
        Self {
            scoped_id: v.scoped_id,
            parent_scoped_id: v.parent_scoped_id,
            root_scoped_id: v.root_scoped_id,
            kind: v.kind.into(),
            subagent_origin: v.subagent_origin.map(Into::into),
            depth: v.depth,
            visual_indent_depth: v.visual_indent_depth,
            state: v.state.into(),
            lift: v.lift.map(Into::into),
        }
    }
}

impl From<FfiFoldedNestedChild> for core::FoldedNestedChild {
    fn from(v: FfiFoldedNestedChild) -> Self {
        Self {
            scoped_id: v.scoped_id,
            parent_scoped_id: v.parent_scoped_id,
            root_scoped_id: v.root_scoped_id,
            kind: v.kind.into(),
            subagent_origin: v.subagent_origin.map(Into::into),
            depth: v.depth,
            visual_indent_depth: v.visual_indent_depth,
            state: v.state.into(),
            lift: v.lift.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMixedFoldSummary {
    pub parent_scoped_id: String,
    pub subthread_count: u32,
    pub subagent_count: u32,
    pub total_count: u32,
    pub running: u32,
    pub needs_you: u32,
    pub unseen: u32,
    pub dots: Vec<FfiLaunchChildState>,
    pub summary_text: String,
}

impl From<core::MixedFoldSummary> for FfiMixedFoldSummary {
    fn from(v: core::MixedFoldSummary) -> Self {
        Self {
            parent_scoped_id: v.parent_scoped_id,
            subthread_count: v.subthread_count,
            subagent_count: v.subagent_count,
            total_count: v.total_count,
            running: v.running,
            needs_you: v.needs_you,
            unseen: v.unseen,
            dots: v.dots.into_iter().map(Into::into).collect(),
            summary_text: v.summary_text,
        }
    }
}

impl From<FfiMixedFoldSummary> for core::MixedFoldSummary {
    fn from(v: FfiMixedFoldSummary) -> Self {
        Self {
            parent_scoped_id: v.parent_scoped_id,
            subthread_count: v.subthread_count,
            subagent_count: v.subagent_count,
            total_count: v.total_count,
            running: v.running,
            needs_you: v.needs_you,
            unseen: v.unseen,
            dots: v.dots.into_iter().map(Into::into).collect(),
            summary_text: v.summary_text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiHostChildCounts {
    pub total: u32,
    pub running: u32,
    pub needs_you: u32,
}

impl From<FfiHostChildCounts> for core::HostChildCounts {
    fn from(v: FfiHostChildCounts) -> Self {
        Self {
            total: v.total,
            running: v.running,
            needs_you: v.needs_you,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadFoldResult {
    pub root_scoped_ids: Vec<String>,
    pub nested_children: Vec<FfiFoldedNestedChild>,
    pub summaries: Vec<FfiMixedFoldSummary>,
    pub state_by_id: HashMap<String, FfiLaunchChildState>,
    pub lift_by_parent_id: HashMap<String, FfiLaunchLift>,
    pub folded_unseen_ids: Vec<String>,
    pub hidden_subagent_ids: Vec<String>,
    pub excluded_ids: Vec<String>,
}

impl From<core::ThreadFoldResult> for FfiThreadFoldResult {
    fn from(v: core::ThreadFoldResult) -> Self {
        Self {
            root_scoped_ids: v.root_scoped_ids,
            nested_children: v.nested_children.into_iter().map(Into::into).collect(),
            summaries: v.summaries.into_iter().map(Into::into).collect(),
            state_by_id: v
                .state_by_id
                .into_iter()
                .map(|(k, s)| (k, s.into()))
                .collect(),
            lift_by_parent_id: v
                .lift_by_parent_id
                .into_iter()
                .map(|(k, l)| (k, l.into()))
                .collect(),
            folded_unseen_ids: v.folded_unseen_ids,
            hidden_subagent_ids: v.hidden_subagent_ids,
            excluded_ids: v.excluded_ids,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGoatThreadCallKind {
    Launch,
    CreateMany,
    SshLaunch,
    Task,
    Send,
}

impl From<core::GoatThreadCallKind> for FfiGoatThreadCallKind {
    fn from(v: core::GoatThreadCallKind) -> Self {
        match v {
            core::GoatThreadCallKind::Launch => Self::Launch,
            core::GoatThreadCallKind::CreateMany => Self::CreateMany,
            core::GoatThreadCallKind::SshLaunch => Self::SshLaunch,
            core::GoatThreadCallKind::Task => Self::Task,
            core::GoatThreadCallKind::Send => Self::Send,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTurnThreadCardVia {
    Launch,
    Send,
}

impl From<core::TurnThreadCardVia> for FfiTurnThreadCardVia {
    fn from(v: core::TurnThreadCardVia) -> Self {
        match v {
            core::TurnThreadCardVia::Launch => Self::Launch,
            core::TurnThreadCardVia::Send => Self::Send,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnThreadItemInput {
    pub run_id: Option<String>,
    pub item_id: String,
    pub item_type: String,
    pub status: Option<String>,
    pub tool_name: Option<String>,
    pub input_json: Option<String>,
    pub output_json: Option<String>,
    pub output_omitted: bool,
    pub target_thread_id: Option<String>,
    pub title: Option<String>,
}

impl From<FfiTurnThreadItemInput> for core::TurnThreadItemInput {
    fn from(v: FfiTurnThreadItemInput) -> Self {
        Self {
            run_id: v.run_id,
            item_id: v.item_id,
            item_type: v.item_type,
            status: v.status,
            tool_name: v.tool_name,
            input_json: v.input_json,
            output_json: v.output_json,
            output_omitted: v.output_omitted,
            target_thread_id: v.target_thread_id,
            title: v.title,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnThreadTarget {
    pub run_id: String,
    pub thread_id: String,
    pub title: Option<String>,
    pub via: FfiTurnThreadCardVia,
    pub call_kind: Option<FfiGoatThreadCallKind>,
    pub is_subagent: bool,
    pub host: Option<String>,
    pub node_id: Option<String>,
    pub placed: bool,
    pub source_item_id: Option<String>,
}

impl From<core::TurnThreadTarget> for FfiTurnThreadTarget {
    fn from(v: core::TurnThreadTarget) -> Self {
        Self {
            run_id: v.run_id,
            thread_id: v.thread_id,
            title: v.title,
            via: v.via.into(),
            call_kind: v.call_kind.map(Into::into),
            is_subagent: v.is_subagent,
            host: v.host,
            node_id: v.node_id,
            placed: v.placed,
            source_item_id: v.source_item_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKnownMachineEntry {
    pub node_id: String,
    pub name: String,
}

impl From<FfiKnownMachineEntry> for core::KnownMachineEntry {
    fn from(v: FfiKnownMachineEntry) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnThreadCardLookup {
    pub thread_id: String,
    pub machine_node_id: Option<String>,
    pub machine_name: Option<String>,
    pub ambiguous: bool,
    pub unknown_host: Option<String>,
}

impl From<core::TurnThreadCardLookup> for FfiTurnThreadCardLookup {
    fn from(v: core::TurnThreadCardLookup) -> Self {
        Self {
            thread_id: v.thread_id,
            machine_node_id: v.machine_node_id,
            machine_name: v.machine_name,
            ambiguous: v.ambiguous,
            unknown_host: v.unknown_host,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKeptThreadPlace {
    pub host: Option<String>,
    pub node_id: Option<String>,
}
