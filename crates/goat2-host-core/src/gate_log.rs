//! A thread log view kept for readers that decide from a few kinds of events (P1-03.7 (c), the
//! upstream t3code perf invariant of `e1b810e48f` #48089 / `02fe7262e0` #47115 / `ab091dfedd`
//! #47544: a command reads what it needs, never every completed run of the thread again).
//!
//! Two groups of readers use it, each with its own [Selector] (the events it keeps) and its own
//! [LogViews]: the person-only approvals of `grants.rs` (terminal.*), `control/gate.rs`
//! (control-plane writes) and `scheduled_tasks/gate.rs` (schedule writes) through [GateLogs], and
//! the computer use desk (`cua/desk.rs`, `DeskEvents`). Each used to read and decode the whole
//! `goat.jsonl` on every call: an agent polling `terminal.read` or driving an app in a long thread
//! decoded megabytes per call. A view keeps, per thread, only the selected events and the last
//! line read, so a call reads just that line and the lines written after it.
//!
//! The gates keep (everything the three `standing_in` / `person_runs` functions match on, nothing
//! else): a person's `input.accepted` with only `inputId` and `from` meaningful (text,
//! attachments and context records dropped), a `run.started` whose inputs all came from a person
//! (the only runs `person_runs` counts; `engineRef` dropped), and the `request.opened` (`item`
//! dropped) / `request.resolved` of grant requests (`grants::is_grant_request`; the gates skip
//! every other request).
//!
//! Invariant (coordinator decision dec_b88564e6e84b29f6acbd8b7dbf9e66c5, 2026-12-04): a view
//! widens access only from approvals it read intact from the thread's current log, and every call
//! reads the lines newer than the view, so a denial, decline or revoke written after the view's
//! last read always counts. What it never does again is re-read older history: a sealed segment
//! damaged after its approvals were read does not withdraw them (the old whole read failed closed
//! there).
//!
//! A view belongs to one incarnation of the thread (`ThreadStore::thread_incarnation`, which
//! changes on delete, create and restore under the same id): a decision stands only when the
//! incarnation is the same before the read and after the decision, otherwise the view is read
//! again from the start, and a thread replaced twice during one call refuses the read. A store
//! that cannot tell its incarnation gets one whole read per call, as before. Every call also
//! reads the view's last line again, so a log that became unreadable fails closed.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use goat2_contracts::{InputId, InputSource, LogEvent, LogLine, RequestId, RunId, ThreadId};

use crate::grants::is_grant_request;
use crate::store::{StoreError, StoreResult, ThreadStore};

/// Threads whose view is kept per [LogViews]; the least recently used goes first. Only threads
/// whose readers were called have one.
const KEPT_THREADS: usize = 256;

/// What one group of readers keeps of a thread's log, in log order. A fresh selector (its
/// `Default`) starts every view and every restart, so state it keeps (such as the inputs seen so
/// far) always describes exactly the lines folded into the view.
pub trait Selector: Default + Send + 'static {
    /// The event as the readers need it, or `None` when no reader looks at it.
    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent>;
    /// Of the kept events a compaction may drop (`retirable`: events of finished runs, and of no
    /// run, before the first event of any unfinished run), the ones a later decision can still
    /// read: the readers decide only for a live run, so only effects that cross runs (an Always
    /// allow, a revoke) survive. `true` keeps the event.
    fn witnesses(&self, thread: &ThreadId, events: &[LogEvent], retirable: &[bool]) -> Vec<bool>;
    /// Rebuilds the selector's own state from the events a compaction kept.
    fn rebuild(&mut self, _kept: &[LogEvent]) {}
}

/// A view compacts once it holds this many events (or finished runs); after a compaction the
/// next one waits until the view has doubled, so a thread whose live runs hold many events does
/// not compact on every line.
pub(crate) const COMPACT_AT: usize = 512;
/// Inputs not (yet) started by a completed run that a compaction keeps, newest first. A run that
/// later starts from an older one is not person-started for the readers: they ask again (the
/// restrictive side), never allow more.
const PENDING_INPUTS: usize = 256;

/// The approval gates' selector (`grants.rs`, `control/gate.rs`, `scheduled_tasks/gate.rs`).
#[derive(Default)]
pub struct GateEvents {
    /// A person's inputs so far, to keep only the runs a person started.
    person_inputs: HashSet<InputId>,
}

