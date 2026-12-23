// Parity-Pair: packages/goat2-client/runtime/state/gitActions.ts
//! Which pull request and git actions a person can take now, and why the others are blocked.
//!
//! Pull request rules are ported from `apps/mobile/src/features/pull-requests/pullRequestActions.ts`
//! and git rules from `packages/goat2-client/runtime/state/gitActions.ts`. Reasons are values, so each
//! client words them in its own language.

use goat2_contracts::{
    GitStackedAction, GitStatusResult, MergeCapabilities, PullRequestAction, PullRequestDetail,
    PullRequestMergeMethod, PullRequestMergeability, PullRequestPermissionsResult,
    PullRequestState, PullRequestUpdateMethod,
};
use serde::{Serialize, de::DeserializeOwned};

/// The parts of a pull request's detail and permissions that decide its actions. Action and method
/// lists keep their wire names, so a name from a newer host is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrActionContext {
    pub state: PullRequestState,
    pub is_draft: bool,
    pub mergeability: Option<PullRequestMergeability>,
    /// Merge methods the repository allows; absent allows none.
    pub merge_capabilities: Option<MergeCapabilities>,
    pub provider_actions: Vec<String>,
    pub viewer_actions: Vec<String>,
    pub provider_merge_methods: Vec<String>,
    pub provider_update_methods: Vec<String>,
    pub viewer_update_methods: Vec<String>,
    pub can_delete_branch: bool,
    /// Absent when the provider does not report auto-merge.
    pub auto_merge_enabled: Option<bool>,
    pub workflow_approvals_required: u32,
}

impl PrActionContext {
    pub fn new(detail: &PullRequestDetail, permissions: &PullRequestPermissionsResult) -> Self {
        let provider = &permissions.capabilities;
        let viewer = &permissions.viewer_permissions;
        Self {
            state: detail.summary.state.clone(),
            is_draft: detail.summary.is_draft,
            mergeability: detail.summary.mergeability.clone(),
            merge_capabilities: detail.merge_capabilities.clone(),
            provider_actions: provider.actions.clone(),
            viewer_actions: viewer.actions.clone(),
            provider_merge_methods: provider.merge_methods.clone(),
            provider_update_methods: provider.update_methods.clone().unwrap_or_default(),
            viewer_update_methods: viewer.update_methods.clone().unwrap_or_default(),
            can_delete_branch: provider.delete_branch == Some(true),
            auto_merge_enabled: permissions.auto_merge_enabled,
            workflow_approvals_required: permissions.workflow_approvals_required.unwrap_or(0),
        }
    }
}

/// Why a pull request cannot be merged now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrMergeBlock {
    Merged,
    Closed,
    /// A state this build does not know.
    UnknownState,
    ReadOnlyConnection,
    UnsupportedByProvider,
    NotPermitted,
    Draft,
    Conflicting,
    NoMergeMethod,
}

/// Every action of a pull request, decided at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrActionGates {
    /// Actions the person can take now; empty on a read-only connection.
    pub available_actions: Vec<PullRequestAction>,
    pub merge_methods: Vec<PullRequestMergeMethod>,
    pub update_methods: Vec<PullRequestUpdateMethod>,
    pub merge_block: Option<PrMergeBlock>,
    /// Merge is available and auto-merge is not already waiting to do it.
    pub can_merge_now: bool,
}

fn from_wire<T: DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::from(name)).ok()
}

fn lists<T: Serialize>(names: &[String], value: &T) -> bool {
    serde_json::to_value(value)
        .is_ok_and(|wire| names.iter().any(|name| wire.as_str() == Some(name)))
}

/// Merge methods both the provider and the repository allow, in the provider's order.
pub fn allowed_merge_methods(context: &PrActionContext) -> Vec<PullRequestMergeMethod> {
    let Some(repository) = &context.merge_capabilities else {
        return Vec::new();
    };
    context
        .provider_merge_methods
        .iter()
        .filter_map(|name| from_wire(name))
        .filter(|method| match method {
            PullRequestMergeMethod::Merge => repository.merge,
            PullRequestMergeMethod::Squash => repository.squash,
            PullRequestMergeMethod::Rebase => repository.rebase,
            PullRequestMergeMethod::FastForward => repository.fast_forward == Some(true),
        })
        .collect()
}

/// The merge method to start with: the first allowed of `preferred` (the person's choice, the
/// project default, the last used), then squash, then the provider's first.
pub fn resolve_merge_method(
    context: &PrActionContext,
    preferred: &[PullRequestMergeMethod],
) -> Option<PullRequestMergeMethod> {
    let allowed = allowed_merge_methods(context);
    preferred
        .iter()
        .chain([&PullRequestMergeMethod::Squash])
        .find(|method| allowed.contains(method))
        .or(allowed.first())
        .cloned()
}

/// Branch update methods both the provider and the viewer have.
pub fn allowed_update_methods(context: &PrActionContext) -> Vec<PullRequestUpdateMethod> {
    context
        .provider_update_methods
        .iter()
        .filter(|name| context.viewer_update_methods.contains(name))
        .filter_map(|name| from_wire(name))
        .collect()
}

