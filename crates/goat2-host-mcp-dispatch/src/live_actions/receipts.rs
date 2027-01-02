//! Store only opaque keys and argument digests. A reservation survives a crash
//! between enqueue and acknowledgement. Recovery never submits another command.
use super::*;
use crate::api::{ReplyEnd, ReplyWaitState, ReplyWatch};
use goat2_contracts::{DeliveredAs, DeliveryOutcome, InputId, LogEvent, LogLine, RunOutcome};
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
    pub delivery: String,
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

const LIVE_ACTIONS_JOURNAL_SIZE_LIMIT_BYTES: i64 = 16 * 1024 * 1024;

fn open_journal_db(path: &std::path::Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let journal = goat2_host_kit::sqlite_journal::Journal::prepare(&db, "live-actions")?;
    let page_count: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
    if page_count == 0 {
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    journal.apply(&db, "FULL")?;
    db.pragma_update(
        None,
        "journal_size_limit",
        LIVE_ACTIONS_JOURNAL_SIZE_LIMIT_BYTES,
    )?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS sends (
            event TEXT PRIMARY KEY, job TEXT UNIQUE NOT NULL,
            args TEXT NOT NULL, target TEXT NOT NULL,
            delegated INTEGER NOT NULL, start_seq INTEGER NOT NULL, delivery TEXT NOT NULL
        )",
    )?;
    Ok(db)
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
            let db = open_journal_db(&path)?;
            if let Some(r) = insert {
                let start = i64::try_from(r.after).map_err(|_| rusqlite::Error::InvalidQuery)?;
                db.execute(
                    "INSERT INTO sends (event, job, args, target, delegated, start_seq, delivery)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![r.key, r.job.as_str(), r.args, r.target, r.delegated, start,r.delivery],
                )?;
            }
            let query = if by_job {
                "SELECT event, job, args, target, delegated, start_seq, delivery FROM sends WHERE job=?1"
            } else {
                "SELECT event, job, args, target, delegated, start_seq, delivery FROM sends WHERE event=?1"
            };
            db.query_row(query, [key], |row| {
                Ok(Record {
                    key: row.get(0)?,
                    job: Id::new(row.get::<_, String>(1)?).ok_or(rusqlite::Error::InvalidQuery)?,
                    args: row.get(2)?,
                    delivery: row.get(6)?,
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
            let mut job = Job::new(s, "thread.send", Activity::ThreadSend)?;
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
        loop {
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
            let (lines, fold) = tokio::task::spawn_blocking(move || {
                let lines = store.read_after_bounded(&id, start, 4096, 8 * 1024 * 1024)?;
                store.fold_checked(&id).map(|fold| (lines, fold))
            })
            .await
            .map_err(|_| Code::HostOffline)?
            .map_err(|_| Code::HostOffline)?;
            match lines {
                goat2_host_store::ReadAfterBounded::Exceeded => {
                    // Isolate only the cursors that exceeded the budget. A
                    // large backlog must not stall newer sends on this call.
                    self.with_call(s, |c| {
                        c.isolate(start);
                        Ok(())
                    })?;
                }
                goat2_host_store::ReadAfterBounded::Lines(lines) => {
                    return self.with_call(s, |c| {
                        for line in &lines {
                            c.line(line)?;
                        }
                        if let Some(fold) = fold {
                            c.blocked_queue(&fold);
                        }
                        Ok(())
                    });
                }
            }
        }
    }
}

pub(super) struct Receipt {
    record: Record,
    pub input: Option<InputId>,
    cursor: u64,
    admitted_mode: Option<InputMode>,
    queue_blocked: bool,
    declined_steer: bool,
    watch: Option<ReplyWatch>,
    done: bool,
}

impl Receipt {
    pub fn new(record: Record) -> Self {
        Self {
            cursor: record.after,
            admitted_mode: None,
            queue_blocked: false,
            declined_steer: false,
            record,
            input: None,
            watch: None,
            done: false,
        }
    }

    pub fn matches_queue(&self, row: &goat2_contracts::QueuedInput) -> bool {
        !self.done
            && Some(&row.input_id) == self.input.as_ref()
            && self.admitted_mode.as_ref() == Some(&row.mode)
            && digest(&[&row.text]) == self.record.delivery
            && row.attachments.is_empty()
            && row.context_records.is_empty()
            && row.model_override.is_none()
            && row.quoted_message.is_none()
    }

    fn feed(&mut self, id: &ThreadId, line: &LogLine) -> Option<(State, &'static str)> {
        // A replay can finish after a second, older job joins the call.
        // A tail starting beyond that job must never advance its cursor.
        if self.done || self.cursor.checked_add(1) != Some(line.seq) {
            return None;
        }
        self.cursor = line.seq;
        if let LogEvent::InputAccepted(a) = &line.event
            && a.client_request_id == self.record.command()
        {
            if digest(&[&a.text]) != self.record.delivery
                || self.input.as_ref().is_some_and(|i| i != &a.input_id)
            {
                self.done = true;
                return Some((State::Unknown, "Input changed"));
            }
            self.admitted_mode = Some(a.mode.clone());
            self.input = Some(a.input_id.clone());
            self.watch = Some(ReplyWatch::new(line.seq, self.input.clone()));
        }
        let watch = self.watch.as_mut()?;
        // The actor writes the declined delivery and its tail requeue in one
        // batch. Only the immediately following line for this same input can
        // change the mode without invalidating the reviewed payload.
        let requeue = self.declined_steer;
        self.declined_steer = matches!(&line.event, LogEvent::InputDelivered(d)
            if Some(&d.input_id)==self.input.as_ref()
            && self.admitted_mode==Some(InputMode::Steer)
            && d.delivered_as==DeliveredAs::Steer
            && d.outcome==DeliveryOutcome::Declined);
        if let LogEvent::InputChanged(a) = &line.event
            && Some(&a.input_id) == self.input.as_ref()
        {
            if a.cancelled == Some(true) {
                self.done = true;
                return Some((State::Cancelled, "Removed from queue"));
            }
            if requeue
                && a.mode == Some(InputMode::Followup)
                && a.text.is_none()
                && a.position.is_some()
                && a.starts_run.is_none()
                && a.cancelled.is_none()
            {
                self.admitted_mode = Some(InputMode::Followup);
            } else if a.text.is_some() || a.mode.is_some() {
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
        } else if self.queue_blocked {
            Some((State::NeedsInput, "Answer in thread"))
        } else {
            Some((State::Accepted, "Message accepted"))
        }
    }
}
impl Call {
    pub(super) fn isolate(&mut self, start: u64) {
        let mut changed = false;
        for j in self.jobs.values_mut() {
            if let Some(r) = &mut j.receipt
                && !r.done
                && r.cursor == start
            {
                r.done = true;
                j.transition(
                    State::Unknown,
                    "History exceeds the Live replay limit. Check the thread.",
                );
                j.work.actions.push(Action::Open);
                changed = true;
            }
        }
        if changed {
            self.notify()
        }
    }

    // The accepted input can be behind a question opened before our log
    // cursor. Query the current fold, never copy the question into Live.
    fn blocked_queue(&mut self, fold: &goat2_contracts::Fold) {
        let mut changed = false;
        for j in self.jobs.values_mut() {
            let Some(r) = j.receipt.as_mut() else {
                continue;
            };
            let blocked = !fold.open_requests.is_empty()
                && fold.queued_inputs.iter().any(|q| r.matches_queue(q));
            if r.queue_blocked == blocked {
                continue;
            }
            r.queue_blocked = blocked;
            if blocked && j.work.state == State::Accepted {
                j.transition(State::NeedsInput, "Answer in thread");
            } else if !blocked
                && j.work.state == State::NeedsInput
                && r.watch.as_ref().is_none_or(|w| w.needs_human().is_none())
            {
                j.transition(State::Accepted, "Message accepted");
            } else {
                continue;
            }
            j.work.actions = vec![Action::Open, Action::Cancel];
            changed = true;
        }
        if changed {
            self.notify()
        }
    }

    pub(super) fn missed(&self, line: &LogLine) -> bool {
        self.jobs
            .values()
            .filter_map(|j| j.receipt.as_ref())
            .any(|r| !r.done && line.seq > r.cursor + 1)
    }
    pub(super) fn line(&mut self, line: &LogLine) -> LiveResult<()> {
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
                    target_ref: self.scope.selected.clone(),
                    label: input("Thread")?,
                }];
                changed = true;
            }
        }
        if changed {
            self.notify()
        }
        Ok(())
    }
}