impl Selector for GateEvents {
    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent> {
        match event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                self.person_inputs.insert(input.input_id.clone());
                let mut input = input.clone();
                input.text = String::new();
                input.attachments = Vec::new();
                input.context_records = Vec::new();
                Some(LogEvent::InputAccepted(input))
            }
            LogEvent::RunStarted(started)
                if !started.input_ids.is_empty()
                    && started
                        .input_ids
                        .iter()
                        .all(|i| self.person_inputs.contains(i)) =>
            {
                let mut started = started.clone();
                started.engine_ref = None;
                Some(LogEvent::RunStarted(started))
            }
            LogEvent::RequestOpened(opened) if is_grant_request(&opened.request_id) => {
                let mut opened = opened.clone();
                opened.item = None;
                Some(LogEvent::RequestOpened(opened))
            }
            LogEvent::RequestResolved(resolved) if is_grant_request(&resolved.request_id) => {
                Some(event.clone())
            }
            _ => None,
        }
    }

    /// The gates read a finished run only through Always allow: a grant request of a person-
    /// started run resolved `AcceptForSession` (`standing_in`'s `always`, the same first-open /
    /// first-resolve rules). Each such pair is kept with its run's start and inputs; every
    /// other request of a finished run decides only for that run.
    fn witnesses(&self, _thread: &ThreadId, events: &[LogEvent], retirable: &[bool]) -> Vec<bool> {
        let mut keep = vec![false; events.len()];
        let mut started: HashMap<&RunId, usize> = HashMap::new();
        let mut accepted: HashMap<&InputId, usize> = HashMap::new();
        let mut open: HashMap<&RequestId, (usize, Option<&RunId>)> = HashMap::new();
        let mut resolved: HashSet<&RequestId> = HashSet::new();
        let mut always: Vec<(usize, usize, &RunId)> = Vec::new();
        for (i, event) in events.iter().enumerate() {
            match event {
                LogEvent::InputAccepted(input) => {
                    accepted.insert(&input.input_id, i);
                }
                LogEvent::RunStarted(run) => {
                    started.insert(&run.run_id, i);
                }
                LogEvent::RequestOpened(opened) if !resolved.contains(&opened.request_id) => {
                    open.entry(&opened.request_id)
                        .or_insert((i, opened.run_id.as_ref()));
                }
                LogEvent::RequestResolved(r) => {
                    if let Some((at, run)) = open.remove(&r.request_id) {
                        resolved.insert(&r.request_id);
                        if r.outcome == goat2_contracts::RequestOutcome::AcceptForSession
                            && let Some(run) = run
                        {
                            always.push((at, i, run));
                        }
                    }
                }
                _ => {}
            }
        }
        for (opened, resolved, run) in always {
            // Only a person-started run's Always allow counts; this selector keeps only those
            // runs' starts, so a run without one decides nothing across runs.
            let Some(&start) = started.get(run) else {
                continue;
            };
            keep[opened] = true;
            keep[resolved] = true;
            keep[start] = true;
            if let LogEvent::RunStarted(run) = &events[start] {
                for input in &run.input_ids {
                    if let Some(&at) = accepted.get(input) {
                        keep[at] = true;
                    }
                }
            }
        }
        keep.iter()
            .zip(retirable)
            .map(|(keep, retirable)| *keep || !*retirable)
            .collect()
    }

    fn rebuild(&mut self, kept: &[LogEvent]) {
        self.person_inputs = kept
            .iter()
            .filter_map(|e| match e {
                LogEvent::InputAccepted(input) => Some(input.input_id.clone()),
                _ => None,
            })
            .collect();
    }
}

/// The approval gates' views of this host's threads.
pub type GateLogs = LogViews<GateEvents>;

struct View<S> {
    /// The thread incarnation the view was read from.
    incarnation: Option<u64>,
    /// The highest seq folded into `events`, and a hash of that line.
    seq: u64,
    anchor: u64,
    events: Vec<LogEvent>,
    selector: S,
    /// Runs whose `run.finished` the view has read, with whether they completed (only a completed
    /// run's inputs can be dropped: a failed, interrupted or unknown run's inputs may start a
    /// later run). Kept only for runs the events still name.
    finished: HashMap<RunId, bool>,
    /// The events count at which the next compaction runs.
    compact_at: usize,
    used: u64,
}

