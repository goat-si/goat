//! One job while its sheet is open. Nothing here is saved, and closing frees it.

use super::wire::{ExternalJob, JobArtifact, JobDetail, JobPullRequest, JobThread};

/// An `external_job_detail` to send. Hand [JobLoad::token] back with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobLoad {
    pub token: u64,
    /// None asks for the whole sheet.
    pub completed_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InFlight {
    token: u64,
    whole: bool,
}

/// State of one open job sheet.
#[derive(Clone, Debug, Default)]
pub struct JobSheet {
    job_id: String,
    job: Option<ExternalJob>,
    active: Vec<JobThread>,
    active_truncated: bool,
    /// In the order of the host, the newest activity first.
    completed: Vec<JobThread>,
    cursor: Option<String>,
    pull_requests: Vec<JobPullRequest>,
    artifacts: Vec<JobArtifact>,
    next_token: u64,
    in_flight: Option<InFlight>,
    wants_refresh: bool,
    failed: bool,
    closed: bool,
}

impl JobSheet {
    pub fn new(job_id: &str) -> Self {
        Self {
            job_id: job_id.to_owned(),
            ..Self::default()
        }
    }

    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    pub fn job(&self) -> Option<&ExternalJob> {
        self.job.as_ref()
    }

    pub fn needs_you(&self) -> impl Iterator<Item = &JobThread> {
        self.active.iter().filter(|thread| thread.needs_you())
    }

    pub fn running(&self) -> impl Iterator<Item = &JobThread> {
        self.active.iter().filter(|thread| !thread.needs_you())
    }

    /// Whether the job has more active threads than the host sent.
    pub fn active_truncated(&self) -> bool {
        self.active_truncated
    }

    pub fn completed(&self) -> &[JobThread] {
        &self.completed
    }

    pub fn has_more(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn pull_requests(&self) -> &[JobPullRequest] {
        &self.pull_requests
    }

    pub fn artifacts(&self) -> &[JobArtifact] {
        &self.artifacts
    }

    pub fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }

    pub fn load_failed(&self) -> bool {
        self.failed
    }

    /// Whether the job changed while something was loading, so [JobSheet::begin_refresh] is due.
    pub fn wants_refresh(&self) -> bool {
        self.wants_refresh
    }

    /// Loads the whole sheet, first and after each change of the job. While something is on its way this only
    /// notes that a refresh is due.
    pub fn begin_refresh(&mut self) -> Option<JobLoad> {
        if self.closed {
            return None;
        }
        self.wants_refresh = self.in_flight.is_some();
        (!self.wants_refresh).then(|| self.begin(None))
    }

    /// Loads the next completed threads. None while something is on its way and at the end.
    pub fn begin_more(&mut self) -> Option<JobLoad> {
        if self.in_flight.is_some() {
            return None;
        }
        let cursor = self.cursor.clone()?;
        Some(self.begin(Some(cursor)))
    }

    /// Takes the answer. Returns false, and changes nothing, when it is not the one being waited for.
    pub fn finish_load(&mut self, token: u64, detail: JobDetail) -> bool {
        let Some(load) = self.take_in_flight(token) else {
            return false;
        };
        self.job = Some(detail.job);
        if load.whole {
            self.active = detail.active_threads;
            self.active_truncated = detail.active_truncated;
            self.pull_requests = detail.pull_requests;
            self.artifacts = detail.artifacts;
            self.join_first_page(detail.completed_threads, detail.completed_next_cursor);
        } else {
            for thread in detail.completed_threads {
                if !self.completed.iter().any(|held| held.same_thread(&thread)) {
                    self.completed.push(thread);
                }
            }
            self.cursor = detail.completed_next_cursor;
        }
        let active = &self.active;
        self.completed
            .retain(|done| !active.iter().any(|thread| thread.same_thread(done)));
        true
    }

    /// Ends a load that failed. What is on screen stays.
    pub fn fail_load(&mut self, token: u64) -> bool {
        let taken = self.take_in_flight(token).is_some();
        self.failed |= taken;
        taken
    }

    /// Frees everything. The sheet asks for nothing and takes no more answers.
    pub fn close(&mut self) {
        *self = Self {
            job_id: std::mem::take(&mut self.job_id),
            next_token: self.next_token,
            closed: true,
            ..Self::default()
        };
    }

    fn begin(&mut self, completed_cursor: Option<String>) -> JobLoad {
        self.next_token += 1;
        self.failed = false;
        self.in_flight = Some(InFlight {
            token: self.next_token,
            whole: completed_cursor.is_none(),
        });
        JobLoad {
            token: self.next_token,
            completed_cursor,
        }
    }

    fn take_in_flight(&mut self, token: u64) -> Option<InFlight> {
        let load = self.in_flight.filter(|load| load.token == token)?;
        self.in_flight = None;
        Some(load)
    }

    /// Puts a new first page above the loaded pages when the two meet. Otherwise threads could be missing between
    /// them, so the list starts over.
    fn join_first_page(&mut self, page: Vec<JobThread>, next_cursor: Option<String>) {
        let meets_at = page.iter().rev().find_map(|thread| {
            self.completed
                .iter()
                .position(|held| held.same_thread(thread))
        });
        let mut older = match meets_at {
            Some(index) => self.completed.split_off(index + 1),
            None => Vec::new(),
        };
        older.retain(|held| !page.iter().any(|thread| thread.same_thread(held)));
        if older.is_empty() {
            self.cursor = next_cursor;
        }
        self.completed = page;
        self.completed.append(&mut older);
    }
}
