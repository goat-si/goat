//! The wire format of external jobs (`external_jobs/1`). No other file here knows field names of the host.

use serde::Deserialize;
use serde_json::{Value, json};

/// Jobs asked for with each page of a list.
pub const JOB_PAGE_SIZE: u32 = 25;

/// The client that started a job.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginClient {
    /// Only for comparing.
    pub key: String,
    pub label: String,
    /// Picks the icon. A newer host can send kinds this version does not know.
    pub kind: String,
    pub agent_hint: Option<String>,
    pub transport: String,
}

/// A job with the counts of its threads. A thread that runs and needs the person is in both counts.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJob {
    pub job_id: String,
    pub job_key: String,
    pub grouping: String,
    pub title: String,
    pub origin_client: OriginClient,
    pub project_id: Option<String>,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
    pub active: bool,
    pub total_threads: u64,
    pub running_threads: u64,
    pub needs_you_threads: u64,
    pub done_threads: u64,
    pub failed_threads: u64,
    /// Threads on machines whose cards the host does not hold now. In the total and no other count.
    #[serde(default)]
    pub unavailable_threads: u64,
    pub unread_threads: u64,
    pub pr_count: u64,
    pub artifact_count: u64,
}

/// An `external_jobs` frame. It replaces the one before.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalJobsFrame {
    pub active: Vec<ExternalJob>,
    pub active_total: u64,
    pub past_total: u64,
    pub archived_total: u64,
    /// Jobs whose open sheet or loaded page is out of date.
    pub changed_job_ids: Vec<String>,
}

/// `externalJobList` of a `command_result`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobListPage {
    pub jobs: Vec<ExternalJob>,
    pub total: u64,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobMachine {
    pub node_id: String,
    pub name: String,
}

/// A thread card of a job. The apps read the card itself with the parser of the thread list.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "Value")]
pub struct JobThread {
    thread_id: String,
    node_id: Option<String>,
    needs_you: bool,
    card: Value,
}

impl From<Value> for JobThread {
    fn from(card: Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        Self {
            thread_id: text(&card["id"]).unwrap_or_default(),
            node_id: text(&card["machine"]["nodeId"]),
            needs_you: !card["needsYou"].is_null() || card["openAsks"].as_u64().unwrap_or(0) > 0,
            card,
        }
    }
}

impl JobThread {
    pub fn thread_id(&self) -> &str {
        &self.thread_id
    }

    /// None for a thread of the host that serves the job.
    pub fn node_id(&self) -> Option<&str> {
        self.node_id.as_deref()
    }

    pub fn needs_you(&self) -> bool {
        self.needs_you
    }

    pub fn card(&self) -> &Value {
        &self.card
    }

    pub(super) fn same_thread(&self, other: &Self) -> bool {
        self.thread_id == other.thread_id && self.node_id == other.node_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobPullRequest {
    pub thread_id: String,
    pub machine: Option<JobMachine>,
    pub pull_request: PullRequestChip,
}

/// What a pull request chip shows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestChip {
    pub number: u32,
    pub url: String,
    pub state: String,
    pub title: String,
    #[serde(default)]
    pub is_draft: bool,
}

/// What an artifact chip shows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobArtifact {
    pub artifact_id: String,
    pub title: String,
    pub kind: String,
}

/// `externalJobDetail` of a `command_result`. An answer to a `completedCursor` fills only the job and the
/// completed threads.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobDetail {
    pub job: ExternalJob,
    pub active_threads: Vec<JobThread>,
    #[serde(default)]
    pub active_truncated: bool,
    pub completed_threads: Vec<JobThread>,
    pub completed_next_cursor: Option<String>,
    pub pull_requests: Vec<JobPullRequest>,
    pub artifacts: Vec<JobArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobActionFailure {
    pub thread_id: String,
    pub machine: Option<JobMachine>,
    pub message: String,
}

/// `externalJobAction` of a `command_result`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobActionResult {
    pub job_id: String,
    pub affected: u64,
    #[serde(default)]
    pub failed: Vec<JobActionFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobListState {
    Active,
    Past,
    Archived,
}

/// Parameters of `external_job_list`.
pub fn job_list_request(state: JobListState, cursor: Option<&str>) -> Value {
    let state = match state {
        JobListState::Active => "active",
        JobListState::Past => "past",
        JobListState::Archived => "archived",
    };
    let mut params = json!({"state": state, "limit": JOB_PAGE_SIZE});
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    params
}

/// Parameters of `external_job_detail`.
pub fn job_detail_request(job_id: &str, completed_cursor: Option<&str>) -> Value {
    let mut params = json!({"jobId": job_id});
    if let Some(cursor) = completed_cursor {
        params["completedCursor"] = json!(cursor);
    }
    params
}

/// Parameters of `external_job_archive`. The threads of the job are not archived.
pub fn job_archive_request(job_id: &str, archived: bool) -> Value {
    json!({"jobId": job_id, "archived": archived})
}