impl<S: Selector> Default for View<S> {
    fn default() -> Self {
        View {
            incarnation: None,
            seq: 0,
            anchor: 0,
            events: Vec::new(),
            selector: S::default(),
            finished: HashMap::new(),
            compact_at: COMPACT_AT,
            used: 0,
        }
    }
}

/// Which run an event belongs to.
enum Owner<'a> {
    Run(&'a RunId),
    /// A runless request (a desk revoke) or a resolution whose request the view no longer holds.
    NoRun,
    /// An input no completed run in the view started.
    Pending,
}

fn line_hash(line: &LogLine) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(line)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

impl<S: Selector> View<S> {
    fn restart(&mut self, incarnation: Option<u64>) {
        self.incarnation = incarnation;
        self.seq = 0;
        self.anchor = 0;
        self.events.clear();
        self.selector = S::default();
        self.finished.clear();
        self.compact_at = COMPACT_AT;
    }

    /// Folds lines with `seq` past the view, oldest first.
    fn fold(&mut self, lines: &[LogLine]) {
        for line in lines {
            if line.seq <= self.seq {
                continue;
            }
            self.seq = line.seq;
            if let LogEvent::RunFinished(done) = &line.event {
                self.finished.insert(
                    done.run_id.clone(),
                    done.outcome == goat2_contracts::RunOutcome::Completed,
                );
            }
            if let Some(event) = self.selector.keep(&line.event) {
                self.events.push(event);
            }
        }
        if let Some(last) = lines.last().filter(|l| l.seq == self.seq) {
            self.anchor = line_hash(last);
        }
    }

    /// Compacts once the view holds [COMPACT_AT] events (or finished runs) since the last time.
    fn maybe_compact(&mut self, thread: &ThreadId) {
        if self.events.len() < self.compact_at && self.finished.len() < self.compact_at {
            return;
        }
        self.compact(thread);
        self.compact_at = COMPACT_AT.max(self.events.len().saturating_mul(2));
    }

    /// Drops what no later decision reads: events of finished runs and earlier runless events,
    /// except the selector's cross-run witnesses, and the oldest inputs past [PENDING_INPUTS].
    /// Everything from the first event of an unfinished run on stays as read.
    fn compact(&mut self, thread: &ThreadId) {
        let events = std::mem::take(&mut self.events);
        let keep = {
            let mut run_of_input: HashMap<&InputId, &RunId> = HashMap::new();
            let mut run_of_request: HashMap<&RequestId, Option<&RunId>> = HashMap::new();
            for event in &events {
                match event {
                    LogEvent::RunStarted(run) => {
                        for input in &run.input_ids {
                            run_of_input.insert(input, &run.run_id);
                        }
                    }
                    LogEvent::RequestOpened(opened) => {
                        run_of_request
                            .entry(&opened.request_id)
                            .or_insert(opened.run_id.as_ref());
                    }
                    _ => {}
                }
            }
            let finished = &self.finished;
            let owners: Vec<Owner<'_>> = events
                .iter()
                .map(|event| match event {
                    LogEvent::RunStarted(run) => Owner::Run(&run.run_id),
                    LogEvent::InputAccepted(input) => match run_of_input.get(&input.input_id) {
                        Some(run) if finished.get(*run) != Some(&false) => Owner::Run(run),
                        _ => Owner::Pending,
                    },
                    LogEvent::RequestOpened(opened) => {
                        opened.run_id.as_ref().map_or(Owner::NoRun, Owner::Run)
                    }
                    LogEvent::RequestResolved(r) => match run_of_request.get(&r.request_id) {
                        Some(Some(run)) => Owner::Run(run),
                        _ => Owner::NoRun,
                    },
                    _ => Owner::NoRun,
                })
                .collect();
            let boundary = owners
                .iter()
                .position(|o| matches!(o, Owner::Run(run) if !finished.contains_key(*run)))
                .unwrap_or(owners.len());
            let retirable: Vec<bool> = owners
                .iter()
                .enumerate()
                .map(|(i, o)| i < boundary && !matches!(o, Owner::Pending))
                .collect();
            let mut keep = self.selector.witnesses(thread, &events, &retirable);
            // Inputs no completed run started: the newest PENDING_INPUTS stay.
            let mut pending = 0usize;
            for i in (0..events.len()).rev() {
                if keep[i] && matches!(owners[i], Owner::Pending) {
                    pending += 1;
                    if pending > PENDING_INPUTS {
                        keep[i] = false;
                    }
                }
            }
            keep
        };
        self.events = events
            .into_iter()
            .zip(keep)
            .filter_map(|(event, keep)| keep.then_some(event))
            .collect();
        let named: HashSet<&RunId> = self
            .events
            .iter()
            .filter_map(|e| match e {
                LogEvent::RunStarted(run) => Some(&run.run_id),
                LogEvent::RequestOpened(opened) => opened.run_id.as_ref(),
                _ => None,
            })
            .collect();
        self.finished.retain(|run, _| named.contains(run));
        self.selector.rebuild(&self.events);
    }

