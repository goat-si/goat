//! UniFFI handle and free functions for `goat2_client_core::domains::prs`: the store, forge links, the
//! list search grammar, pull request and git action gates, and the checks rollup.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use goat2_client_core::domains::prs::{
    self, ForgeUrlError, GitActionBlock, GitActionContext, GitQuickAction, PrActionContext,
    PrActionGates, PrChecksFilter, PrDraftFilter, PrListFilters, PrMergeBlock, PrReviewFilter,
    PrStore,
};
use goat2_contracts::{
    GitStackedAction, MergeCapabilities, PullRequestAction, PullRequestCheck,
    PullRequestChecksState, PullRequestMergeMethod, PullRequestUpdateMethod,
};
use serde::de::DeserializeOwned;

use super::prs_types::{
    FfiPrChangeBatch, FfiPrCheckRollup, FfiPrCheckRun, FfiPrDetail, FfiPrDetailInput, FfiPrFilter,
    FfiPrMergeableState, FfiPrReviewComment, FfiPrSnapshot, FfiPrSummary,
};
use super::wake::{GuardedStore, MvpChangeListener, MvpDomainError, MvpDomainKind, WakeableStore};

impl WakeableStore for PrStore {
    fn revision(&self) -> u64 {
        self.revision()
    }

    fn pending_changes(&self) -> u64 {
        self.pending_changes()
    }
}

/// Panic-contained, lock-safe UniFFI handle wrapping [`PrStore`].
#[derive(uniffi::Object)]
pub struct PrStoreHandle {
    inner: GuardedStore<PrStore>,
}

