//! R-20C: Canonical Subagent vs Launched-Subthread classifier, nested child tree fold,
//! mixed fold summary counts, and `TurnThreadCards` target extraction & placement.
//!
//! Mirrors Desktop (`apps/web/src/sidebar/cardShell.ts`, `launchFoldFamilies.ts`,
//! `state/turnThreadCardPlace.ts`) and RN (`packages/shared/src/turnThreadTargets.ts`,
//! `apps/mobile/src/features/threads/turnThreadCards.logic.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Maximum visual indentation depth for nested thread folds (Desktop `subagentVsLaunchFold.test.tsx`).
pub const DEFAULT_MAX_INDENT_DEPTH: u32 = 4;
/// Maximum status dots rendered in a fold disclosure header.
pub const MAX_FOLD_STATUS_DOTS: usize = 8;

/// Canonical relationship of a thread/card in the hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadChildKind {
    Root,
    SideChat,
    Subagent,
    LaunchedSubthread,
}

/// Specific provenance when a thread is classified as [`ThreadChildKind::Subagent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentOrigin {
    LocalParent,
    LineageSubagent,
    RemoteDelegated,
    ProviderNative,
}

/// Explicit sidebar organization override (`organizedParentThreadId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizedParentMode {
    Unspecified,
    Detached,
    Parent,
}

/// Input fields used to classify a single thread/card as `Subagent`, `LaunchedSubthread`,
/// `SideChat`, or `Root`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChildClassificationInput {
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
    pub organized_parent_mode: OrganizedParentMode,
    pub organized_parent_thread_id: Option<String>,
}

/// Output of [`classify_thread_child`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChildClassification {
    pub kind: ThreadChildKind,
    pub subagent_origin: Option<SubagentOrigin>,
    /// True when the card is a remote `delegate_task` launch (`parent == null && via == delegate_task`).
    pub is_remote_delegated: bool,
    /// True when this card folds under a launcher/parent row in the main Threads list by default
    /// (launched subthreads, remote delegated tasks, and manual `organizedParent` attachments,
    /// unless pinned or explicitly detached).
    pub folds_under_launcher_row: bool,
    /// True when this card is hidden from the top-level sidebar list (side chats and local/native subagents).
    pub hidden_from_top_level_list: bool,
    /// Canonical raw target parent/launcher thread id, when any.
    pub target_parent_thread_id: Option<String>,
    /// Optional target environment/machine hint for the parent/launcher.
    pub target_parent_environment_id: Option<String>,
}

/// Visual status dot for a folded child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchChildState {
    Attention,
    Working,
    Finished,
}

/// Priority lift propagated up from a folded child to its parent row (`Approval > Input > Working > Unseen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchLift {
    Approval,
    Input,
    Working,
    Unseen,
}

/// One node in the thread list fold input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFoldNodeInput {
    pub scoped_id: String,
    pub raw_thread_id: String,
    pub machine_id: String,
    pub classification: ThreadChildClassificationInput,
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

/// Options controlling nested tree folding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFoldOptions {
    /// When true, active local `parent.threadId` subagents fold visibly under their parent row
    /// (matching iOS `isActiveLocalSubagent`); idle local subagents stay hidden while still
    /// bridging launched descendants up to the parent.
    pub include_active_local_subagents: bool,
    /// Cap on visual indentation depth (defaults to [`DEFAULT_MAX_INDENT_DEPTH`] = 4).
    pub max_indent_depth: u32,
}

impl Default for ThreadFoldOptions {
    fn default() -> Self {
        Self {
            include_active_local_subagents: false,
            max_indent_depth: DEFAULT_MAX_INDENT_DEPTH,
        }
    }
}

/// One folded descendant entry in deterministic pre-order traversal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldedNestedChild {
    pub scoped_id: String,
    pub parent_scoped_id: String,
    pub root_scoped_id: String,
    pub kind: ThreadChildKind,
    pub subagent_origin: Option<SubagentOrigin>,
    pub depth: u32,
    pub visual_indent_depth: u32,
    pub state: LaunchChildState,
    pub lift: Option<LaunchLift>,
}

/// Mixed fold summary counts for a single parent row (separating launched subthreads from subagents).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MixedFoldSummary {
    pub parent_scoped_id: String,
    pub subthread_count: u32,
    pub subagent_count: u32,
    pub total_count: u32,
    pub running: u32,
    pub needs_you: u32,
    pub unseen: u32,
    pub dots: Vec<LaunchChildState>,
    pub summary_text: String,
}