    /// Reads the view's last line again and the lines after it; another line at that seq starts
    /// the view over from the log's first line.
    fn catch_up(&mut self, store: &dyn ThreadStore, thread: &ThreadId) -> StoreResult<()> {
        let mut lines = store.read_after(thread, self.seq.saturating_sub(1))?;
        if self.seq > 0 {
            let same = lines
                .first()
                .is_some_and(|l| l.seq == self.seq && line_hash(l) == self.anchor);
            if same {
                lines.remove(0);
            } else {
                self.restart(self.incarnation);
                lines = store.read_after(thread, 0)?;
            }
        }
        self.fold(&lines);
        self.maybe_compact(thread);
        Ok(())
    }
}

/// One group of readers' views of this host's threads.
pub struct LogViews<S> {
    threads: Mutex<HashMap<ThreadId, Arc<Mutex<View<S>>>>>,
    clock: std::sync::atomic::AtomicU64,
}

impl<S: Selector> Default for LogViews<S> {
    fn default() -> Self {
        LogViews {
            threads: Mutex::new(HashMap::new()),
            clock: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl<S: Selector> LogViews<S> {
    /// Calls `decide` with the selected events of `thread`'s log, in log order, after reading the
    /// view's last line and the lines written since. The answer is returned only when the thread
    /// is the same incarnation before the read and after `decide`; a read error drops the view
    /// and is returned.
    pub fn with_events<R>(
        &self,
        store: &dyn ThreadStore,
        thread: &ThreadId,
        decide: impl Fn(&[&LogEvent]) -> R,
    ) -> StoreResult<R> {
        let view = self.view(thread);
        let mut view = view.lock().unwrap_or_else(|p| p.into_inner());
        view.used = self
            .clock
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..2 {
            let Some(incarnation) = store.thread_incarnation(thread) else {
                // No incarnation to bind a view to (a missing thread, or a store that cannot
                // tell): one whole read, kept for nothing, as before this view existed.
                view.restart(None);
                let lines = store.read_after(thread, 0)?;
                let mut whole = View::<S>::default();
                whole.fold(&lines);
                let events: Vec<&LogEvent> = whole.events.iter().collect();
                return Ok(decide(&events));
            };
            if view.incarnation != Some(incarnation) {
                view.restart(Some(incarnation));
            }
            if let Err(error) = view.catch_up(store, thread) {
                view.restart(None);
                return Err(error);
            }
            let answer = {
                let events: Vec<&LogEvent> = view.events.iter().collect();
                decide(&events)
            };
            if store.thread_incarnation(thread) == Some(incarnation) {
                return Ok(answer);
            }
            // Replaced (deleted, restored or created again) between the read and the decision.
            view.restart(None);
        }
        Err(StoreError::Io(std::io::Error::other(
            "the thread was replaced while its log was read",
        )))
    }

    fn view(&self, thread: &ThreadId) -> Arc<Mutex<View<S>>> {
        let mut threads = self.threads.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(view) = threads.get(thread) {
            return view.clone();
        }
        if threads.len() >= KEPT_THREADS {
            let oldest = threads
                .iter()
                .min_by_key(|(_, v)| v.try_lock().map(|v| v.used).unwrap_or(u64::MAX))
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                threads.remove(&oldest);
            }
        }
        threads
            .entry(thread.clone())
            .or_insert_with(|| Arc::new(Mutex::new(View::default())))
            .clone()
    }
}

#[cfg(test)]
impl<S: Selector> LogViews<S> {
    /// What `thread`'s view holds: its events and the finished runs it tracks.
    pub(crate) fn retained(&self, thread: &ThreadId) -> usize {
        let threads = self.threads.lock().unwrap_or_else(|p| p.into_inner());
        threads.get(thread).map_or(0, |view| {
            let view = view.lock().unwrap_or_else(|p| p.into_inner());
            view.events.len() + view.finished.len()
        })
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{RequestOutcome, RequestResolved, RunId};

    use super::*;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::grants::{Grant, Standing};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use crate::test_store::{Counting, created, filler};

    /// P1-03.7 (c): a gated call (terminal.read polled by an agent) reads the lines written since
    /// the previous call, never the whole log again, and still sees a new decision and a thread
    /// created again under the same id.
    #[test]
    fn a_repeated_gate_check_reads_only_new_lines_and_sees_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let counting = Arc::new(Counting::open(dir.path()));
        let store: Arc<dyn ThreadStore> = counting.clone();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_log".to_owned());
        let run = RunId::new("run_gate_log".to_owned());
        store.create(&thread, created()).unwrap();
        for chunk in filler(2_000).chunks(200) {
            store.append(&thread, chunk.to_vec()).unwrap();
        }

        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        for round in 0..3 {
            store.append(&thread, filler(2)).unwrap();
            counting.take_read();
            assert_eq!(ask(), Standing::Pending(request.clone()));
            let read = counting.take_read();
            assert!(
                read <= 8,
                "check {round} after the first read {read} log lines of a 2,000-line thread"
            );
        }

        store
            .append(
                &thread,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: request.clone(),
                    outcome: RequestOutcome::Accept,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        store.delete(&thread).unwrap();
        store.create(&thread, created()).unwrap();
        assert!(
            matches!(ask(), Standing::Pending(_)),
            "a thread created again under the same id keeps no approval of the old one"
        );
    }
    /// Copies a folder tree (a staged snapshot of a thread folder).
    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    /// Review r1 P1: a thread restored from a snapshot taken before an approval keeps its epoch
    /// and seqs; once its head passes the view's, the gate must still answer from the restored log.
    #[test]
    fn a_restored_snapshot_never_reuses_a_cached_approval() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_restore".to_owned());
        let run = RunId::new("run_gate_restore".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-gate");
        copy_tree(&threads.join(thread.as_str()), &staged);

        store
            .append(
                &thread,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: request.clone(),
                    outcome: RequestOutcome::Accept,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        store.delete(&thread).unwrap();
        store.restore_from_staged_dir(&thread, &staged).unwrap();
        store.append(&thread, filler(5)).unwrap();
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "the restored log holds the open request and no approval"
        );
    }

    /// Review r1 P1: a warm view still reads the log, so a log that became unreadable fails the
    /// gate closed as the whole read did.
    #[test]
    fn an_unreadable_log_fails_the_gate_after_the_view_is_warm() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_unreadable".to_owned());
        let run = RunId::new("run_gate_unreadable".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None);
        assert!(matches!(ask(), Ok(Standing::Pending(_))));
        assert!(matches!(ask(), Ok(Standing::Pending(_))));

        let log = dir
            .path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl");
        std::fs::rename(&log, log.with_extension("moved")).unwrap();
        assert!(
            ask().is_err(),
            "a gate never answers from a log it cannot read"
        );
    }
    fn open_host(dir: &std::path::Path, store: Arc<dyn ThreadStore>) -> Host {
        Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap()
    }

    fn resolved(request: &goat2_contracts::RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(RequestResolved {
            request_id: request.clone(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    }

    /// Coordinator condition (dec_b88564e6e84b29f6acbd8b7dbf9e66c5): the thread deleted and
    /// restored from a snapshot without the approval between the view's read and its decision;
    /// the decision must come from the restored log.
    #[test]
    fn a_restore_between_the_read_and_the_decision_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let counting = Arc::new(Counting::open(dir.path()));
        let store: Arc<dyn ThreadStore> = counting.clone();
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_race".to_owned());
        let run = RunId::new("run_gate_race".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-race");
        copy_tree(&threads.join(thread.as_str()), &staged);
        store
            .append(&thread, vec![resolved(&request, RequestOutcome::Accept)])
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        let (id, staged_dir) = (thread.clone(), staged.clone());
        *counting.after_read.lock().unwrap() = Some(Box::new(move |inner: &LaneAStore| {
            inner.delete(&id).unwrap();
            inner.restore_from_staged_dir(&id, &staged_dir).unwrap();
        }));
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "a decision read before a restore is never used"
        );
        assert!(
            counting.after_read.lock().unwrap().is_none(),
            "the restore ran"
        );
    }

    /// Coordinator condition: a restored log whose last line is byte for byte the view's last
    /// line but whose earlier lines differ (here: the approval is gone) is read from the start.
    #[test]
    fn a_restored_log_with_the_same_last_line_and_other_history_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_same_tail".to_owned());
        let run = RunId::new("run_gate_same_tail".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let approval = store
            .append(&thread, vec![resolved(&request, RequestOutcome::Accept)])
            .unwrap()
            .lines[0]
            .seq;
        store.append(&thread, filler(3)).unwrap();
        assert_eq!(ask(), Standing::Allowed);

        // The same folder with the approval line swapped for another line of the same seq and time.
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-same-tail");
        copy_tree(&threads.join(thread.as_str()), &staged);
        let log_path = staged.join("goat.jsonl");
        let text = std::fs::read_to_string(&log_path).unwrap();
        let mut swapped = 0;
        let edited: Vec<String> = text
            .lines()
            .map(|raw| match serde_json::from_str::<LogLine>(raw) {
                Ok(mut line) if line.seq == approval => {
                    swapped += 1;
                    line.event = filler(1).remove(0);
                    serde_json::to_string(&line).unwrap()
                }
                _ => raw.to_owned(),
            })
            .collect();
        assert_eq!(swapped, 1);
        std::fs::write(&log_path, format!("{}\n", edited.join("\n"))).unwrap();

        store.delete(&thread).unwrap();
        store.restore_from_staged_dir(&thread, &staged).unwrap();
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "the restored log holds no approval"
        );
    }

    /// Coordinator condition: a decline written after the view's last read counts at once.
    #[test]
    fn a_decline_after_the_views_last_read_is_honoured() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_decline".to_owned());
        let run = RunId::new("run_gate_decline".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        assert_eq!(ask(), Standing::Pending(request.clone()));
        store
            .append(&thread, vec![resolved(&request, RequestOutcome::Decline)])
            .unwrap();
        assert_eq!(ask(), Standing::Declined);
    }
    fn input(id: &str, from: &str) -> LogEvent {
        let from = if from == "user" {
            InputSource::User
        } else {
            InputSource::System
        };
        LogEvent::InputAccepted(
            serde_json::from_value(serde_json::json!({
                "inputId": id, "from": from, "mode": "followup", "text": "x", "clientRequestId": id,
            }))
            .unwrap(),
        )
    }

    fn started(run: &str, input: &str) -> LogEvent {
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: RunId::new(run.to_owned()),
            input_ids: vec![InputId::new(input.to_owned())],
            generation: 1,
            engine_ref: None,
        })
    }

    fn finished(run: &str, outcome: goat2_contracts::RunOutcome) -> LogEvent {
        LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: RunId::new(run.to_owned()),
            outcome,
            stopped_by: None,
            reason: None,
            token_usage: None,
        })
    }

    fn grant_asked(
        thread: &ThreadId,
        run: &str,
        grant: Grant,
    ) -> (goat2_contracts::RequestId, LogEvent) {
        let id = crate::grants::request_id(thread, &RunId::new(run.to_owned()), grant);
        let opened = LogEvent::RequestOpened(goat2_contracts::RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(RunId::new(run.to_owned())),
            item_id: None,
            kind: goat2_contracts::RequestKind::Approval,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(goat2_contracts::RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        });
        (id, opened)
    }

    /// One finished person run that asked for `grant` and got `outcome`.
    fn asked_run(
        thread: &ThreadId,
        n: usize,
        grant: Grant,
        outcome: RequestOutcome,
    ) -> Vec<LogEvent> {
        let (run, inp) = (format!("run_{n}"), format!("in_{n}"));
        let (id, opened) = grant_asked(thread, &run, grant);
        vec![
            input(&inp, "user"),
            started(&run, &inp),
            opened,
            resolved(&id, outcome),
            finished(&run, goat2_contracts::RunOutcome::Completed),
        ]
    }

    /// P1-03.7 (c) review P2: a thread with thousands of person runs, each asking for a grant,
    /// keeps a bounded gate view (it used to keep every input, run start and request).
    #[test]
    fn a_long_thread_keeps_the_gate_view_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_bounded".to_owned());
        store.create(&thread, created()).unwrap();
        let catch_up = || {
            host.inner
                .gate_logs
                .with_events(store.as_ref(), &thread, |_| ())
                .unwrap()
        };
        for chunk in 0..12 {
            let mut events = Vec::new();
            for n in chunk * 250..(chunk + 1) * 250 {
                let outcome = if n % 2 == 0 {
                    RequestOutcome::Accept
                } else {
                    RequestOutcome::Decline
                };
                events.extend(asked_run(&thread, n, Grant::TerminalRead, outcome));
            }
            store.append(&thread, events).unwrap();
            catch_up();
        }
        let held = host.inner.gate_logs.retained(&thread);
        assert!(
            held <= 2 * COMPACT_AT,
            "the view holds {held} entries after 3,000 runs"
        );
    }

    /// The compacted view answers every gate question for the live run as the whole log does:
    /// an early person run's Always allow still holds, a non-person run's does not, and a run
    /// resent from an interrupted run's input is still person-started.
    #[test]
    fn a_compacted_gate_view_decides_as_the_whole_log() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_same".to_owned());
        store.create(&thread, created()).unwrap();
        let mut head = Vec::new();
        head.extend(asked_run(
            &thread,
            0,
            Grant::TerminalRead,
            RequestOutcome::AcceptForSession,
        ));
        let (id, opened) = grant_asked(&thread, "run_bot", Grant::TerminalOperate);
        head.extend([
            input("in_bot", "system"),
            started("run_bot", "in_bot"),
            opened,
            resolved(&id, RequestOutcome::AcceptForSession),
            finished("run_bot", goat2_contracts::RunOutcome::Completed),
        ]);
        head.extend(asked_run(
            &thread,
            1,
            Grant::TerminalOperate,
            RequestOutcome::Decline,
        ));
        store.append(&thread, head).unwrap();
        for chunk in 0..6 {
            let mut events = Vec::new();
            for n in 2 + chunk * 200..2 + (chunk + 1) * 200 {
                let outcome = match n % 3 {
                    0 => RequestOutcome::Accept,
                    1 => RequestOutcome::Decline,
                    _ => RequestOutcome::Cancel,
                };
                events.extend(asked_run(&thread, n, Grant::TerminalOperate, outcome));
            }
            store.append(&thread, events).unwrap();
            host.inner
                .gate_logs
                .with_events(store.as_ref(), &thread, |_| ())
                .unwrap();
        }
        let (live_ask, live_opened) = grant_asked(&thread, "run_live", Grant::TerminalOperate);
        store
            .append(
                &thread,
                vec![
                    input("in_live", "user"),
                    started("run_live", "in_live"),
                    live_opened,
                ],
            )
            .unwrap();
        let live = RunId::new("run_live".to_owned());
        let whole = store.read_after(&thread, 0).unwrap();
        let whole: Vec<&LogEvent> = whole.iter().map(|l| &l.event).collect();
        for grant in [Grant::TerminalRead, Grant::TerminalOperate] {
            let viewed = host
                .inner
                .gate_logs
                .with_events(store.as_ref(), &thread, |events| {
                    crate::grants::standing_in(events, &thread, &live, grant)
                })
                .unwrap();
            assert_eq!(
                viewed,
                crate::grants::standing_in(&whole, &thread, &live, grant)
            );
        }
        assert_eq!(
            crate::grants::standing_in(&whole, &thread, &live, Grant::TerminalRead),
            Standing::Allowed
        );
        assert_eq!(
            crate::grants::standing_in(&whole, &thread, &live, Grant::TerminalOperate),
            Standing::Pending(live_ask)
        );
        let held = host.inner.gate_logs.retained(&thread);
        assert!(
            held < whole.len() / 4,
            "the view holds {held} of {} lines",
            whole.len()
        );
    }
}
