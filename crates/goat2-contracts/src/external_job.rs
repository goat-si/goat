//! External jobs (Phase 3 Lane 3A): what an outside MCP client started, grouped into units of work.
//!
//! A job is a record the host keeps beside the threads: a title, the client it came from and live counts. It is
//! not a thread (no `goat.jsonl`, no card, no runtime mode) and it grants nothing. A thread names its job in
//! [crate::ThreadCard::external_job_id]; everything else about the thread stays on its own card.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ArtifactRecord, MachineRef, ProjectId, ThreadCard, ThreadCardPullRequest, ThreadId};

/// Capability a host advertises (`host_status.externalJobs`) once it serves `subscribe_external_jobs` and the
/// `external_job_*` frames.
pub const EXTERNAL_JOBS_CAPABILITY: &str = "external_jobs/1";
/// Longest job title, in characters.
pub const EXTERNAL_JOB_TITLE_MAX_CHARS: usize = 120;
/// Longest `jobKey` or `sessionKey` a client may send, in characters.
pub const EXTERNAL_JOB_KEY_MAX_CHARS: usize = 200;
/// Longest [OriginClient::agent_hint], in characters.
pub const ORIGIN_AGENT_HINT_MAX_CHARS: usize = 64;
/// Most active jobs one `external_jobs` frame carries.
pub const EXTERNAL_JOBS_ACTIVE_MAX: usize = 200;
/// Default page of `external_job_list` and of a job's completed threads.
pub const EXTERNAL_JOB_PAGE_DEFAULT: u32 = 25;
/// Largest page `external_job_list` answers.
pub const EXTERNAL_JOB_PAGE_MAX: u32 = 100;
/// Most running or waiting threads one detail carries.
pub const EXTERNAL_JOB_ACTIVE_THREADS_MAX: usize = 200;
/// Most pull requests, and most artifacts, one detail carries.
pub const EXTERNAL_JOB_LINKS_MAX: usize = 100;

/// An external job's id (`job_` and 32 hex digits), made by the host that keeps it.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
pub struct ExternalJobId(pub String);

impl ExternalJobId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ExternalJobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

crate::open_enum! {
    /// Which coding tool an origin client looks like, for its icon only. Read from what the client says about
    /// itself, so it proves nothing.
    pub enum OriginClientKind => OriginClientKindKnown {
    ClaudeCode => "claude_code",
    Codex => "codex",
    Cursor => "cursor",
    Gemini => "gemini",
    OpenCode => "opencode",
    Other => "other",
    }
}

crate::open_enum! {
    /// How the client reached the host.
    pub enum OriginClientTransport => OriginClientTransportKnown {
    Mcp => "mcp",
    Cli => "cli",
    }
}

crate::open_enum! {
    /// Which rule put threads in a job.
    pub enum ExternalJobGrouping => ExternalJobGroupingKnown {
    /// The client named it (`jobId`, `jobKey` or `job.create`).
    Explicit => "explicit",
    /// One client session (`sessionKey` or a local client's session header).
    Session => "session",
    /// One repository and branch, within the activity window.
    Branch => "branch",
    /// The client's default job.
    Default => "default",
    }
}

crate::open_enum! {
    /// Which jobs `external_job_list` answers.
    pub enum ExternalJobListState => ExternalJobListStateKnown {
    /// A thread runs or needs a person, whether or not the job is archived.
    Active => "active",
    /// Nothing runs, nothing waits and the job is not archived.
    Past => "past",
    /// Archived by the person, with nothing running or waiting.
    Archived => "archived",
    }
}

/// The outside client that started a thread. For display and grouping only: no field is a credential and none is
/// read by an access check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OriginClient {
    /// Opaque id of the client token on the host that keeps the job (`oc_` and 32 hex digits). Compare it for
    /// equality only. It is not the token, its id or a hash either can be recovered from.
    pub key: String,
    /// The client token's name.
    pub label: String,
    pub kind: OriginClientKind,
    /// What the client says it is: the `agent` argument, else its header, else MCP `clientInfo.name`.
    /// Unverified, at most [ORIGIN_AGENT_HINT_MAX_CHARS] characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub agent_hint: Option<String>,
    pub transport: OriginClientTransport,
}