#[cfg(test)]
mod journal_db_tests {
    use super::open_journal_db;
    use goat2_host_kit::sqlite_journal::testing::opens_in_rollback;
    use rusqlite::{Connection, params};
    use std::time::Duration;

    #[test]
    fn open_journal_db_sets_wal_full_sync_waits_out_lock_and_falls_back_on_shared_fs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live-actions.sqlite");
        let db = open_journal_db(&path).unwrap();
        let mode: String = db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        let sync: i64 = db
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        let busy: i64 = db
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!((mode.to_ascii_lowercase().as_str(), sync), ("wal", 2));
        assert!(busy >= 5_000);
        let (tx, rx) = std::sync::mpsc::channel();
        let p = path.clone();
        let h = std::thread::spawn(move || {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("BEGIN IMMEDIATE;").unwrap();
            tx.send(()).unwrap();
            // discipline-allow: test-fixed-sleep holds SQLite write lock briefly for busy_timeout
            std::thread::sleep(Duration::from_millis(120));
            c.execute_batch("COMMIT;").unwrap();
        });
        rx.recv().unwrap();
        let c = open_journal_db(&path).unwrap();
        let q = "INSERT INTO sends VALUES (?1,?2,?3,?4,?5,?6,?7)";
        c.execute(q, params!["e1", "j1", "a", "t", false, 1i64, "d"])
            .unwrap();
        h.join().unwrap();
        let sh = tempfile::tempdir().unwrap();
        let f = "live-actions.sqlite";
        opens_in_rollback(sh.path(), f, |d| drop(open_journal_db(&d.join(f)).unwrap()));
    }
}
