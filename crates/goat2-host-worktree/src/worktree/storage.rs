//! Storage cleanup state (Part 5 / C5-37): the latest cleanup report and its subscribers.
//!
//! Lifted from v1 `apps/server/src/storageCleanup.ts` @ `916b5ccc1b2`: `reportRef`
//! (`SubscriptionRef.make<StorageCleanupReport | null>(null)`, :955) and `reports` (:165), the
//! stream behind `server.getStorageCleanupReport`. As in v1 the report lives in memory only: a
//! restarted host has no report until its next cleanup run, and subscribers see "no report yet".
//! The run that publishes reports, the preview gate and restore are the next slices.
//!
//! Lane WC (PRD `docs/design/worktree-cleanup-async.md` R1-R3): the host's one cleanup run (the
//! flight), its progress feed and the preview file's lock. A request while a run is active joins
//! it; a preview response that changed the preview while a pass ran asks that run for one more pass
//! (the pass may have read the preview before the change). Whether a run makes another pass or ends
//! is decided in one section under the flight lock, so a late request either lands before that
//! decision or finds no run and starts one.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::storage_cleanup::{
    StorageCleanupReport, StorageCleanupRun, StorageCleanupRunState,
};
use tokio::sync::{Notify, watch};

/// How a run ended: its report, or why it has none.
pub type RunOutcome = Result<Arc<StorageCleanupReport>, String>;

/// How many ended runs the run feed keeps for subscribers that have not seen their end yet.
pub const RECENT_RUNS: usize = 8;

/// The run feed (lane WC): the latest run state and the last [RECENT_RUNS] runs that ended, each with
/// the sequence number it was published at. A watch keeps only its latest value, so a run that ends
/// right before the next one starts would otherwise lose its end for a subscriber that woke late; a
/// subscriber sends every state after the last sequence number it sent ([RunFeed::since]).
#[derive(Debug, Clone, Default)]
pub struct RunFeed {
    pub seq: u64,
    pub latest: Option<(u64, Arc<StorageCleanupRun>)>,
    pub ended: VecDeque<(u64, Arc<StorageCleanupRun>)>,
}

impl RunFeed {
    /// Run states published after `after`, in publish order: ended runs, then the latest one
    /// unless it is the last ended one.
    pub fn since(&self, after: u64) -> Vec<(u64, Arc<StorageCleanupRun>)> {
        let mut out: Vec<(u64, Arc<StorageCleanupRun>)> = self
            .ended
            .iter()
            .filter(|(seq, _)| *seq > after)
            .cloned()
            .collect();
        if let Some((seq, run)) = &self.latest
            && *seq > after
            && !out.iter().any(|(s, _)| s == seq)
        {
            out.push((*seq, run.clone()));
        }
        out
    }

    /// The ended run `id`, while the feed still keeps it.
    pub fn ended_run(&self, id: &str) -> Option<Arc<StorageCleanupRun>> {
        self.ended
            .iter()
            .rev()
            .find(|(_, r)| r.run_id.0 == id)
            .map(|(_, r)| r.clone())
    }
}

/// A request for one more pass of the active run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FollowUp {
    /// The preview generation the request saw; another pass runs when it is newer than the one
    /// the current pass gated with.
    pub generation: u64,
    /// A person asked (confirm): the next pass is a manual one.
    pub manual: bool,
    /// Another pass runs whatever the generation (a sweep request: a thread was deleted).
    pub force: bool,
}

impl FollowUp {
    fn merge(self, other: FollowUp) -> FollowUp {
        FollowUp {
            generation: self.generation.max(other.generation),
            manual: self.manual || other.manual,
            force: self.force || other.force,
        }
    }
}

/// What [StorageCleanup::begin] did.
pub enum Begin {
    /// A new run with this id; the caller must drive it and end it with [StorageCleanup::finish].
    Started {
        id: String,
        number: u64,
        done: watch::Receiver<Option<RunOutcome>>,
        done_tx: watch::Sender<Option<RunOutcome>>,
    },
    /// The active run, joined.
    Joined {
        id: String,
        number: u64,
        done: watch::Receiver<Option<RunOutcome>>,
    },
    /// A run is active and the caller asked to skip then.
    Skipped,
}

/// How [StorageCleanup::begin] treats an active run.
#[derive(Debug, Clone, Copy)]
pub enum WhenActive {
    /// Join it, asking for one more pass when `Some`.
    Join(Option<FollowUp>),
    /// Leave it alone and start nothing (a scheduled tick).
    Skip,
}