/// One external job with its counts at the time it was served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJob {
    pub job_id: ExternalJobId,
    /// The key that joins launches into this job, unique for one client and [Self::grouping].
    pub job_key: String,
    pub grouping: ExternalJobGrouping,
    /// At most [EXTERNAL_JOB_TITLE_MAX_CHARS] characters.
    pub title: String,
    pub origin_client: OriginClient,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectId")]
    pub project_id: Option<ProjectId>,
    /// The repository, as `owner/name` or `host/owner/name`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub repo: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub branch: Option<String>,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// RFC 3339 UTC: the last launch into the job or change to it, not its threads' activity.
    pub updated_at: String,
    /// When the person archived the job. A new launch into it clears this. It never hides work: a job with a
    /// running or waiting thread is active whatever this says.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub archived_at: Option<String>,
    /// `runningThreads > 0 || needsYouThreads > 0`: the job belongs with the active work.
    pub active: bool,
    /// Every thread of the job, also [Self::unavailable_threads].
    pub total_threads: u32,
    /// Threads with an active or queued run. One that also needs a person counts in both.
    pub running_threads: u32,
    pub needs_you_threads: u32,
    /// Neither running nor waiting, and the last run did not fail.
    pub done_threads: u32,
    /// Neither running nor waiting, and the last run failed.
    pub failed_threads: u32,
    /// Threads on another machine whose cards this host does not hold now. They are in `totalThreads` and in no
    /// other count, and a detail leaves them out. Omitted when 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(as = "Option<u32>", optional)]
    pub unavailable_threads: u32,
    pub unread_threads: u32,
    /// Different pull requests linked to the job's threads.
    pub pr_count: u32,
    /// Artifacts the job's threads made on this machine.
    pub artifact_count: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// A pull request linked to one of a job's threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobPullRequest {
    pub thread_id: ThreadId,
    /// The machine the thread runs on; absent for the host that keeps the job.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MachineRef")]
    pub machine: Option<MachineRef>,
    pub pull_request: ThreadCardPullRequest,
}

/// One job with what its dashboard shows. A request with `completedCursor` fills only `job`,
/// `completedThreads` and `completedNextCursor`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobDetail {
    pub job: ExternalJob,
    /// Threads that run or need a person, newest activity first, at most [EXTERNAL_JOB_ACTIVE_THREADS_MAX].
    pub active_threads: Vec<ThreadCard>,
    /// True when more threads are active than `activeThreads` holds. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub active_truncated: bool,
    /// The other threads, newest activity first, [EXTERNAL_JOB_PAGE_DEFAULT] a page.
    pub completed_threads: Vec<ThreadCard>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub completed_next_cursor: Option<String>,
    /// One entry per pull request, at most [EXTERNAL_JOB_LINKS_MAX].
    pub pull_requests: Vec<ExternalJobPullRequest>,
    /// Artifacts on this machine, newest first, at most [EXTERNAL_JOB_LINKS_MAX].
    pub artifacts: Vec<ArtifactRecord>,
}

/// One page of `external_job_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobListPage {
    pub jobs: Vec<ExternalJob>,
    /// Every job in the asked state, on all pages.
    pub total: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub next_cursor: Option<String>,
}

/// A thread a job action could not change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobActionFailure {
    pub thread_id: ThreadId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MachineRef")]
    pub machine: Option<MachineRef>,
    pub message: String,
}

/// What `external_job_mark_read`, `external_job_stop_running` or `external_job_archive` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobActionResult {
    pub job_id: ExternalJobId,
    /// Threads the action changed; for `external_job_archive`, 1 when the job changed and 0 when it already was so.
    pub affected: u32,
    /// Threads it could not change. Omitted when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ExternalJobActionFailure>>", optional)]
    pub failed: Vec<ExternalJobActionFailure>,
}

#[cfg(test)]
#[path = "external_job_tests.rs"]
mod tests;