#[uniffi::export]
impl PrStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: GuardedStore::new(MvpDomainKind::Prs, PrStore::new()),
        })
    }

    pub fn upsert_pr(&self, input: FfiPrDetailInput) -> Result<FfiPrDetail, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_pr(input.into())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn upsert_checks(
        &self,
        pr_id: String,
        expected_head_sha: String,
        checks: Vec<FfiPrCheckRun>,
    ) -> Result<FfiPrCheckRollup, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_checks(
                    &pr_id,
                    &expected_head_sha,
                    checks.into_iter().map(Into::into).collect(),
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn upsert_review_comments(
        &self,
        pr_id: String,
        comments: Vec<FfiPrReviewComment>,
    ) -> Result<u32, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_review_comments(&pr_id, comments.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn set_mergeable_state(
        &self,
        pr_id: String,
        expected_head_sha: String,
        mergeable: FfiPrMergeableState,
    ) -> Result<(), MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_mergeable_state(&pr_id, &expected_head_sha, mergeable.into())
                .map_err(Into::into)
        })
    }

    pub fn set_watched(&self, pr_id: String, watched: bool) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| store.set_watched(&pr_id, watched).map_err(Into::into))
    }

    pub fn remove_pr(&self, pr_id: String) -> Result<bool, MvpDomainError> {
        self.inner.mutate(|store| Ok(store.remove_pr(&pr_id)))
    }

    pub fn set_filter(&self, filter: FfiPrFilter) -> Result<Vec<FfiPrSummary>, MvpDomainError> {
        self.inner.mutate(|store| {
            Ok(store
                .set_filter(filter.into())
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn filtered_list(&self, filter: FfiPrFilter) -> Result<Vec<FfiPrSummary>, MvpDomainError> {
        self.inner.read(|store| {
            Ok(store
                .filtered_list(&filter.into())
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn detail(&self, pr_id: String) -> Result<FfiPrDetail, MvpDomainError> {
        self.inner
            .read(|store| store.detail(&pr_id).map(Into::into).map_err(Into::into))
    }

    pub fn snapshot(&self) -> Result<FfiPrSnapshot, MvpDomainError> {
        self.inner.read(|store| Ok(store.snapshot().into()))
    }

    pub fn revision(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.revision()))
    }

    pub fn pending_changes(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.pending_changes()))
    }

    pub fn drain_changes(&self, byte_budget: u64) -> Result<FfiPrChangeBatch, MvpDomainError> {
        self.inner.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn subscribe(&self, listener: Arc<dyn MvpChangeListener>) -> Result<u64, MvpDomainError> {
        self.inner.subscribe(listener)
    }

    pub fn unsubscribe(&self, listener_id: u64) -> bool {
        self.inner.unsubscribe(listener_id)
    }

    pub fn listener_failures(&self) -> u64 {
        self.inner.listener_failures()
    }
}

/// Defines a UniFFI enum with the same variants as a contract or client-core enum, and both
/// conversions. The matches are exhaustive, so a new variant fails to compile here.
macro_rules! mirror_enum {
    ($(#[$meta:meta])* $name:ident = $core:ty { $($variant:ident),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
        pub enum $name { $($variant),* }

        impl From<$name> for $core {
            fn from(value: $name) -> Self {
                match value { $($name::$variant => Self::$variant),* }
            }
        }

        impl From<$core> for $name {
            fn from(value: $core) -> Self {
                match value { $(<$core>::$variant => Self::$variant),* }
            }
        }
    };
}

fn into_all<T, U: From<T>>(values: Vec<T>) -> Vec<U> {
    values.into_iter().map(Into::into).collect()
}

/// An open contract enum from its wire name; a name from a newer host becomes `Unknown`.
fn wire_enum<T: DeserializeOwned>(field: &str, name: String) -> Result<T, MvpDomainError> {
    serde_json::from_value(serde_json::Value::String(name)).map_err(|_| {
        MvpDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "not a known value".to_owned(),
        }
    })
}

/// Runs a free function without letting a panic cross the FFI boundary.
fn contained<T>(run: impl FnOnce() -> Result<T, MvpDomainError>) -> Result<T, MvpDomainError> {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        Err(MvpDomainError::OperationFailed {
            reason: "pull request operation panicked".to_owned(),
        })
    })
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

/// A pull request or issue a link names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiForgeLink {
    /// The forge host in lower case, with a port when the link has one.
    pub host: String,
    /// `owner/name`, or a GitLab `group/subgroup/name`.
    pub repository: String,
    pub number: u32,
    pub canonical_url: String,
}

fn invalid_link(error: ForgeUrlError) -> MvpDomainError {
    MvpDomainError::InvalidInput {
        field: "url".to_owned(),
        reason: error.to_string(),
    }
}

/// Read a pull or merge request link of GitHub, GitLab, Gitea/Forgejo or Bitbucket.
#[uniffi::export]
pub fn parse_pull_request_link(url: String) -> Result<FfiForgeLink, MvpDomainError> {
    contained(|| {
        let link = prs::parse_pull_request_url(&url).map_err(invalid_link)?;
        Ok(FfiForgeLink {
            host: link.reference.host,
            repository: link.reference.repository,
            number: link.reference.number.get(),
            canonical_url: link.canonical_url,
        })
    })
}

/// Read an issue link of GitHub, GitLab, Gitea/Forgejo or Bitbucket.
#[uniffi::export]
pub fn parse_issue_link(url: String) -> Result<FfiForgeLink, MvpDomainError> {
    contained(|| {
        let link = prs::parse_issue_url(&url).map_err(invalid_link)?;
        Ok(FfiForgeLink {
            host: link.reference.host,
            repository: link.reference.repository,
            number: link.reference.number.get(),
            canonical_url: link.canonical_url,
        })
    })
}

// ---------------------------------------------------------------------------
// Search grammar
// ---------------------------------------------------------------------------

mirror_enum!(FfiPrDraftFilter = PrDraftFilter { Only, Hide });
// A variant named `None` would read as nil in Swift, where the filter is optional.
mirror_enum!(
    FfiPrReviewFilter = PrReviewFilter {
        Approved,
        ChangesRequested,
        ReviewRequired,
        NoReviews
    }
);
mirror_enum!(FfiPrChecksFilter = PrChecksFilter { Passing, Failing });

/// The filters a typed query or the Filters menu carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrListFilters {
    pub draft: Option<FfiPrDraftFilter>,
    pub review: Option<FfiPrReviewFilter>,
    pub checks: Option<FfiPrChecksFilter>,
    /// A pull request matches when it has at least one label of every group.
    pub labels: Vec<Vec<String>>,
    pub excluded_labels: Vec<String>,
    pub author: Option<String>,
}

impl From<PrListFilters> for FfiPrListFilters {
    fn from(filters: PrListFilters) -> Self {
        Self {
            draft: filters.draft.map(Into::into),
            review: filters.review.map(Into::into),
            checks: filters.checks.map(Into::into),
            labels: filters.labels,
            excluded_labels: filters.excluded_labels,
            author: filters.author,
        }
    }
}

impl From<FfiPrListFilters> for PrListFilters {
    fn from(filters: FfiPrListFilters) -> Self {
        Self {
            draft: filters.draft.map(Into::into),
            review: filters.review.map(Into::into),
            checks: filters.checks.map(Into::into),
            labels: filters.labels,
            excluded_labels: filters.excluded_labels,
            author: filters.author,
        }
    }
}

/// Query text with the filters that go with it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrQuery {
    pub text: String,
    pub filters: FfiPrListFilters,
}

