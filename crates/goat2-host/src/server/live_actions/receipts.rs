//! Store only opaque keys and argument digests. A reservation survives a crash
//! between enqueue and acknowledgement. Recovery never submits another command.
use super::*;
use crate::api::{ReplyEnd, ReplyWaitState, ReplyWatch};
use goat2_contracts::{InputId, LogEvent, LogLine, RunOutcome};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

pub(super) fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for part in parts {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    format!("{:x}", h.finalize())
}

#[derive(Clone)]
pub(super) struct Record {
    pub job: Id,
    pub key: String,
    pub args: String,
    pub target: String,
    pub delegated: bool,
    pub after: u64,
}

impl Record {
    pub fn command(&self) -> String {
        format!("live-{}", self.job.as_str())
    }
    pub fn target(s: &LiveScope, epoch: &goat2_contracts::Epoch) -> String {
        digest(&[
            s.principal.subject.as_str(),
            s.host.as_str(),
            s.project.as_ref().map_or("", Id::as_str),
            s.target.as_str(),
            epoch.as_str(),
        ])
    }
}

impl Bridge {
    pub(super) async fn journal(
        &self,
        key: String,
        by_job: bool,
        insert: Option<Record>,
    ) -> LiveResult<Option<Record>> {
        let path = self.host.options().data_dir.join("live-actions.sqlite");
        tokio::task::spawn_blocking(move || -> rusqlite::Result<_> {
            let db = Connection::open(path)?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS sends (
                    event TEXT PRIMARY KEY, job TEXT UNIQUE NOT NULL,
                    args TEXT NOT NULL, target TEXT NOT NULL,
                    delegated INTEGER NOT NULL, start_seq INTEGER NOT NULL
                )",
            )?;
            if let Some(r) = insert {
                let start = i64::try_from(r.after).map_err(|_| rusqlite::Error::InvalidQuery)?;
                db.execute(
                    "INSERT INTO sends (event, job, args, target, delegated, start_seq)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![r.key, r.job.as_str(), r.args, r.target, r.delegated, start],
                )?;
            }
            let query = if by_job {
                "SELECT event, job, args, target, delegated, start_seq FROM sends WHERE job=?1"
            } else {
                "SELECT event, job, args, target, delegated, start_seq FROM sends WHERE event=?1"
            };
            db.query_row(query, [key], |row| {
                Ok(Record {
                    key: row.get(0)?,
                    job: Id::new(row.get::<_, String>(1)?).ok_or(rusqlite::Error::InvalidQuery)?,
                    args: row.get(2)?,
                    target: row.get(3)?,
                    delegated: row.get(4)?,
                    after: u64::try_from(row.get::<_, i64>(5)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                })
            })
            .optional()
        })
        .await
        .map_err(|_| Code::HostOffline)?
        .map_err(|_| Code::HostOffline)
    }

    pub(super) async fn recover(&self, s: &LiveScope, r: Record) -> LiveResult<Work> {
        self.with_call(s, |c| {
            if Record::target(s, &c.binding.epoch) != r.target {
                return Err(Code::NotAllowed);
            }
            if let Some(j) = c.jobs.get(&r.job) {
                return Ok(j.work.clone());
            }
            let mut job = Job::new(s, "thread.send", Activity::ThreadSend);
            job.work.job_id = r.job.clone();
            job.transition(State::Unknown, "Checking delivery");
            job.receipt = Some(Receipt::new(r.clone()));
            c.insert(job)
        })?;
        self.refresh(s).await?;
        self.with_call(s, |c| {
            c.jobs
                .get(&r.job)
                .map(|j| j.work.clone())
                .ok_or(Code::NotAllowed)
        })
    }

    pub(super) async fn refresh(&self, s: &LiveScope) -> LiveResult<()> {
        let start = self.with_call(s, |c| {
            Ok(c.jobs
                .values()
                .filter_map(|j| j.receipt.as_ref())
                .filter(|r| !r.done)
                .map(|r| r.cursor)
                .min())
        })?;
        let Some(start) = start else { return Ok(()) };
        let store = self.host.store().clone();
        let id = ThreadId::new(s.target.as_str());
        // Bound catch-up by bytes as well as event count. Never fold a partial
        // tail as if it proved delivery.
        let lines = tokio::task::spawn_blocking(move || {
            store.read_after_bounded(&id, start, 4096, 8 * 1024 * 1024)
        })
        .await
        .map_err(|_| Code::HostOffline)?
        .map_err(|_| Code::HostOffline)?;
        let crate::store::ReadAfterBounded::Lines(lines) = lines else {
            return Err(Code::Limit);
        };
        self.with_call(s, |c| {
            for line in &lines {
                c.line(line);
            }
            Ok(())
        })
    }
}

