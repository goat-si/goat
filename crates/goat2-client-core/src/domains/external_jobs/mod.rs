//! Jobs that an external client started on a host: the row of a job in the Priority list, and the sheet behind it.
//!
//! Pure state without I/O or clocks, shared by the iOS and Android apps. Text and dates belong to the apps.

mod jobs;
mod sheet;
#[cfg(test)]
mod tests;
mod wire;

pub use jobs::{ExternalJobs, JobStatus, ThreadPlace};
pub use sheet::{JobLoad, JobSheet};
pub use wire::{
    ExternalJob, ExternalJobsFrame, JOB_PAGE_SIZE, JobActionFailure, JobActionResult, JobArtifact,
    JobDetail, JobListPage, JobListState, JobMachine, JobPullRequest, JobThread, OriginClient,
    PullRequestChip, job_archive_request, job_detail_request, job_list_request,
};