/// A cross-repository search split into its scopes and free text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrSearchText {
    pub query: Option<String>,
    pub repositories: Vec<String>,
    pub organizations: Vec<String>,
}

/// Split a typed list query into free text and the filters its qualifiers name.
#[uniffi::export]
pub fn parse_pull_request_query(query: String) -> Result<FfiPrQuery, MvpDomainError> {
    contained(|| {
        let parsed = prs::parse_pull_request_query(&query);
        Ok(FfiPrQuery {
            text: parsed.text,
            filters: parsed.filters.into(),
        })
    })
}

/// What the Filters menu shows while `query` is typed: its draft, review and checks qualifiers
/// replace the stored values.
#[uniffi::export]
pub fn pull_request_menu_filters(
    query: String,
    menu: FfiPrListFilters,
) -> Result<FfiPrListFilters, MvpDomainError> {
    contained(|| {
        let typed = prs::parse_pull_request_query(&query).filters;
        Ok(prs::pull_request_menu_filters(&typed, &menu.into()).into())
    })
}

/// The query text and stored filters after the menu changes from `menu` to `next`.
#[uniffi::export]
pub fn apply_pull_request_filter_change(
    query: String,
    menu: FfiPrListFilters,
    next: FfiPrListFilters,
) -> Result<FfiPrQuery, MvpDomainError> {
    contained(|| {
        let change = prs::apply_pull_request_filter_change(&query, &menu.into(), &next.into());
        Ok(FfiPrQuery {
            text: change.query,
            filters: change.filters.into(),
        })
    })
}

/// The login an author filter names: `me` and `@me` are the signed-in viewer when known.
#[uniffi::export]
pub fn resolve_pull_request_author(author: String, viewer: Option<String>) -> String {
    prs::resolve_pull_request_author(&author, viewer.as_deref())
}

/// Split a cross-repository search into `repo:`, `org:` or `owner:` scopes and free text.
#[uniffi::export]
pub fn parse_pull_request_search_text(text: String) -> Result<FfiPrSearchText, MvpDomainError> {
    contained(|| {
        let parsed = prs::parse_pull_request_search_text(&text);
        Ok(FfiPrSearchText {
            query: parsed.query,
            repositories: parsed.repositories,
            organizations: parsed.organizations,
        })
    })
}

// ---------------------------------------------------------------------------
// Pull request actions
// ---------------------------------------------------------------------------

