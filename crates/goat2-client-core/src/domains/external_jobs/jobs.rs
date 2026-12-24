//! The jobs one host reports, and where a job's thread belongs in the list.

use std::cmp::Reverse;

use super::wire::{ExternalJob, ExternalJobsFrame};
use crate::domains::thread_groups::GroupCounts;

/// The one state a job shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    NeedsYou,
    Running,
    Failed,
    Done,
}

impl ExternalJob {
    pub fn counts(&self) -> GroupCounts {
        GroupCounts {
            total: self.total_threads,
            running: self.running_threads,
            needs_you: self.needs_you_threads,
            unread: self.unread_threads,
        }
    }

    pub fn status(&self) -> JobStatus {
        if self.needs_you_threads > 0 {
            JobStatus::NeedsYou
        } else if self.running_threads > 0 {
            JobStatus::Running
        } else if self.failed_threads > 0 {
            JobStatus::Failed
        } else {
            JobStatus::Done
        }
    }
}

/// Where a thread is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadPlace {
    OwnRow,
    /// Behind the row of its job.
    ActiveJob,
    /// Behind the list of past jobs.
    EndedJob,
}

/// The jobs of one host.
#[derive(Clone, Debug, Default)]
pub struct ExternalJobs {
    supported: bool,
    /// Whether this connection has sent its jobs.
    current: bool,
    active: Vec<ExternalJob>,
    active_total: u64,
    past_total: u64,
    archived_total: u64,
}

impl ExternalJobs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes whether the host has external jobs. Without them nothing is asked for or shown.
    pub fn set_supported(&mut self, supported: bool) {
        if supported {
            self.supported = true;
        } else {
            *self = Self::default();
        }
    }

    pub fn is_supported(&self) -> bool {
        self.supported
    }

    /// Takes a frame. Returns false when the host did not announce external jobs.
    pub fn apply(&mut self, frame: ExternalJobsFrame) -> bool {
        if !self.supported {
            return false;
        }
        self.current = true;
        self.active = frame.active;
        self.active.sort_by_cached_key(|job| {
            (job.needs_you_threads == 0, Reverse(job.updated_at.clone()))
        });
        self.active_total = frame.active_total;
        self.past_total = frame.past_total;
        self.archived_total = frame.archived_total;
        true
    }

    /// Keeps the last jobs on screen, but hides no thread because of them until the host sends them again.
    pub fn disconnected(&mut self) {
        self.current = false;
    }

    /// Jobs with a thread that runs or needs the person. Those that need the person first, then the newest.
    pub fn active(&self) -> &[ExternalJob] {
        &self.active
    }

    pub fn past_total(&self) -> u64 {
        self.past_total
    }

    pub fn archived_total(&self) -> u64 {
        self.archived_total
    }

    /// Where a thread goes. `quiet` means it neither runs nor needs the person.
    pub fn place(&self, job_id: Option<&str>, quiet: bool, pinned: bool) -> ThreadPlace {
        let Some(job_id) = job_id.filter(|_| !pinned) else {
            return ThreadPlace::OwnRow;
        };
        if self.active.iter().any(|job| job.job_id == job_id) {
            return ThreadPlace::ActiveJob;
        }
        let all_active_known = self.current && self.active_total == self.active.len() as u64;
        if quiet && all_active_known {
            ThreadPlace::EndedJob
        } else {
            ThreadPlace::OwnRow
        }
    }
}