struct Flight {
    id: String,
    number: u64,
    follow_up: Option<FollowUp>,
    done: watch::Receiver<Option<RunOutcome>>,
}

/// The latest report (`None` until a run finishes), shared by every subscriber.
pub struct StorageCleanup {
    report: watch::Sender<Option<Arc<StorageCleanupReport>>>,
    /// The latest run and its progress, and the runs that ended last ([RunFeed]).
    run: watch::Sender<RunFeed>,
    /// One cleanup pass at a time on this host: no duplicate scans, no folder removed twice.
    run_lock: Arc<tokio::sync::Mutex<()>>,
    /// Every read-modify-write of the preview file (the pass's gate and a response) holds it, and
    /// never takes the flight lock while held.
    preview_lock: Arc<std::sync::Mutex<()>>,
    /// Bumped under `preview_lock` each time a response changed the preview.
    preview_generation: Arc<AtomicU64>,
    flight: std::sync::Mutex<Option<Flight>>,
    next_run: AtomicU64,
    /// Coalesced wake for the automatic cleanup schedule (v1 `makeStorageCleanupWorker` capacity 1).
    wake: Arc<Notify>,
}

impl Default for StorageCleanup {
    fn default() -> Self {
        Self {
            report: watch::channel(None).0,
            run: watch::channel(RunFeed::default()).0,
            run_lock: Arc::default(),
            preview_lock: Arc::default(),
            preview_generation: Arc::default(),
            flight: std::sync::Mutex::new(None),
            next_run: AtomicU64::new(1),
            wake: Arc::new(Notify::new()),
        }
    }
}