mirror_enum!(
    FfiPrAction = PullRequestAction {
        Merge,
        Ready,
        Draft,
        Close,
        Reopen,
        DeleteBranch,
        UpdateBranch,
        EnableAutoMerge,
        DisableAutoMerge,
        Revert,
        ApproveWorkflows,
        RerunFailedChecks,
        CancelWorkflowRun,
        DispatchWorkflow,
        DismissReview,
        RerunAllChecks,
        EnqueueMergeQueue,
        DequeueMergeQueue,
        ApproveDeployment,
        RejectDeployment,
    }
);
mirror_enum!(
    FfiPrMergeMethod = PullRequestMergeMethod {
        Merge,
        Squash,
        Rebase,
        FastForward
    }
);
mirror_enum!(FfiPrUpdateMethod = PullRequestUpdateMethod { Merge, Rebase });
mirror_enum!(
    /// The first reason a pull request cannot be merged.
    FfiPrMergeBlock = PrMergeBlock {
        Merged, Closed, UnknownState, ReadOnlyConnection, UnsupportedByProvider, NotPermitted,
        Draft, Conflicting, NoMergeMethod,
    }
);

/// The merge methods the repository allows (contract `MergeCapabilities`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiMergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
    pub fast_forward: Option<bool>,
}

/// The fields of the host's `PullRequestDetail` and `PullRequestPermissionsResult` that decide a
/// pull request's actions, with states, actions and methods as their wire names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrActionContext {
    pub state: String,
    pub is_draft: bool,
    pub mergeability: Option<String>,
    pub merge_capabilities: Option<FfiMergeCapabilities>,
    /// `capabilities.actions`.
    pub provider_actions: Vec<String>,
    /// `viewerPermissions.actions`.
    pub viewer_actions: Vec<String>,
    /// `capabilities.mergeMethods`.
    pub provider_merge_methods: Vec<String>,
    /// `capabilities.updateMethods`.
    pub provider_update_methods: Vec<String>,
    /// `viewerPermissions.updateMethods`.
    pub viewer_update_methods: Vec<String>,
    /// `capabilities.deleteBranch`.
    pub can_delete_branch: bool,
    pub auto_merge_enabled: Option<bool>,
    pub workflow_approvals_required: u32,
}

impl TryFrom<FfiPrActionContext> for PrActionContext {
    type Error = MvpDomainError;

    fn try_from(context: FfiPrActionContext) -> Result<Self, Self::Error> {
        Ok(Self {
            state: wire_enum("state", context.state)?,
            is_draft: context.is_draft,
            mergeability: context
                .mergeability
                .map(|name| wire_enum("mergeability", name))
                .transpose()?,
            merge_capabilities: context.merge_capabilities.map(|allowed| MergeCapabilities {
                merge: allowed.merge,
                squash: allowed.squash,
                rebase: allowed.rebase,
                fast_forward: allowed.fast_forward,
            }),
            provider_actions: context.provider_actions,
            viewer_actions: context.viewer_actions,
            provider_merge_methods: context.provider_merge_methods,
            provider_update_methods: context.provider_update_methods,
            viewer_update_methods: context.viewer_update_methods,
            can_delete_branch: context.can_delete_branch,
            auto_merge_enabled: context.auto_merge_enabled,
            workflow_approvals_required: context.workflow_approvals_required,
        })
    }
}

/// Every action of a pull request, decided at once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrActionGates {
    /// Actions the person can take now; empty on a read-only connection.
    pub available_actions: Vec<FfiPrAction>,
    pub merge_methods: Vec<FfiPrMergeMethod>,
    pub update_methods: Vec<FfiPrUpdateMethod>,
    pub merge_block: Option<FfiPrMergeBlock>,
    /// Merge is available and auto-merge is not already waiting to do it.
    pub can_merge_now: bool,
}

impl From<PrActionGates> for FfiPrActionGates {
    fn from(gates: PrActionGates) -> Self {
        Self {
            available_actions: into_all(gates.available_actions),
            merge_methods: into_all(gates.merge_methods),
            update_methods: into_all(gates.update_methods),
            merge_block: gates.merge_block.map(Into::into),
            can_merge_now: gates.can_merge_now,
        }
    }
}

