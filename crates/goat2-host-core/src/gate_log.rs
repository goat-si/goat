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

use goat2_contracts::{InputId, InputSource, LogEvent, LogLine, ThreadId};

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
}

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
            used: 0,
        }
    }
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
    }

    /// Folds lines with `seq` past the view, oldest first.
    fn fold(&mut self, lines: &[LogLine]) {
        for line in lines {
            if line.seq <= self.seq {
                continue;
            }
            self.seq = line.seq;
            if let Some(event) = self.selector.keep(&line.event) {
                self.events.push(event);
            }
        }
        if let Some(last) = lines.last().filter(|l| l.seq == self.seq) {
            self.anchor = line_hash(last);
        }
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
}