/// Host-authoritative child counts (`ThreadCard.children`) used to roll up unloaded children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostChildCounts {
    pub total: u32,
    pub running: u32,
    pub needs_you: u32,
}

/// Children of one launcher that keep a top-level row of their own. Host and SQLite counts still hold them, so a
/// launcher's group subtracts them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchUnfoldedSummary {
    pub parent_scoped_id: String,
    pub total: u32,
    pub running: u32,
    pub attention: u32,
}

/// A child that would fold under its parent but keeps its own row, so nothing hides: live work under a snoozed parent,
/// or finished work nobody settled under a settled one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EscapedLaunchChild {
    pub scoped_id: String,
    pub parent_scoped_id: String,
    pub kind: ThreadChildKind,
    pub state: LaunchChildState,
    pub lift: Option<LaunchLift>,
}

/// Full output of [`fold_nested_thread_tree`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFoldResult {
    /// Ordered top-level root scoped IDs (preserving input order of roots).
    pub root_scoped_ids: Vec<String>,
    /// All folded descendants in deterministic pre-order (each parent's siblings sorted by
    /// Attention -> Working -> Finished, newest `updated_at_ms` first).
    pub nested_children: Vec<FoldedNestedChild>,
    /// Mixed fold summaries keyed by parent scoped ID (sorted deterministically by parent ID).
    pub summaries: Vec<MixedFoldSummary>,
    /// Per-thread resolved [`LaunchChildState`] (`scoped_id -> state`).
    pub state_by_id: BTreeMap<String, LaunchChildState>,
    /// Per-parent lifted urgency from folded descendants (`parent_scoped_id -> lift`).
    pub lift_by_parent_id: BTreeMap<String, LaunchLift>,
    /// Folded child scoped IDs carrying unseen completions.
    pub folded_unseen_ids: Vec<String>,
    /// Hidden subagent scoped IDs (kept out of top-level rows, still bridged for descendants).
    pub hidden_subagent_ids: Vec<String>,
    /// Archived or side-chat scoped IDs excluded from the main thread list.
    pub excluded_ids: Vec<String>,
    /// Every top-level row by the launcher its launch record names: pinned, detached and moved children, escaped ones and
    /// ones on a loop (iOS `unfoldedByParentID`). Sorted by parent ID.
    pub unfolded_by_parent: Vec<LaunchUnfoldedSummary>,
    /// The part of the top-level rows that escaped their parent, by that parent (iOS `unfoldedEscapedByParentID`).
    pub unfolded_escaped_by_parent: Vec<LaunchUnfoldedSummary>,
    /// The escaped children themselves, in input order.
    pub escaped_children: Vec<EscapedLaunchChild>,
}