pub(super) struct Receipt {
    record: Record,
    pub input: Option<InputId>,
    cursor: u64,
    watch: Option<ReplyWatch>,
    done: bool,
}

impl Receipt {
    pub fn new(record: Record) -> Self {
        Self {
            cursor: record.after,
            record,
            input: None,
            watch: None,
            done: false,
        }
    }

    fn feed(&mut self, id: &ThreadId, line: &LogLine) -> Option<(State, &'static str)> {
        if self.done || line.seq <= self.cursor {
            return None;
        }
        self.cursor = line.seq;
        if let LogEvent::InputAccepted(a) = &line.event
            && a.client_request_id == self.record.command()
        {
            if digest(&[a.mode.as_str(), &a.text]) != self.record.args
                || self.input.as_ref().is_some_and(|i| i != &a.input_id)
            {
                self.done = true;
                return Some((State::Unknown, "Input changed"));
            }
            self.input = Some(a.input_id.clone());
            self.watch = Some(ReplyWatch::new(line.seq, self.input.clone()));
        }
        let watch = self.watch.as_mut()?;
        if let LogEvent::InputChanged(a) = &line.event
            && Some(&a.input_id) == self.input.as_ref()
        {
            if a.cancelled == Some(true) {
                self.done = true;
                return Some((State::Cancelled, "Removed from queue"));
            }
            if a.text.is_some() || a.mode.is_some() {
                self.done = true;
                return Some((State::Unknown, "Queued input changed"));
            }
        }
        if let Some(end) = watch.feed(line) {
            self.done = true;
            return Some(match end {
                ReplyEnd::Finished {
                    outcome: RunOutcome::Completed,
                    ..
                } if self.record.delegated => (
                    State::Unknown,
                    "Agent turn ended. Check the thread for the tool result.",
                ),
                ReplyEnd::Finished {
                    outcome: RunOutcome::Completed,
                    ..
                } => (State::Succeeded, "Thread turn completed"),
                ReplyEnd::Finished {
                    outcome: RunOutcome::Interrupted,
                    ..
                } => (State::Cancelled, "Turn interrupted"),
                ReplyEnd::Finished {
                    outcome: RunOutcome::Failed,
                    ..
                }
                | ReplyEnd::InputDropped { .. } => (State::Failed, "Turn failed"),
                _ => (State::Unknown, "Delivery uncertain"),
            });
        }
        if watch.needs_human().is_some() {
            return Some((State::NeedsInput, "Answer in thread"));
        }
        if watch
            .result(id, ReplyWaitState::TimedOut, false)
            .run_id
            .is_some()
        {
            Some((State::Running, "Turn running"))
        } else {
            Some((State::Accepted, "Message accepted"))
        }
    }
}
impl Call {
    pub(super) fn missed(&self, line: &LogLine) -> bool {
        self.jobs
            .values()
            .filter_map(|j| j.receipt.as_ref())
            .any(|r| !r.done && line.seq > r.cursor + 1)
    }
    pub(super) fn line(&mut self, line: &LogLine) {
        let id = ThreadId::new(self.scope.target.as_str());
        let mut changed = false;
        for j in self.jobs.values_mut() {
            let Some(r) = j.receipt.as_mut() else {
                continue;
            };
            let Some((state, label)) = r.feed(&id, line) else {
                continue;
            };
            if j.work.state != state {
                j.transition(state, label);
                // Derive the same revision after reconnect from the durable line.
                j.work.revision = j.work.revision.max(
                    u32::try_from(line.seq)
                        .unwrap_or(u32::MAX / 2)
                        .saturating_add(4),
                );
                j.work.actions.push(Action::Open);
                if state == State::Accepted {
                    j.work.actions.push(Action::Cancel)
                }
                j.work.links = vec![LiveV2Link {
                    kind: LiveV2LinkKind::Thread,
                    target_ref: self.scope.target.clone(),
                    label: input("Thread"),
                }];
                changed = true;
            }
        }
        if changed {
            self.notify()
        }
    }
}