/// Whether the provider, the viewer's permissions and the pull request's state allow `action`.
pub fn can_perform_pull_request_action(
    context: &PrActionContext,
    action: &PullRequestAction,
) -> bool {
    if !lists(&context.provider_actions, action) || !lists(&context.viewer_actions, action) {
        return false;
    }
    let open = context.state == PullRequestState::Open;
    let ready = open && !context.is_draft;
    match action {
        PullRequestAction::Reopen => context.state == PullRequestState::Closed,
        PullRequestAction::Revert => context.state == PullRequestState::Merged,
        PullRequestAction::DeleteBranch => {
            matches!(
                context.state,
                PullRequestState::Closed | PullRequestState::Merged
            ) && context.can_delete_branch
        }
        PullRequestAction::UpdateBranch => open && !allowed_update_methods(context).is_empty(),
        PullRequestAction::ApproveWorkflows => open && context.workflow_approvals_required > 0,
        PullRequestAction::Ready => open && context.is_draft,
        PullRequestAction::Draft => ready,
        PullRequestAction::Merge => {
            ready
                && context.mergeability != Some(PullRequestMergeability::Conflicting)
                && !allowed_merge_methods(context).is_empty()
        }
        PullRequestAction::EnableAutoMerge => {
            ready
                && context.auto_merge_enabled == Some(false)
                && !allowed_merge_methods(context).is_empty()
        }
        PullRequestAction::DisableAutoMerge => open && context.auto_merge_enabled == Some(true),
        PullRequestAction::Close
        | PullRequestAction::RerunFailedChecks
        | PullRequestAction::CancelWorkflowRun
        | PullRequestAction::DispatchWorkflow
        | PullRequestAction::DismissReview
        | PullRequestAction::RerunAllChecks
        | PullRequestAction::EnqueueMergeQueue
        | PullRequestAction::DequeueMergeQueue
        | PullRequestAction::ApproveDeployment
        | PullRequestAction::RejectDeployment => open,
    }
}

/// The first reason the pull request cannot be merged, or `None` when it can.
pub fn pull_request_merge_block(
    context: &PrActionContext,
    can_write: bool,
) -> Option<PrMergeBlock> {
    let merge = PullRequestAction::Merge;
    match context.state {
        PullRequestState::Merged => return Some(PrMergeBlock::Merged),
        PullRequestState::Closed => return Some(PrMergeBlock::Closed),
        PullRequestState::Unknown(_) => return Some(PrMergeBlock::UnknownState),
        PullRequestState::Open => {}
    }
    if !can_write {
        Some(PrMergeBlock::ReadOnlyConnection)
    } else if !lists(&context.provider_actions, &merge) {
        Some(PrMergeBlock::UnsupportedByProvider)
    } else if !lists(&context.viewer_actions, &merge) {
        Some(PrMergeBlock::NotPermitted)
    } else if context.is_draft {
        Some(PrMergeBlock::Draft)
    } else if context.mergeability == Some(PullRequestMergeability::Conflicting) {
        Some(PrMergeBlock::Conflicting)
    } else if allowed_merge_methods(context).is_empty() {
        Some(PrMergeBlock::NoMergeMethod)
    } else {
        None
    }
}

/// Decide every action of a pull request. `can_write` is whether this connection may change it.
pub fn pull_request_action_gates(context: &PrActionContext, can_write: bool) -> PrActionGates {
    let mut available_actions: Vec<PullRequestAction> = Vec::new();
    if can_write {
        for action in context
            .provider_actions
            .iter()
            .filter_map(|name| from_wire(name))
        {
            if !available_actions.contains(&action)
                && can_perform_pull_request_action(context, &action)
            {
                available_actions.push(action);
            }
        }
    }
    let merge_block = pull_request_merge_block(context, can_write);
    PrActionGates {
        available_actions,
        merge_methods: allowed_merge_methods(context),
        update_methods: allowed_update_methods(context),
        can_merge_now: merge_block.is_none() && context.auto_merge_enabled != Some(true),
        merge_block,
    }
}

/// The parts of a checkout's git status that decide its actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitActionContext {
    /// Source control provider kind; `unknown` cannot open change requests.
    pub provider_kind: Option<String>,
    pub has_branch: bool,
    pub is_default_branch: bool,
    pub has_changes: bool,
    pub has_upstream: bool,
    pub has_origin_remote: bool,
    pub ahead_count: u32,
    pub behind_count: u32,
    pub ahead_of_default_count: u32,
    pub has_open_pull_request: bool,
    /// Another git action is running.
    pub is_busy: bool,
}

impl GitActionContext {
    pub fn new(status: &GitStatusResult, is_busy: bool) -> Self {
        Self {
            provider_kind: status
                .source_control_provider
                .as_ref()
                .map(|provider| provider.kind.clone()),
            has_branch: status.ref_name.is_some(),
            is_default_branch: status.is_default_ref,
            has_changes: status.has_working_tree_changes,
            has_upstream: status.has_upstream,
            has_origin_remote: status.has_primary_remote,
            ahead_count: status.ahead_count,
            behind_count: status.behind_count,
            ahead_of_default_count: status.ahead_of_default_count,
            has_open_pull_request: status
                .pr
                .as_ref()
                .is_some_and(|pr| pr.state == PullRequestState::Open),
            is_busy,
        }
    }