/// Decide every action of a pull request. `can_write` is whether this connection may change it.
#[uniffi::export]
pub fn pull_request_action_gates(
    context: FfiPrActionContext,
    can_write: bool,
) -> Result<FfiPrActionGates, MvpDomainError> {
    contained(|| Ok(prs::pull_request_action_gates(&context.try_into()?, can_write).into()))
}

/// The merge method to start with: the first allowed of `preferred` (the person's choice, the
/// project default, the last used), then squash, then the provider's first.
#[uniffi::export]
pub fn resolve_pull_request_merge_method(
    context: FfiPrActionContext,
    preferred: Vec<FfiPrMergeMethod>,
) -> Result<Option<FfiPrMergeMethod>, MvpDomainError> {
    contained(|| {
        let method = prs::resolve_merge_method(&context.try_into()?, &into_all(preferred));
        Ok(method.map(Into::into))
    })
}

// ---------------------------------------------------------------------------
// Git actions
// ---------------------------------------------------------------------------

mirror_enum!(
    FfiGitStackedAction = GitStackedAction {
        Commit,
        Push,
        CreatePr,
        CommitPush,
        CommitPushPr
    }
);
mirror_enum!(
    /// Why a git action is blocked.
    FfiGitActionBlock = GitActionBlock {
        Busy, CleanWorktree, DetachedHead, UncommittedChanges, BehindUpstream, Diverged,
        MissingOrigin, NoLocalCommits, UnsupportedProvider, UpToDate,
    }
);

/// The fields of the host's `GitStatusResult` that decide a checkout's git actions.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitActionContext {
    /// `sourceControlProvider.kind`.
    pub provider_kind: Option<String>,
    /// `refName` is present.
    pub has_branch: bool,
    pub is_default_branch: bool,
    pub has_changes: bool,
    pub has_upstream: bool,
    /// `hasPrimaryRemote`.
    pub has_origin_remote: bool,
    pub ahead_count: u32,
    pub behind_count: u32,
    pub ahead_of_default_count: u32,
    pub has_open_pull_request: bool,
    /// Another git action is running.
    pub is_busy: bool,
}

impl From<FfiGitActionContext> for GitActionContext {
    fn from(context: FfiGitActionContext) -> Self {
        Self {
            provider_kind: context.provider_kind,
            has_branch: context.has_branch,
            is_default_branch: context.is_default_branch,
            has_changes: context.has_changes,
            has_upstream: context.has_upstream,
            has_origin_remote: context.has_origin_remote,
            ahead_count: context.ahead_count,
            behind_count: context.behind_count,
            ahead_of_default_count: context.ahead_of_default_count,
            has_open_pull_request: context.has_open_pull_request,
            is_busy: context.is_busy,
        }
    }
}

/// The one action the git button offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGitQuickAction {
    Run { action: FfiGitStackedAction },
    Pull,
    OpenPullRequest,
    Blocked { reason: FfiGitActionBlock },
}

impl From<GitQuickAction> for FfiGitQuickAction {
    fn from(action: GitQuickAction) -> Self {
        match action {
            GitQuickAction::Run(action) => Self::Run {
                action: action.into(),
            },
            GitQuickAction::Pull => Self::Pull,
            GitQuickAction::OpenPullRequest => Self::OpenPullRequest,
            GitQuickAction::Blocked(reason) => Self::Blocked {
                reason: reason.into(),
            },
        }
    }
}

/// Every git action of a checkout, decided at once. An action without a block is available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitActionGates {
    pub commit_block: Option<FfiGitActionBlock>,
    pub push_block: Option<FfiGitActionBlock>,
    /// Blocks opening the existing pull request, or creating one when there is none.
    pub pull_request_block: Option<FfiGitActionBlock>,
    pub quick_action: FfiGitQuickAction,
}

/// Decide every git action of a checkout.
#[uniffi::export]
pub fn git_action_gates(context: FfiGitActionContext) -> FfiGitActionGates {
    let gates = prs::git_action_gates(&context.into());
    FfiGitActionGates {
        commit_block: gates.commit_block.map(Into::into),
        push_block: gates.push_block.map(Into::into),
        pull_request_block: gates.pull_request_block.map(Into::into),
        quick_action: gates.quick_action.into(),
    }
}