pub(super) fn trim_opt(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn eq_ignore_ascii(value: Option<&str>, expected: &str) -> bool {
    trim_opt(value).is_some_and(|v| v.eq_ignore_ascii_case(expected))
}

fn is_launcher_kind(value: Option<&str>) -> bool {
    trim_opt(value).is_some_and(|v| v.eq_ignore_ascii_case("launch"))
}

/// Canonical single source of truth classifying every thread/card as:
/// - [`ThreadChildKind::SideChat`] when `side_chat_of` is present
/// - [`ThreadChildKind::Subagent`] when `is_provider_native`, `parent_thread_id`,
///   `lineage_relationship == "subagent"`, or `launched_by_via == "delegate_task"`
/// - [`ThreadChildKind::LaunchedSubthread`] when `launched_by_kind` is `"launch"`/`"promotion"`
///   and `launched_by_via != "delegate_task"` (with non-empty launcher thread id)
/// - [`ThreadChildKind::Root`] otherwise
pub fn classify_thread_child(input: &ThreadChildClassificationInput) -> ThreadChildClassification {
    if let Some(side_parent) = trim_opt(input.side_chat_of.as_deref()) {
        return ThreadChildClassification {
            kind: ThreadChildKind::SideChat,
            subagent_origin: None,
            is_remote_delegated: false,
            folds_under_launcher_row: false,
            hidden_from_top_level_list: true,
            target_parent_thread_id: Some(side_parent.to_owned()),
            target_parent_environment_id: None,
        };
    }

    let direct_parent = trim_opt(input.parent_thread_id.as_deref());
    let launcher_id = trim_opt(input.launched_by_thread_id.as_deref());
    let launcher_env = trim_opt(input.launched_by_environment_id.as_deref());
    let is_delegate_via = eq_ignore_ascii(input.launched_by_via.as_deref(), "delegate_task");
    let is_subagent_lineage = eq_ignore_ascii(input.lineage_relationship.as_deref(), "subagent");
    let launcher_kind_ok = is_launcher_kind(input.launched_by_kind.as_deref());

    // 1. Provider-native subagent.
    if input.is_provider_native {
        return ThreadChildClassification {
            kind: ThreadChildKind::Subagent,
            subagent_origin: Some(SubagentOrigin::ProviderNative),
            is_remote_delegated: false,
            folds_under_launcher_row: false,
            hidden_from_top_level_list: true,
            target_parent_thread_id: direct_parent.or(launcher_id).map(str::to_owned),
            target_parent_environment_id: launcher_env.map(str::to_owned),
        };
    }

    // 2. Direct parent thread (`parent.threadId != null`) -> strictly local Subagent
    //    even if `launchedBy` is also populated (`cardShell.test.ts:42`).
    if let Some(parent_id) = direct_parent {
        return ThreadChildClassification {
            kind: ThreadChildKind::Subagent,
            subagent_origin: Some(SubagentOrigin::LocalParent),
            is_remote_delegated: false,
            folds_under_launcher_row: false,
            hidden_from_top_level_list: true,
            target_parent_thread_id: Some(parent_id.to_owned()),
            target_parent_environment_id: None,
        };
    }

    // 3. Explicit `lineage_relationship == "subagent"` without direct parent.
    if is_subagent_lineage {
        return ThreadChildClassification {
            kind: ThreadChildKind::Subagent,
            subagent_origin: Some(SubagentOrigin::LineageSubagent),
            is_remote_delegated: false,
            folds_under_launcher_row: false,
            hidden_from_top_level_list: true,
            target_parent_thread_id: launcher_id.map(str::to_owned),
            target_parent_environment_id: launcher_env.map(str::to_owned),
        };
    }

    // 4. Delegated subagent (`parent == null && launchedBy.via == "delegate_task"`).
    //    Only remote launches (`kind == "launch"` && `environmentId != null`) fold under their
    //    launcher row (`threadLaunchState.ts:71-84`, `launchFold.test.ts:30`); local parentless
    //    `delegate_task` records stay hidden unless manually attached via `organizedParent`.
    if is_delegate_via {
        let is_remote = launcher_kind_ok && launcher_id.is_some() && launcher_env.is_some();
        let (folds, target_id, target_env) = match input.organized_parent_mode {
            OrganizedParentMode::Detached => (false, None, None),
            OrganizedParentMode::Parent => {
                let manual =
                    trim_opt(input.organized_parent_thread_id.as_deref()).map(str::to_owned);
                (!input.is_pinned && manual.is_some(), manual, None)
            }
            OrganizedParentMode::Unspecified => (
                is_remote && !input.is_pinned,
                launcher_id.map(str::to_owned),
                launcher_env.map(str::to_owned),
            ),
        };
        return ThreadChildClassification {
            kind: ThreadChildKind::Subagent,
            subagent_origin: Some(if is_remote {
                SubagentOrigin::RemoteDelegated
            } else {
                SubagentOrigin::LocalParent
            }),
            is_remote_delegated: is_remote,
            folds_under_launcher_row: folds,
            hidden_from_top_level_list: !is_remote && !folds,
            target_parent_thread_id: target_id,
            target_parent_environment_id: target_env,
        };
    }

    // 5. Launched subthread (`launchedBy.kind == "launch"` and `via != "delegate_task"`).
    //    Promoted threads (`kind == "promotion"`) stay top-level `Root` rows.
    if launcher_kind_ok && let Some(origin_id) = launcher_id {
        let (folds, target_id, target_env) = match input.organized_parent_mode {
            OrganizedParentMode::Detached => (false, None, None),
            OrganizedParentMode::Parent => {
                let manual =
                    trim_opt(input.organized_parent_thread_id.as_deref()).map(str::to_owned);
                (!input.is_pinned && manual.is_some(), manual, None)
            }
            OrganizedParentMode::Unspecified => (
                !input.is_pinned,
                Some(origin_id.to_owned()),
                launcher_env.map(str::to_owned),
            ),
        };
        return ThreadChildClassification {
            kind: ThreadChildKind::LaunchedSubthread,
            subagent_origin: None,
            is_remote_delegated: false,
            folds_under_launcher_row: folds,
            hidden_from_top_level_list: false,
            target_parent_thread_id: target_id,
            target_parent_environment_id: target_env,
        };
    }

    // 6. Top-level root thread (may still have a manual `organizedParent` fold edge).
    let (folds, manual_target) =
        if input.organized_parent_mode == OrganizedParentMode::Parent && !input.is_pinned {
            let target = trim_opt(input.organized_parent_thread_id.as_deref()).map(str::to_owned);
            (target.is_some(), target)
        } else {
            (false, None)
        };
    ThreadChildClassification {
        kind: ThreadChildKind::Root,
        subagent_origin: None,
        is_remote_delegated: false,
        folds_under_launcher_row: folds,
        hidden_from_top_level_list: false,
        target_parent_thread_id: manual_target,
        target_parent_environment_id: None,
    }
}

fn lift_rank(lift: LaunchLift) -> u8 {
    match lift {
        LaunchLift::Approval => 0,
        LaunchLift::Input => 1,
        LaunchLift::Working => 2,
        LaunchLift::Unseen => 3,
    }
}

pub(super) fn more_urgent_lift(a: Option<LaunchLift>, b: Option<LaunchLift>) -> Option<LaunchLift> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(l), Some(r)) => Some(if lift_rank(l) <= lift_rank(r) { l } else { r }),
    }
}

