//! UniFFI record and enum adapters for `goat2_client_core::domains::prs`.

use goat2_client_core::domains::prs::{
    PrChange, PrChangeBatch, PrCheckConclusion, PrCheckRollup, PrCheckRollupState, PrCheckRun,
    PrCheckStatus, PrDetail, PrDetailInput, PrFilter, PrMergeableState, PrReviewComment,
    PrSnapshot, PrState, PrSummary, PullRequestReviewEvent,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl From<FfiPrState> for PrState {
    fn from(s: FfiPrState) -> Self {
        match s {
            FfiPrState::Open => Self::Open,
            FfiPrState::Draft => Self::Draft,
            FfiPrState::Merged => Self::Merged,
            FfiPrState::Closed => Self::Closed,
        }
    }
}

impl From<PrState> for FfiPrState {
    fn from(s: PrState) -> Self {
        match s {
            PrState::Open => Self::Open,
            PrState::Draft => Self::Draft,
            PrState::Merged => Self::Merged,
            PrState::Closed => Self::Closed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrMergeableState {
    Mergeable,
    Conflicting,
    Behind,
    Blocked,
    Unknown,
}

impl From<FfiPrMergeableState> for PrMergeableState {
    fn from(m: FfiPrMergeableState) -> Self {
        match m {
            FfiPrMergeableState::Mergeable => Self::Mergeable,
            FfiPrMergeableState::Conflicting => Self::Conflicting,
            FfiPrMergeableState::Behind => Self::Behind,
            FfiPrMergeableState::Blocked => Self::Blocked,
            FfiPrMergeableState::Unknown => Self::Unknown,
        }
    }
}

impl From<PrMergeableState> for FfiPrMergeableState {
    fn from(m: PrMergeableState) -> Self {
        match m {
            PrMergeableState::Mergeable => Self::Mergeable,
            PrMergeableState::Conflicting => Self::Conflicting,
            PrMergeableState::Behind => Self::Behind,
            PrMergeableState::Blocked => Self::Blocked,
            PrMergeableState::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrCheckStatus {
    Queued,
    InProgress,
    Completed,
}

impl From<FfiPrCheckStatus> for PrCheckStatus {
    fn from(s: FfiPrCheckStatus) -> Self {
        match s {
            FfiPrCheckStatus::Queued => Self::Queued,
            FfiPrCheckStatus::InProgress => Self::InProgress,
            FfiPrCheckStatus::Completed => Self::Completed,
        }
    }
}

impl From<PrCheckStatus> for FfiPrCheckStatus {
    fn from(s: PrCheckStatus) -> Self {
        match s {
            PrCheckStatus::Queued => Self::Queued,
            PrCheckStatus::InProgress => Self::InProgress,
            PrCheckStatus::Completed => Self::Completed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrCheckConclusion {
    Success,
    Failure,
    Neutral,
    Cancelled,
    TimedOut,
    Skipped,
    ActionRequired,
    Pending,
}

impl From<FfiPrCheckConclusion> for PrCheckConclusion {
    fn from(c: FfiPrCheckConclusion) -> Self {
        match c {
            FfiPrCheckConclusion::Success => Self::Success,
            FfiPrCheckConclusion::Failure => Self::Failure,
            FfiPrCheckConclusion::Neutral => Self::Neutral,
            FfiPrCheckConclusion::Cancelled => Self::Cancelled,
            FfiPrCheckConclusion::TimedOut => Self::TimedOut,
            FfiPrCheckConclusion::Skipped => Self::Skipped,
            FfiPrCheckConclusion::ActionRequired => Self::ActionRequired,
            FfiPrCheckConclusion::Pending => Self::Pending,
        }
    }
}

impl From<PrCheckConclusion> for FfiPrCheckConclusion {
    fn from(c: PrCheckConclusion) -> Self {
        match c {
            PrCheckConclusion::Success => Self::Success,
            PrCheckConclusion::Failure => Self::Failure,
            PrCheckConclusion::Neutral => Self::Neutral,
            PrCheckConclusion::Cancelled => Self::Cancelled,
            PrCheckConclusion::TimedOut => Self::TimedOut,
            PrCheckConclusion::Skipped => Self::Skipped,
            PrCheckConclusion::ActionRequired => Self::ActionRequired,
            PrCheckConclusion::Pending => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrCheckRollupState {
    Empty,
    Passing,
    Pending,
    Failing,
    Cancelled,
}

impl From<PrCheckRollupState> for FfiPrCheckRollupState {
    fn from(s: PrCheckRollupState) -> Self {
        match s {
            PrCheckRollupState::Empty => Self::Empty,
            PrCheckRollupState::Passing => Self::Passing,
            PrCheckRollupState::Pending => Self::Pending,
            PrCheckRollupState::Failing => Self::Failing,
            PrCheckRollupState::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

impl From<FfiPrReviewEvent> for PullRequestReviewEvent {
    fn from(e: FfiPrReviewEvent) -> Self {
        match e {
            FfiPrReviewEvent::Comment => Self::Comment,
            FfiPrReviewEvent::Approve => Self::Approve,
            FfiPrReviewEvent::RequestChanges => Self::RequestChanges,
        }
    }
}

impl From<PullRequestReviewEvent> for FfiPrReviewEvent {
    fn from(e: PullRequestReviewEvent) -> Self {
        match e {
            PullRequestReviewEvent::Comment => Self::Comment,
            PullRequestReviewEvent::Approve => Self::Approve,
            PullRequestReviewEvent::RequestChanges => Self::RequestChanges,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrCheckRun {
    pub check_id: String,
    pub name: String,
    pub status: FfiPrCheckStatus,
    pub conclusion: FfiPrCheckConclusion,
    pub details_url: Option<String>,
    pub updated_at_ms: Option<u64>,
}

impl From<FfiPrCheckRun> for PrCheckRun {
    fn from(c: FfiPrCheckRun) -> Self {
        Self {
            check_id: c.check_id,
            name: c.name,
            status: c.status.into(),
            conclusion: c.conclusion.into(),
            details_url: c.details_url,
            updated_at_ms: c.updated_at_ms,
        }
    }
}

impl From<PrCheckRun> for FfiPrCheckRun {
    fn from(c: PrCheckRun) -> Self {
        Self {
            check_id: c.check_id,
            name: c.name,
            status: c.status.into(),
            conclusion: c.conclusion.into(),
            details_url: c.details_url,
            updated_at_ms: c.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrCheckRollup {
    pub state: FfiPrCheckRollupState,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    pub skipped: u32,
    pub neutral: u32,
    pub cancelled: u32,
}

impl From<PrCheckRollup> for FfiPrCheckRollup {
    fn from(r: PrCheckRollup) -> Self {
        Self {
            state: r.state.into(),
            total: r.total,
            passed: r.passed,
            failed: r.failed,
            pending: r.pending,
            skipped: r.skipped,
            neutral: r.neutral,
            cancelled: r.cancelled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrReviewComment {
    pub comment_id: String,
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub resolved: bool,
    pub created_at_ms: u64,
    pub event: Option<FfiPrReviewEvent>,
}

impl From<FfiPrReviewComment> for PrReviewComment {
    fn from(c: FfiPrReviewComment) -> Self {
        Self {
            comment_id: c.comment_id,
            author: c.author,
            body: c.body,
            path: c.path,
            line: c.line,
            resolved: c.resolved,
            created_at_ms: c.created_at_ms,
            event: c.event.map(Into::into),
        }
    }
}

impl From<PrReviewComment> for FfiPrReviewComment {
    fn from(c: PrReviewComment) -> Self {
        Self {
            comment_id: c.comment_id,
            author: c.author,
            body: c.body,
            path: c.path,
            line: c.line,
            resolved: c.resolved,
            created_at_ms: c.created_at_ms,
            event: c.event.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrSummary {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: FfiPrState,
    pub mergeable: FfiPrMergeableState,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub observed_seq: u64,
    pub watched: bool,
    pub check_rollup: FfiPrCheckRollup,
    pub comment_count: u32,
    pub unresolved_comment_count: u32,
    pub updated_at_ms: u64,
}

impl From<PrSummary> for FfiPrSummary {
    fn from(s: PrSummary) -> Self {
        Self {
            pr_id: s.pr_id,
            repo: s.repo,
            number: s.number,
            title: s.title,
            author: s.author,
            state: s.state.into(),
            mergeable: s.mergeable.into(),
            head_ref: s.head_ref,
            base_ref: s.base_ref,
            head_sha: s.head_sha,
            observed_seq: s.observed_seq,
            watched: s.watched,
            check_rollup: s.check_rollup.into(),
            comment_count: s.comment_count,
            unresolved_comment_count: s.unresolved_comment_count,
            updated_at_ms: s.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrDetail {
    pub summary: FfiPrSummary,
    pub body: String,
    pub url: Option<String>,
    pub checks: Vec<FfiPrCheckRun>,
    pub review_comments: Vec<FfiPrReviewComment>,
}

impl From<PrDetail> for FfiPrDetail {
    fn from(d: PrDetail) -> Self {
        Self {
            summary: d.summary.into(),
            body: d.body,
            url: d.url,
            checks: d.checks.into_iter().map(Into::into).collect(),
            review_comments: d.review_comments.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrDetailInput {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub url: Option<String>,
    pub state: FfiPrState,
    pub mergeable: FfiPrMergeableState,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub observed_seq: u64,
    pub watched: Option<bool>,
    pub checks: Vec<FfiPrCheckRun>,
    pub review_comments: Vec<FfiPrReviewComment>,
    pub updated_at_ms: u64,
}

impl From<FfiPrDetailInput> for PrDetailInput {
    fn from(i: FfiPrDetailInput) -> Self {
        Self {
            pr_id: i.pr_id,
            repo: i.repo,
            number: i.number,
            title: i.title,
            body: i.body,
            author: i.author,
            url: i.url,
            state: i.state.into(),
            mergeable: i.mergeable.into(),
            head_ref: i.head_ref,
            base_ref: i.base_ref,
            head_sha: i.head_sha,
            observed_seq: i.observed_seq,
            watched: i.watched,
            checks: i.checks.into_iter().map(Into::into).collect(),
            review_comments: i.review_comments.into_iter().map(Into::into).collect(),
            updated_at_ms: i.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrFilter {
    pub state: Option<FfiPrState>,
    pub repo: Option<String>,
    pub watched_only: bool,
    pub search_query: Option<String>,
}

impl From<FfiPrFilter> for PrFilter {
    fn from(f: FfiPrFilter) -> Self {
        Self {
            state: f.state.map(Into::into),
            repo: f.repo,
            watched_only: f.watched_only,
            search_query: f.search_query,
        }
    }
}

impl From<PrFilter> for FfiPrFilter {
    fn from(f: PrFilter) -> Self {
        Self {
            state: f.state.map(Into::into),
            repo: f.repo,
            watched_only: f.watched_only,
            search_query: f.search_query,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrSnapshot {
    pub revision: u64,
    pub filter: FfiPrFilter,
    pub total_count: u32,
    pub watched_count: u32,
    pub items: Vec<FfiPrSummary>,
}

impl From<PrSnapshot> for FfiPrSnapshot {
    fn from(s: PrSnapshot) -> Self {
        Self {
            revision: s.revision,
            filter: s.filter.into(),
            total_count: s.total_count,
            watched_count: s.watched_count,
            items: s.items.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrChange {
    PrUpserted {
        pr_id: String,
        repo: String,
        state: FfiPrState,
        mergeable: FfiPrMergeableState,
        rollup_state: FfiPrCheckRollupState,
    },
    ChecksUpdated {
        pr_id: String,
        head_sha: String,
        rollup: FfiPrCheckRollup,
    },
    CommentsUpdated {
        pr_id: String,
        comment_count: u32,
        unresolved_count: u32,
    },
    MergeableChanged {
        pr_id: String,
        head_sha: String,
        mergeable: FfiPrMergeableState,
    },
    WatchChanged {
        pr_id: String,
        watched: bool,
    },
    PrRemoved {
        pr_id: String,
    },
    FilterChanged,
}

impl From<PrChange> for FfiPrChange {
    fn from(c: PrChange) -> Self {
        match c {
            PrChange::PrUpserted {
                pr_id,
                repo,
                state,
                mergeable,
                rollup_state,
            } => Self::PrUpserted {
                pr_id,
                repo,
                state: state.into(),
                mergeable: mergeable.into(),
                rollup_state: rollup_state.into(),
            },
            PrChange::ChecksUpdated {
                pr_id,
                head_sha,
                rollup,
            } => Self::ChecksUpdated {
                pr_id,
                head_sha,
                rollup: rollup.into(),
            },
            PrChange::CommentsUpdated {
                pr_id,
                comment_count,
                unresolved_count,
            } => Self::CommentsUpdated {
                pr_id,
                comment_count,
                unresolved_count,
            },
            PrChange::MergeableChanged {
                pr_id,
                head_sha,
                mergeable,
            } => Self::MergeableChanged {
                pr_id,
                head_sha,
                mergeable: mergeable.into(),
            },
            PrChange::WatchChanged { pr_id, watched } => Self::WatchChanged { pr_id, watched },
            PrChange::PrRemoved { pr_id } => Self::PrRemoved { pr_id },
            PrChange::FilterChanged => Self::FilterChanged,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiPrChange>,
    pub has_more: bool,
}

impl From<PrChangeBatch> for FfiPrChangeBatch {
    fn from(b: PrChangeBatch) -> Self {
        Self {
            from_revision: b.from_revision,
            revision: b.revision,
            changes: b.changes.into_iter().map(Into::into).collect(),
            has_more: b.has_more,
        }
    }
}