    fn can_create_pull_request(&self) -> bool {
        self.provider_kind.as_deref() != Some("unknown")
    }

    fn has_push_target(&self) -> bool {
        self.has_upstream || self.has_origin_remote
    }

    /// Pushing stops at the push: there is a pull request already, or none can be opened from here.
    fn stops_at_push(&self) -> bool {
        self.has_open_pull_request || self.is_default_branch || !self.can_create_pull_request()
    }
}

/// Why a git action is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitActionBlock {
    Busy,
    CleanWorktree,
    DetachedHead,
    UncommittedChanges,
    BehindUpstream,
    Diverged,
    MissingOrigin,
    NoLocalCommits,
    UnsupportedProvider,
    UpToDate,
}

/// The one action the git button offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitQuickAction {
    Run(GitStackedAction),
    Pull,
    OpenPullRequest,
    Blocked(GitActionBlock),
}

/// Every git action of a checkout, decided at once. An action without a block is available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitActionGates {
    pub commit_block: Option<GitActionBlock>,
    pub push_block: Option<GitActionBlock>,
    /// Blocks opening the existing pull request, or creating one when there is none.
    pub pull_request_block: Option<GitActionBlock>,
    pub quick_action: GitQuickAction,
}

fn push_block(context: &GitActionContext) -> Option<GitActionBlock> {
    if context.is_busy {
        Some(GitActionBlock::Busy)
    } else if !context.has_branch {
        Some(GitActionBlock::DetachedHead)
    } else if context.has_changes {
        Some(GitActionBlock::UncommittedChanges)
    } else if context.behind_count > 0 {
        Some(GitActionBlock::BehindUpstream)
    } else if !context.has_push_target() {
        Some(GitActionBlock::MissingOrigin)
    } else if context.ahead_count == 0 {
        Some(GitActionBlock::NoLocalCommits)
    } else {
        None
    }
}

fn pull_request_block(context: &GitActionContext) -> Option<GitActionBlock> {
    if context.is_busy {
        Some(GitActionBlock::Busy)
    } else if context.has_open_pull_request {
        None
    } else if !context.has_branch {
        Some(GitActionBlock::DetachedHead)
    } else if !context.has_push_target() {
        Some(GitActionBlock::MissingOrigin)
    } else if context.ahead_of_default_count == 0 {
        Some(GitActionBlock::NoLocalCommits)
    } else if context.behind_count > 0 {
        Some(GitActionBlock::BehindUpstream)
    } else if !context.can_create_pull_request() {
        Some(GitActionBlock::UnsupportedProvider)
    } else {
        None
    }
}

fn quick_action(context: &GitActionContext) -> GitQuickAction {
    use GitQuickAction::{Blocked, OpenPullRequest, Pull, Run};
    let ahead = context.ahead_count > 0;
    let behind = context.behind_count > 0;
    let push = || {
        Run(if context.stops_at_push() {
            GitStackedAction::Push
        } else {
            GitStackedAction::CreatePr
        })
    };
    if context.is_busy {
        return Blocked(GitActionBlock::Busy);
    }
    if !context.has_branch {
        return Blocked(GitActionBlock::DetachedHead);
    }
    if context.has_changes {
        return Run(if behind || !context.has_push_target() {
            GitStackedAction::Commit
        } else if context.stops_at_push() {
            GitStackedAction::CommitPush
        } else {
            GitStackedAction::CommitPushPr
        });
    }
    if !context.has_upstream {
        return if context.has_open_pull_request && !ahead {
            OpenPullRequest
        } else if !context.has_origin_remote {
            Blocked(GitActionBlock::MissingOrigin)
        } else if ahead {
            push()
        } else {
            Blocked(GitActionBlock::NoLocalCommits)
        };
    }
    match (ahead, behind) {
        (true, true) => Blocked(GitActionBlock::Diverged),
        (false, true) => Pull,
        (true, false) => push(),
        (false, false) if context.has_open_pull_request => OpenPullRequest,
        (false, false) if context.ahead_of_default_count > 0 && !context.stops_at_push() => {
            Run(GitStackedAction::CreatePr)
        }
        (false, false) => Blocked(GitActionBlock::UpToDate),
    }
}

/// Decide every git action of a checkout.
pub fn git_action_gates(context: &GitActionContext) -> GitActionGates {
    GitActionGates {
        commit_block: if context.is_busy {
            Some(GitActionBlock::Busy)
        } else if !context.has_changes {
            Some(GitActionBlock::CleanWorktree)
        } else {
            None
        },
        push_block: push_block(context),
        pull_request_block: pull_request_block(context),
        quick_action: quick_action(context),
    }
}

/// Whether `action` needs a confirmation because it publishes the default branch.
pub fn requires_default_branch_confirmation(
    action: GitStackedAction,
    is_default_branch: bool,
) -> bool {
    is_default_branch && action != GitStackedAction::Commit
}