pub(super) fn state_of_lift(lift: Option<LaunchLift>) -> LaunchChildState {
    match lift {
        Some(LaunchLift::Approval | LaunchLift::Input) => LaunchChildState::Attention,
        Some(LaunchLift::Working) => LaunchChildState::Working,
        Some(LaunchLift::Unseen) | None => LaunchChildState::Finished,
    }
}

pub(super) fn child_state_sort_rank(state: LaunchChildState) -> u8 {
    match state {
        LaunchChildState::Attention => 0,
        LaunchChildState::Working => 1,
        LaunchChildState::Finished => 2,
    }
}

pub(super) fn stays_folded_under_launcher(
    child_lift: Option<LaunchLift>,
    child_settled: bool,
    launcher_snoozed: bool,
    launcher_settled: bool,
) -> bool {
    if child_lift.is_some() && launcher_snoozed {
        return false;
    }
    let finished = matches!(child_lift, None | Some(LaunchLift::Unseen));
    !(finished && launcher_settled && !child_settled)
}

pub(super) fn is_active_local_subagent(
    node: &ThreadFoldNodeInput,
    class: &ThreadChildClassification,
) -> bool {
    class.kind == ThreadChildKind::Subagent
        && class.subagent_origin == Some(SubagentOrigin::LocalParent)
        && (node.has_pending_approval
            || node.has_pending_input
            || node.has_child_attention
            || node.is_running
            || node.host_child_running > 0
            || node.host_child_needs_you > 0)
}

pub(super) fn own_lift(node: &ThreadFoldNodeInput, can_fold: bool) -> Option<LaunchLift> {
    if node.has_pending_approval {
        return Some(LaunchLift::Approval);
    }
    if node.has_pending_input {
        return Some(LaunchLift::Input);
    }
    if node.has_child_attention || node.host_child_needs_you > 0 {
        return Some(LaunchLift::Approval);
    }
    if node.is_running || node.host_child_running > 0 {
        return Some(LaunchLift::Working);
    }
    if can_fold && !node.is_snoozed && node.is_unread_or_woke {
        return Some(LaunchLift::Unseen);
    }
    None
}

pub(super) fn machine_raw_key(machine_id: &str, raw_id: &str) -> String {
    format!("{machine_id}\0{raw_id}")
}

/// Formats a canonical mixed fold summary string (`"2 threads · 1 subagent · 1 running · 1 needs you"`).
pub fn format_mixed_fold_summary_text(
    subthread_count: u32,
    subagent_count: u32,
    running: u32,
    needs_you: u32,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    if subthread_count > 0 {
        let noun = if subthread_count == 1 {
            "thread"
        } else {
            "threads"
        };
        parts.push(format!("{subthread_count} {noun}"));
    }
    if subagent_count > 0 {
        let noun = if subagent_count == 1 {
            "subagent"
        } else {
            "subagents"
        };
        parts.push(format!("{subagent_count} {noun}"));
    }
    if parts.is_empty() {
        parts.push("0 threads".to_owned());
    }
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    if needs_you > 0 {
        let verb = if needs_you == 1 { "needs" } else { "need" };
        parts.push(format!("{needs_you} {verb} you"));
    }
    parts.join(" · ")
}