/// Whether `action` needs a confirmation because it publishes the default branch.
#[uniffi::export]
pub fn git_action_needs_default_branch_confirmation(
    action: FfiGitStackedAction,
    is_default_branch: bool,
) -> bool {
    prs::requires_default_branch_confirmation(action.into(), is_default_branch)
}

// ---------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------

/// The one state a checks chip shows (contract `PullRequestChecksState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrChecksState {
    Passing,
    Failing,
    Pending,
}

/// Checks counted by status, with the state a chip shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrChecksRollup {
    /// Absent when nothing passed, failed or waits.
    pub state: Option<FfiPrChecksState>,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub cancelled: u32,
    pub action_required: u32,
    pub pending: u32,
    pub skipped: u32,
    pub neutral: u32,
    /// Checks with a status this build does not know.
    pub unknown: u32,
}

/// Roll up the `status` wire names of a pull request's checks, by the host's own rule.
#[uniffi::export]
pub fn rollup_pull_request_checks(
    statuses: Vec<String>,
) -> Result<FfiPrChecksRollup, MvpDomainError> {
    contained(|| {
        let checks = statuses
            .into_iter()
            .map(|status| {
                Ok(PullRequestCheck {
                    name: String::new(),
                    status: wire_enum("status", status)?,
                    description: None,
                    url: None,
                    required: None,
                    placeholder: None,
                })
            })
            .collect::<Result<Vec<_>, MvpDomainError>>()?;
        let rollup = prs::rollup_pull_request_checks(&checks);
        Ok(FfiPrChecksRollup {
            state: rollup.state.and_then(|state| match state {
                PullRequestChecksState::Passing => Some(FfiPrChecksState::Passing),
                PullRequestChecksState::Failing => Some(FfiPrChecksState::Failing),
                PullRequestChecksState::Pending => Some(FfiPrChecksState::Pending),
                PullRequestChecksState::Unknown(_) => None,
            }),
            total: rollup.total,
            passed: rollup.passed,
            failed: rollup.failed,
            cancelled: rollup.cancelled,
            action_required: rollup.action_required,
            pending: rollup.pending,
            skipped: rollup.skipped,
            neutral: rollup.neutral,
            unknown: rollup.unknown,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn links_cross_the_boundary_with_typed_errors() {
        let pr = parse_pull_request_link("https://github.com/acme/goat/pull/42/files".into());
        assert_eq!(
            pr,
            Ok(FfiForgeLink {
                host: "github.com".into(),
                repository: "acme/goat".into(),
                number: 42,
                canonical_url: "https://github.com/acme/goat/pull/42".into(),
            })
        );
        let issue = parse_issue_link("https://github.com/acme/goat/issues/9".into()).unwrap();
        assert_eq!(issue.number, 9);
        for result in [
            parse_pull_request_link("https://github.com/acme/goat/issues/9".into()),
            parse_issue_link("nope".into()),
        ] {
            assert!(
                matches!(result, Err(MvpDomainError::InvalidInput { ref field, .. }) if field == "url")
            );
        }
    }

    #[test]
    fn query_and_menu_changes_cross_the_boundary() {
        let parsed =
            parse_pull_request_query("fix label:a,b draft:true author:@me".into()).unwrap();
        assert_eq!(parsed.text, "fix");
        assert_eq!(parsed.filters.labels, [["a", "b"]]);
        assert_eq!(parsed.filters.draft, Some(FfiPrDraftFilter::Only));
        assert_eq!(
            resolve_pull_request_author(parsed.filters.author.unwrap(), Some("jun".into())),
            "jun"
        );
        let menu = FfiPrListFilters::default();
        let next = FfiPrListFilters {
            review: Some(FfiPrReviewFilter::NoReviews),
            ..menu.clone()
        };
        let query = String::from("review:approved fix");
        let shown = pull_request_menu_filters(query.clone(), menu.clone()).unwrap();
        assert_eq!(shown.review, Some(FfiPrReviewFilter::Approved));
        let change = apply_pull_request_filter_change(query, menu, next.clone()).unwrap();
        assert_eq!((change.text.as_str(), change.filters), ("fix", next));
        let search = parse_pull_request_search_text("repo:acme/goat org:tools fix".into()).unwrap();
        assert_eq!(search.repositories, ["acme/goat"]);
        assert_eq!(search.organizations, ["tools"]);
        assert_eq!(search.query.as_deref(), Some("fix"));
    }

    #[test]
    fn pull_request_gates_read_wire_names() {
        let context = FfiPrActionContext {
            state: "open".into(),
            is_draft: false,
            mergeability: Some("mergeable".into()),
            merge_capabilities: Some(FfiMergeCapabilities {
                merge: true,
                squash: false,
                rebase: false,
                fast_forward: Some(true),
            }),
            provider_actions: names(&["merge", "close", "from-a-newer-host"]),
            viewer_actions: names(&["merge", "from-a-newer-host"]),
            provider_merge_methods: names(&["fast-forward", "merge"]),
            provider_update_methods: Vec::new(),
            viewer_update_methods: Vec::new(),
            can_delete_branch: false,
            auto_merge_enabled: None,
            workflow_approvals_required: 0,
        };
        let gates = pull_request_action_gates(context.clone(), true).unwrap();
        assert_eq!(gates.available_actions, [FfiPrAction::Merge]);
        assert_eq!(
            gates.merge_methods,
            [FfiPrMergeMethod::FastForward, FfiPrMergeMethod::Merge]
        );
        assert!(gates.can_merge_now);
        assert_eq!(
            resolve_pull_request_merge_method(context.clone(), vec![FfiPrMergeMethod::Merge]),
            Ok(Some(FfiPrMergeMethod::Merge))
        );
        let read_only = pull_request_action_gates(context.clone(), false).unwrap();
        assert_eq!(
            read_only.merge_block,
            Some(FfiPrMergeBlock::ReadOnlyConnection)
        );
        let conflicting = FfiPrActionContext {
            mergeability: Some("conflicting".into()),
            ..context
        };
        let gates = pull_request_action_gates(conflicting, true).unwrap();
        assert_eq!(gates.merge_block, Some(FfiPrMergeBlock::Conflicting));
    }

    #[test]
    fn git_gates_and_checks_cross_the_boundary() {
        let gates = git_action_gates(FfiGitActionContext {
            provider_kind: Some("github".into()),
            has_branch: true,
            is_default_branch: false,
            has_changes: false,
            has_upstream: true,
            has_origin_remote: true,
            ahead_count: 1,
            behind_count: 0,
            ahead_of_default_count: 1,
            has_open_pull_request: false,
            is_busy: false,
        });
        assert_eq!(gates.commit_block, Some(FfiGitActionBlock::CleanWorktree));
        assert_eq!((gates.push_block, gates.pull_request_block), (None, None));
        let action = FfiGitStackedAction::CreatePr;
        assert_eq!(gates.quick_action, FfiGitQuickAction::Run { action });
        assert!(git_action_needs_default_branch_confirmation(action, true));

        let rollup = rollup_pull_request_checks(names(&["success", "action-required"])).unwrap();
        assert_eq!(rollup.state, Some(FfiPrChecksState::Pending));
        assert_eq!((rollup.total, rollup.action_required), (2, 1));
        let newer = rollup_pull_request_checks(names(&["success", "paused"])).unwrap();
        assert_eq!((newer.state, newer.unknown), (None, 1));
    }

    #[test]
    fn a_panic_stays_inside_the_boundary() {
        let result: Result<(), _> = contained(|| panic!("boom"));
        assert!(matches!(
            result,
            Err(MvpDomainError::OperationFailed { .. })
        ));
    }
}