impl StorageCleanup {
    /// This host's pass lock (held by each cleanup pass).
    pub fn run_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.run_lock.clone()
    }

    /// The preview file's lock (the gate and a response).
    pub fn preview_lock(&self) -> Arc<std::sync::Mutex<()>> {
        self.preview_lock.clone()
    }

    /// The preview generation counter (read and bumped under [Self::preview_lock]).
    pub fn preview_generation(&self) -> Arc<AtomicU64> {
        self.preview_generation.clone()
    }

    /// Starts a run, joins the active one, or skips. A started run's first state (`first`, made
    /// with the new id and run number) is published before the flight lock is released, so a
    /// request that joins it right after always finds that run in [Self::latest_run].
    pub fn begin(
        &self,
        when_active: WhenActive,
        first: impl FnOnce(&str, u64) -> StorageCleanupRun,
    ) -> Begin {
        let mut slot = self
            .flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(flight) = slot.as_mut() {
            return match when_active {
                WhenActive::Skip => Begin::Skipped,
                WhenActive::Join(follow_up) => {
                    if let Some(f) = follow_up {
                        flight.follow_up = Some(flight.follow_up.map_or(f, |old| old.merge(f)));
                    }
                    Begin::Joined {
                        id: flight.id.clone(),
                        number: flight.number,
                        done: flight.done.clone(),
                    }
                }
            };
        }
        // Numbers only grow and runs never overlap (taken under the flight lock).
        let number = self.next_run.fetch_add(1, Ordering::Relaxed);
        let id = format!("run-{}-{number}", super::snapshot::now_ms());
        let (done_tx, done) = watch::channel(None);
        self.publish_run(first(&id, number));
        *slot = Some(Flight {
            id: id.clone(),
            number,
            follow_up: None,
            done: done.clone(),
        });
        Begin::Started {
            id,
            number,
            done,
            done_tx,
        }
    }

    /// After a pass of run `id` that gated with preview generation `pass_generation`: the follow-up
    /// to run now, or `None` after `finish` ran (still under the flight lock) and the slot was
    /// cleared. A follow-up asked before the pass gated (generation not newer) is dropped, as that
    /// pass already saw it. Another run's id leaves its slot alone and finishes nothing.
    pub fn next_pass_or_finish(
        &self,
        id: &str,
        pass_generation: u64,
        finish: impl FnOnce(&Self),
    ) -> Option<FollowUp> {
        let mut slot = self
            .flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let flight = slot.as_mut().filter(|f| f.id == id)?;
        if let Some(f) = flight.follow_up.take()
            && (f.force || f.generation > pass_generation)
        {
            return Some(f);
        }
        finish(self);
        *slot = None;
        None
    }

    /// Clears run `id`'s slot if it still holds it (a run that stopped without finishing).
    pub fn abandon(&self, id: &str, finish: impl FnOnce(&Self)) {
        let mut slot = self
            .flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_ref().is_some_and(|f| f.id == id) {
            finish(self);
            *slot = None;
        }
    }

    /// The id of the active run, if any.
    pub fn active_run(&self) -> Option<String> {
        self.flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|f| f.id.clone())
    }

    /// How many runs this host started so far.
    pub fn runs_started(&self) -> u64 {
        self.next_run.load(Ordering::Relaxed) - 1
    }

    /// Whether the active run has a follow-up request pending.
    pub fn follow_up_pending(&self) -> bool {
        self.flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|f| f.follow_up.is_some())
    }

    /// Publishes run state (progress or the end); an end also joins the feed's ended runs.
    pub fn publish_run(&self, run: StorageCleanupRun) {
        let run = Arc::new(run);
        self.run.send_modify(|feed| {
            feed.seq += 1;
            if run.state != StorageCleanupRunState::Running {
                feed.ended.push_back((feed.seq, run.clone()));
                while feed.ended.len() > RECENT_RUNS {
                    feed.ended.pop_front();
                }
            }
            feed.latest = Some((feed.seq, run));
        });
    }

    /// The run feed now and on every change.
    pub fn watch_run(&self) -> watch::Receiver<RunFeed> {
        self.run.subscribe()
    }

    pub fn latest_run(&self) -> Option<Arc<StorageCleanupRun>> {
        self.run.borrow().latest.as_ref().map(|(_, r)| r.clone())
    }

    /// The ended run `id`, while the feed still keeps it.
    pub fn ended_run(&self, id: &str) -> Option<Arc<StorageCleanupRun>> {
        self.run.borrow().ended_run(id)
    }

    /// Ask the automatic cleanup schedule for a sweep (coalesced: at most one queued wake).
    pub fn request_sweep(&self) {
        self.wake.notify_one();
    }

    pub fn wake(&self) -> Arc<Notify> {
        self.wake.clone()
    }

    /// The latest report now and on every change (v1 `reports`).
    pub fn watch(&self) -> watch::Receiver<Option<Arc<StorageCleanupReport>>> {
        self.report.subscribe()
    }

    /// v1 `SubscriptionRef.set(reportRef, report)`: every subscriber gets the new report.
    pub fn publish(&self, report: StorageCleanupReport) {
        self.report.send_replace(Some(Arc::new(report)));
    }

    pub fn latest(&self) -> Option<Arc<StorageCleanupReport>> {
        self.report.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::storage_cleanup::StorageCleanupReport;

    fn running(id: &str) -> StorageCleanupRun {
        serde_json::from_value(serde_json::json!({
            "runId": id, "number": 1, "state": "running", "trigger": "manual",
            "startedAt": "2026-12-07T00:00:00.000Z", "checked": 0, "total": 0,
            "counts": {"removed": 0, "kept": 0, "failed": 0}
        }))
        .unwrap()
    }

    fn first(id: &str, _number: u64) -> StorageCleanupRun {
        running(id)
    }

    fn started(b: Begin) -> String {
        match b {
            Begin::Started { id, .. } => id,
            _ => panic!("expected a new run"),
        }
    }

    // Lane WC R2: one flight; joiners share it; a skip starts nothing; the first state is
    // published before anyone can join.
    #[test]
    fn one_flight_joined_or_skipped_while_active() {
        let c = StorageCleanup::default();
        let id = started(c.begin(WhenActive::Skip, first));
        assert_eq!(c.latest_run().unwrap().run_id.0, id);
        assert!(matches!(c.begin(WhenActive::Skip, first), Begin::Skipped));
        match c.begin(WhenActive::Join(None), first) {
            Begin::Joined { id: joined, .. } => assert_eq!(joined, id),
            _ => panic!("expected a join"),
        }
        assert_eq!(c.runs_started(), 1);
        assert!(!c.follow_up_pending());
    }

    // Code review R1 P1: a run's end stays in the feed after the next run starts, so a subscriber
    // that woke late still sends it, in publish order; the feed keeps the last RECENT_RUNS ends.
    #[test]
    fn a_run_end_survives_the_next_run_starting() {
        let c = StorageCleanup::default();
        let mut rx = c.watch_run();
        let finished = |id: &str| {
            let mut r = running(id);
            r.state = StorageCleanupRunState::Finished;
            r
        };
        c.publish_run(running("a"));
        let after_a = rx.borrow_and_update().seq;
        c.publish_run(finished("a"));
        c.publish_run(running("b"));
        let pending: Vec<(String, StorageCleanupRunState)> = rx
            .borrow_and_update()
            .since(after_a)
            .into_iter()
            .map(|(_, r)| (r.run_id.0.clone(), r.state.clone()))
            .collect();
        assert_eq!(
            pending,
            [
                ("a".to_string(), StorageCleanupRunState::Finished),
                ("b".to_string(), StorageCleanupRunState::Running)
            ]
        );
        assert_eq!(
            c.ended_run("a").unwrap().state,
            StorageCleanupRunState::Finished
        );
        assert_eq!(c.latest_run().unwrap().run_id.0, "b");
        // The last ended run is also the latest: sent once.
        c.publish_run(finished("b"));
        let feed = rx.borrow_and_update().clone();
        assert_eq!(feed.since(feed.seq - 1).len(), 1);
        for i in 0..2 * RECENT_RUNS {
            c.publish_run(finished(&format!("r{i}")));
        }
        assert_eq!(c.watch_run().borrow().ended.len(), RECENT_RUNS);
        assert!(c.ended_run("a").is_none());
    }

    // Plan review P1/P2: a follow-up runs only when its generation is newer than the one the pass
    // gated with (or it is forced); the decision and the slot's end happen together; another run's
    // id neither finishes nor clears the slot.
    #[test]
    fn follow_ups_are_generation_scoped_and_finish_clears_only_its_own_run() {
        let c = StorageCleanup::default();
        let id = started(c.begin(WhenActive::Skip, first));
        let seen = FollowUp {
            generation: 3,
            manual: true,
            force: false,
        };
        let _ = c.begin(WhenActive::Join(Some(seen)), first);
        // The pass gated with generation 3: it already saw that confirm.
        let mut finished = 0;
        assert_eq!(c.next_pass_or_finish("other", 3, |_| finished += 1), None);
        assert_eq!(finished, 0);
        assert!(c.active_run().is_some());
        assert_eq!(c.next_pass_or_finish(&id, 3, |_| finished += 1), None);
        assert_eq!(finished, 1);
        assert!(c.active_run().is_none());

        // A newer generation (or a forced sweep request) gets one more pass, merged.
        let id = started(c.begin(WhenActive::Skip, first));
        let _ = c.begin(
            WhenActive::Join(Some(FollowUp {
                generation: 4,
                ..FollowUp::default()
            })),
            first,
        );
        let _ = c.begin(
            WhenActive::Join(Some(FollowUp {
                generation: 2,
                manual: true,
                force: true,
            })),
            first,
        );
        let next = c.next_pass_or_finish(&id, 3, |_| panic!("not finished"));
        assert_eq!(
            next,
            Some(FollowUp {
                generation: 4,
                manual: true,
                force: true
            })
        );
        assert_eq!(c.active_run().as_deref(), Some(id.as_str()));
        assert_eq!(c.next_pass_or_finish(&id, 4, |_| {}), None);

        // A stopped run's guard clears only its own slot.
        let id = started(c.begin(WhenActive::Skip, first));
        c.abandon("run-old", |_| panic!("not this run"));
        assert_eq!(c.active_run().as_deref(), Some(id.as_str()));
        c.abandon(&id, |_| {});
        assert!(c.active_run().is_none());
    }

    #[tokio::test]
    async fn subscribers_see_none_then_every_published_report() {
        let cleanup = StorageCleanup::default();
        let mut early = cleanup.watch();
        assert!(early.borrow_and_update().is_none());
        let report: StorageCleanupReport = serde_json::from_value(serde_json::json!({
            "trigger": "manual",
            "startedAt": "2026-12-01T00:00:00.000Z",
            "finishedAt": "2026-12-01T00:00:01.000Z",
            "entries": [],
            "counts": {"removed": 0, "kept": 0, "failed": 0},
            "omittedCount": 0,
            "bytesFreed": 0
        }))
        .unwrap();
        cleanup.publish(report.clone());
        early.changed().await.unwrap();
        assert_eq!(early.borrow_and_update().as_deref(), Some(&report));
        // A later subscriber starts from the latest report.
        assert_eq!(cleanup.watch().borrow().as_deref(), Some(&report));
        assert_eq!(cleanup.latest().as_deref(), Some(&report));
    }
}