/// Computes a [`MixedFoldSummary`] directly from classified folded child entries.
pub fn summarize_mixed_fold(
    parent_scoped_id: &str,
    children: &[FoldedNestedChild],
) -> MixedFoldSummary {
    let mut subthread_count = 0u32;
    let mut subagent_count = 0u32;
    let mut running = 0u32;
    let mut needs_you = 0u32;
    let mut unseen = 0u32;
    let mut dots = Vec::with_capacity(children.len().min(MAX_FOLD_STATUS_DOTS));

    for child in children {
        match child.kind {
            ThreadChildKind::Subagent => subagent_count = subagent_count.saturating_add(1),
            ThreadChildKind::LaunchedSubthread | ThreadChildKind::Root => {
                subthread_count = subthread_count.saturating_add(1);
            }
            ThreadChildKind::SideChat => continue,
        }
        match child.state {
            LaunchChildState::Attention => needs_you = needs_you.saturating_add(1),
            LaunchChildState::Working => running = running.saturating_add(1),
            LaunchChildState::Finished => {
                if child.lift == Some(LaunchLift::Unseen) {
                    unseen = unseen.saturating_add(1);
                }
            }
        }
        if dots.len() < MAX_FOLD_STATUS_DOTS {
            dots.push(child.state);
        }
    }

    let total_count = subthread_count.saturating_add(subagent_count);
    let summary_text =
        format_mixed_fold_summary_text(subthread_count, subagent_count, running, needs_you);
    MixedFoldSummary {
        parent_scoped_id: parent_scoped_id.to_owned(),
        subthread_count,
        subagent_count,
        total_count,
        running,
        needs_you,
        unseen,
        dots,
        summary_text,
    }
}

/// Rolls up host-authoritative [`HostChildCounts`] into a [`MixedFoldSummary`] when host pagination
/// omitted unloaded children (never double-counting and clamping dots to `total_count`).
pub fn summarize_mixed_fold_with_host_counts(
    base: &MixedFoldSummary,
    host_counts: HostChildCounts,
) -> MixedFoldSummary {
    let total_count = base.total_count.max(host_counts.total);
    let extra = total_count.saturating_sub(base.total_count);
    let subthread_count = base.subthread_count.saturating_add(extra);
    let subagent_count = base.subagent_count;
    let needs_you = base.needs_you.max(host_counts.needs_you).min(total_count);
    let running = base
        .running
        .max(host_counts.running)
        .min(total_count.saturating_sub(needs_you));

    let dots = if total_count == base.total_count
        && running == base.running
        && needs_you == base.needs_you
        && !base.dots.is_empty()
    {
        base.dots.clone()
    } else {
        let cap = (total_count as usize).min(MAX_FOLD_STATUS_DOTS);
        let att_dots = (needs_you as usize).min(cap);
        let run_dots = (running as usize).min(cap.saturating_sub(att_dots));
        let fin_dots = cap.saturating_sub(att_dots + run_dots);
        let mut out = Vec::with_capacity(cap);
        out.extend(std::iter::repeat_n(LaunchChildState::Attention, att_dots));
        out.extend(std::iter::repeat_n(LaunchChildState::Working, run_dots));
        out.extend(std::iter::repeat_n(LaunchChildState::Finished, fin_dots));
        out
    };

    let summary_text =
        format_mixed_fold_summary_text(subthread_count, subagent_count, running, needs_you);
    MixedFoldSummary {
        parent_scoped_id: base.parent_scoped_id.clone(),
        subthread_count,
        subagent_count,
        total_count,
        running,
        needs_you,
        unseen: base.unseen,
        dots,
        summary_text,
    }
}

/// [`summarize_mixed_fold_with_host_counts`] for counts that also hold children with a row of their own: takes
/// `unfolded` out first. Pass the `unfolded_by_parent` entry for counts that include pinned and detached children, and the
/// `unfolded_escaped_by_parent` entry for counts that already leave those out.
pub fn summarize_mixed_fold_with_unfolded(
    base: &MixedFoldSummary,
    host_counts: HostChildCounts,
    unfolded: &LaunchUnfoldedSummary,
) -> MixedFoldSummary {
    let folded = HostChildCounts {
        total: host_counts.total.saturating_sub(unfolded.total),
        running: host_counts.running.saturating_sub(unfolded.running),
        needs_you: host_counts.needs_you.saturating_sub(unfolded.attention),
    };
    summarize_mixed_fold_with_host_counts(base, folded)
}
