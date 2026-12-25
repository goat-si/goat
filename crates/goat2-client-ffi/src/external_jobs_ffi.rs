//! UniFFI facade for external jobs (`goat2_client_core::domains::external_jobs`): the active jobs of a host, the
//! requests for jobs, and the state of an open job sheet.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::domains::external_jobs as core;

use crate::thread_groups_ffi::{FfiGroupCounts, FfiSheetLoad};

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiJobStatus {
    NeedsYou,
    Running,
    Failed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiExternalJob {
    pub job_id: String,
    pub title: String,
    pub client_label: String,
    /// Picks the client's icon. Unknown kinds get the general one.
    pub client_kind: String,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub updated_at: String,
    pub status: FfiJobStatus,
    pub counts: FfiGroupCounts,
    pub failed: u64,
    pub unavailable: u64,
}

impl From<&core::ExternalJob> for FfiExternalJob {
    fn from(job: &core::ExternalJob) -> Self {
        let counts = job.counts();
        Self {
            job_id: job.job_id.clone(),
            title: job.title.clone(),
            client_label: job.origin_client.label.clone(),
            client_kind: job.origin_client.kind.clone(),
            repo: job.repo.clone(),
            branch: job.branch.clone(),
            updated_at: job.updated_at.clone(),
            status: match job.status() {
                core::JobStatus::NeedsYou => FfiJobStatus::NeedsYou,
                core::JobStatus::Running => FfiJobStatus::Running,
                core::JobStatus::Failed => FfiJobStatus::Failed,
                core::JobStatus::Done => FfiJobStatus::Done,
            },
            counts: FfiGroupCounts {
                total: counts.total,
                running: counts.running,
                needs_you: counts.needs_you,
                unread: counts.unread,
            },
            failed: job.failed_threads,
            unavailable: job.unavailable_threads,
        }
    }
}

/// Where a thread is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiJobThreadPlace {
    OwnRow,
    ActiveJob,
    EndedJob,
}

/// Parameters of `external_job_detail`.
#[uniffi::export]
pub fn external_job_detail_params_json(job_id: String, completed_cursor: Option<String>) -> String {
    core::job_detail_request(&job_id, completed_cursor.as_deref()).to_string()
}

/// A page of jobs that ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiJobListPage {
    pub jobs: Vec<FfiExternalJob>,
    pub total: u64,
    pub next_cursor: Option<String>,
}

/// Parameters of `external_job_list` for jobs that ended.
#[uniffi::export]
pub fn past_jobs_params_json(cursor: Option<String>) -> String {
    core::job_list_request(core::JobListState::Past, cursor.as_deref()).to_string()
}

/// Reads `externalJobList` of a `command_result`.
#[uniffi::export]
pub fn parse_job_list_json(list_json: String) -> Option<FfiJobListPage> {
    let page: core::JobListPage = serde_json::from_str(&list_json).ok()?;
    Some(FfiJobListPage {
        jobs: page.jobs.iter().map(Into::into).collect(),
        total: page.total,
        next_cursor: page.next_cursor,
    })
}

/// The jobs of one host.
#[derive(uniffi::Object)]
pub struct ExternalJobsHandle {
    inner: Mutex<core::ExternalJobs>,
}

#[uniffi::export]
impl ExternalJobsHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    /// `host_status.externalJobs`. Send no job request while this is false.
    pub fn set_supported(&self, supported: bool) {
        lock(&self.inner).set_supported(supported);
    }

    pub fn is_supported(&self) -> bool {
        lock(&self.inner).is_supported()
    }

    /// Takes an `external_jobs` frame. Returns the jobs whose open sheet must refresh, or None when the frame was not
    /// taken.
    pub fn apply_frame_json(&self, frame_json: String) -> Option<Vec<String>> {
        let frame: core::ExternalJobsFrame = serde_json::from_str(&frame_json).ok()?;
        let changed = frame.changed_job_ids.clone();
        lock(&self.inner).apply(frame).then_some(changed)
    }

    pub fn disconnected(&self) {
        lock(&self.inner).disconnected();
    }

    /// In shown order.
    pub fn active(&self) -> Vec<FfiExternalJob> {
        lock(&self.inner).active().iter().map(Into::into).collect()
    }

    pub fn past_total(&self) -> u64 {
        lock(&self.inner).past_total()
    }

    /// `quiet` means the thread neither runs nor needs the person.
    pub fn place(&self, job_id: Option<String>, quiet: bool, pinned: bool) -> FfiJobThreadPlace {
        match lock(&self.inner).place(job_id.as_deref(), quiet, pinned) {
            core::ThreadPlace::OwnRow => FfiJobThreadPlace::OwnRow,
            core::ThreadPlace::ActiveJob => FfiJobThreadPlace::ActiveJob,
            core::ThreadPlace::EndedJob => FfiJobThreadPlace::EndedJob,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiJobPullRequest {
    pub number: u32,
    pub url: String,
    pub state: String,
    pub title: String,
    pub is_draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiJobArtifact {
    pub artifact_id: String,
    pub title: String,
    pub kind: String,
}

/// What a job sheet shows now. Threads are the cards of the host, for the apps' own card parser.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiJobSheetView {
    pub job: Option<FfiExternalJob>,
    pub needs_you: Vec<String>,
    pub running: Vec<String>,
    /// The job has more active threads than these.
    pub active_truncated: bool,
    pub completed: Vec<String>,
    pub pull_requests: Vec<FfiJobPullRequest>,
    pub artifacts: Vec<FfiJobArtifact>,
    pub has_more: bool,
    pub is_loading: bool,
    pub load_failed: bool,
    /// The job changed while something was loading. Call `begin_refresh` again.
    pub wants_refresh: bool,
}

/// One open job sheet. Dismiss it with the sheet on screen: Kotlin objects already have a close() of their own.
#[derive(uniffi::Object)]
pub struct JobSheetHandle {
    inner: Mutex<core::JobSheet>,
}

#[uniffi::export]
impl JobSheetHandle {
    #[uniffi::constructor]
    pub fn new(job_id: String) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(core::JobSheet::new(&job_id)),
        })
    }

    pub fn view(&self) -> FfiJobSheetView {
        let sheet = lock(&self.inner);
        let card = |thread: &core::JobThread| thread.card().to_string();
        FfiJobSheetView {
            job: sheet.job().map(Into::into),
            needs_you: sheet.needs_you().map(card).collect(),
            running: sheet.running().map(card).collect(),
            active_truncated: sheet.active_truncated(),
            completed: sheet.completed().iter().map(card).collect(),
            pull_requests: sheet
                .pull_requests()
                .iter()
                .map(|entry| FfiJobPullRequest {
                    number: entry.pull_request.number,
                    url: entry.pull_request.url.clone(),
                    state: entry.pull_request.state.clone(),
                    title: entry.pull_request.title.clone(),
                    is_draft: entry.pull_request.is_draft,
                })
                .collect(),
            artifacts: sheet
                .artifacts()
                .iter()
                .map(|artifact| FfiJobArtifact {
                    artifact_id: artifact.artifact_id.clone(),
                    title: artifact.title.clone(),
                    kind: artifact.kind.clone(),
                })
                .collect(),
            has_more: sheet.has_more(),
            is_loading: sheet.is_loading(),
            load_failed: sheet.load_failed(),
            wants_refresh: sheet.wants_refresh(),
        }
    }

    pub fn begin_refresh(&self) -> Option<FfiSheetLoad> {
        lock(&self.inner).begin_refresh().map(load)
    }

    pub fn begin_more(&self) -> Option<FfiSheetLoad> {
        lock(&self.inner).begin_more().map(load)
    }

    /// Takes `externalJobDetail` of a `command_result`. An answer that cannot be read counts as failed.
    pub fn finish_load_json(&self, token: u64, detail_json: String) -> bool {
        let mut sheet = lock(&self.inner);
        match serde_json::from_str(&detail_json) {
            Ok(detail) => sheet.finish_load(token, detail),
            Err(_) => {
                sheet.fail_load(token);
                false
            }
        }
    }

    pub fn fail_load(&self, token: u64) -> bool {
        lock(&self.inner).fail_load(token)
    }

    pub fn dismiss(&self) {
        lock(&self.inner).close();
    }
}

fn load(load: core::JobLoad) -> FfiSheetLoad {
    FfiSheetLoad {
        token: load.token,
        cursor: load.completed_cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_that_cannot_be_read_is_a_failed_load_that_can_be_retried() {
        let sheet = JobSheetHandle::new("a".into());
        let first = sheet.begin_refresh().expect("load");
        assert!(!sheet.finish_load_json(first.token, "{}".into()));
        let view = sheet.view();
        assert!(view.load_failed && !view.is_loading);
        assert!(sheet.begin_refresh().is_some());
    }

    #[test]
    fn frames_are_taken_only_from_a_host_with_external_jobs() {
        let jobs = ExternalJobsHandle::new();
        let frame = r#"{"active":[],"activeTotal":0,"pastTotal":3,"archivedTotal":0,"changedJobIds":["a"]}"#;
        assert_eq!(jobs.apply_frame_json(frame.into()), None);
        jobs.set_supported(true);
        assert_eq!(
            jobs.apply_frame_json(frame.into()),
            Some(vec!["a".to_owned()])
        );
        assert_eq!(jobs.past_total(), 3);
    }
}
