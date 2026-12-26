//! A thread log view kept for readers that decide from a few kinds of events (P1-03.7 (c), the
//! upstream t3code perf invariant of `e1b810e48f` #48089 / `02fe7262e0` #47115 / `ab091dfedd`
//! #47544: a command reads what it needs, never every completed run of the thread again).
//!
//! Three groups of readers use it, each with its own [Selector] (the events it keeps) and its own
//! [LogViews]: the person-only approvals of `grants.rs` (terminal.*), `control/gate.rs`
//! (control-plane writes) and `scheduled_tasks/gate.rs` (schedule writes) through [GateLogs], the
//! computer use desk (`cua/desk.rs`, `DeskEvents`), and the checks of who started a run
//! (goat2-host-ports `core/run_origin.rs`). Each used to read and decode the whole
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
//! last read always counts. What it never does again is re-read older history: every call decodes the
//! view's last line and the lines after it, and nothing before. So damage to an older line that
//! happens after the view read it does not withdraw an approval, in a sealed segment or in
//! `goat.jsonl` itself (a whole read fails closed there). Damage to the view's last line, to a later
//! line or before the view's first read refuses.
//!
//! A view belongs to one incarnation of the thread (`ThreadStore::thread_incarnation`, which
//! changes on delete, create and restore under the same id): a decision stands only when the
//! incarnation is the same before the read and after the decision, otherwise the view is read
//! again from the start, and a thread replaced twice during one call refuses the read. A store
//! that cannot tell its incarnation gets one whole read per call, as before. Every call also
//! reads the view's last line again, so a log that became unreadable fails closed.
//!
//! Memory (review P2): a view compacts as it grows. It drops the events of finished runs except
//! the cross-run state the readers still read (the gates: each person run's Always allow; the
//! desk: per app key its unrevoked Always allow and its newest revoke request), keeps every input
//! no completed run started (a resend can start a run from it), and keeps of each event only
//! the fields the readers match on. Compaction never changes an answer: the compacted events
//! decide as the whole log does. A view still holding more than [MAX_HELD] entries after a
//! compaction (thousands of Always allows, apps or unstarted inputs) is dropped after its
//! decision, so that thread is decided from one whole read per call, as before this view
//! existed: memory per thread stays bounded and the answer stays the whole log's. A selector can ask
//! to keep the newest such view ([Selector::KEEP_NEWEST_LARGE]): one per [LogViews], besides those
//! being read at that moment.
//! Compaction assumes a request is opened only while its run is live (every grant and desk
//! request id names its run, and the host opens them only for the caller's live run), so a
//! finished run's request is never opened again after its events were dropped.
//!
//! Moved out of goat2-host-core (PART_HOT W4 lane B1b); host-core re-exports it at
//! `crate::gate_log` and keeps the tests that open a whole `Host`.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, TryLockError};

use goat2_contracts::{InputId, InputSource, LogEvent, LogLine, RequestId, RunId, ThreadId};

use crate::store::{StoreError, StoreResult, ThreadStore};

/// The prefix of every grant request id (host-core `grants.rs` mints them; the gates keep only
/// these requests).
pub const GRANT_REQUEST_PREFIX: &str = "grant_";

/// Whether a request is a grant request (any attempt); the actor closes them with their run.
pub fn is_grant_request(id: &RequestId) -> bool {
    id.as_str().starts_with(GRANT_REQUEST_PREFIX)
}

/// Threads whose view is kept per [LogViews]; the least recently used goes first. Only threads
/// whose readers were called have one.
const KEPT_THREADS: usize = 256;

/// What one group of readers keeps of a thread's log, in log order. A fresh selector (its
/// `Default`) starts every view and every restart, so state it keeps (such as the inputs seen so
/// far) always describes exactly the lines folded into the view.
pub trait Selector: Default + Send + 'static {
    /// Whether the newest view past its bound stays until another one passes it, for readers that ask
    /// about one thread twice in a row and must not read its log whole the second time.
    const KEEP_NEWEST_LARGE: bool = false;
    /// The event as the readers need it, or `None` when no reader looks at it.
    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent>;
    /// Of the kept events a compaction may drop (`retirable`: events of finished runs, and of no
    /// run, before the first event of any unfinished run), the ones a later decision can still
    /// read: the readers decide only for a live run, so only effects that cross runs (an Always
    /// allow, a revoke) survive. `true` keeps the event.
    fn witnesses(&self, thread: &ThreadId, events: &[LogEvent], retirable: &[bool]) -> Vec<bool>;
    /// Rebuilds the selector's own state from the events a compaction kept.
    fn rebuild(&mut self, _kept: &[LogEvent]) {}
    /// Called for every event a compaction drops, for a selector whose readers must know that the
    /// view no longer holds it ([LogViews::with_events_or_whole]).
    fn dropped(&mut self, _event: &LogEvent) {}
    /// Whether the selector's own state is too large to keep between calls.
    fn outgrown(&self) -> bool {
        false
    }
}

/// A view compacts once it holds this many events (or finished runs); after a compaction the
/// next one waits until the view has doubled, so a thread whose live runs hold many events does
/// not compact on every line.
pub const COMPACT_AT: usize = 512;
/// The most entries (events and tracked finished runs) a view keeps between calls. A view that
/// a compaction cannot bring under it is dropped after the call's decision (whole read per call).
pub const MAX_HELD: usize = 4 * COMPACT_AT;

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
                Some(LogEvent::InputAccepted(slim_input(input)))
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
                Some(LogEvent::RequestOpened(slim_opened(opened)))
            }
            LogEvent::RequestResolved(resolved) if is_grant_request(&resolved.request_id) => {
                Some(LogEvent::RequestResolved(slim_resolved(resolved)))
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

/// A person's input as the readers match on it: its id, source and how it was made (the desk's
/// `person_started_in`); text, attachments, context records and the client request id dropped.
pub fn slim_input(input: &goat2_contracts::InputAccepted) -> goat2_contracts::InputAccepted {
    let mut input = input.clone();
    input.text = String::new();
    input.attachments = Vec::new();
    input.context_records = Vec::new();
    input.quoted_message = None;
    input.client_request_id = String::new();
    input
}

/// A request as the readers match on it: id, run, kind, origin, the app it names and whether it
/// is a code-cell approval, and of which call; the person-facing text and payloads dropped.
pub fn slim_opened(opened: &goat2_contracts::RequestOpened) -> goat2_contracts::RequestOpened {
    let mut opened = opened.clone();
    opened.item = None;
    opened.summary = String::new();
    opened.context = None;
    opened.options = None;
    opened.recommended = None;
    opened.restart_questions = None;
    opened.opened_at = None;
    opened.secret = None;
    opened.handoff = None;
    if let Some(cell) = &mut opened.code_cell_approval {
        cell.blocked_args_summary = None;
        cell.completed_steps = Vec::new();
    }
    opened
}

/// A resolution as the readers match on it: its request and outcome.
pub fn slim_resolved(
    resolved: &goat2_contracts::RequestResolved,
) -> goat2_contracts::RequestResolved {
    let mut resolved = resolved.clone();
    resolved.option_id = None;
    resolved.text = None;
    resolved.answers = None;
    resolved
}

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
    /// The entries the view holds: its events and the finished runs it tracks.
    fn held(&self) -> usize {
        self.events.len() + self.finished.len()
    }

    fn restart(&mut self, incarnation: Option<u64>) {
        self.incarnation = incarnation;
        self.seq = 0;
        self.anchor = 0;
        self.events = Vec::new();
        self.selector = S::default();
        self.finished = HashMap::new();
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

    /// Compacts once the view holds `compact_at` entries: [COMPACT_AT] at first, then twice what
    /// the last compaction kept, never more than [MAX_HELD].
    fn maybe_compact(&mut self, thread: &ThreadId) {
        if self.held() < self.compact_at {
            return;
        }
        self.compact(thread);
        self.compact_at = self.held().saturating_mul(2).clamp(COMPACT_AT, MAX_HELD);
    }

    /// Drops what no later decision reads: events of finished runs and earlier runless events,
    /// except the selector's cross-run witnesses (and the request of every resolution kept).
    /// Inputs no completed run started and everything from the first event of an unfinished run
    /// on stay as read.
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
                    LogEvent::InputDelivered(delivered)
                        if delivered.outcome == goat2_contracts::DeliveryOutcome::Accepted =>
                    {
                        run_of_input
                            .entry(&delivered.input_id)
                            .or_insert(&delivered.run_id);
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
                    LogEvent::InputSteering(steering) => Owner::Run(&steering.run_id),
                    LogEvent::InputDelivered(delivered) => Owner::Run(&delivered.run_id),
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
            // A resolution kept keeps its request: the readers match a resolution only to a
            // request they saw opened.
            let resolutions: HashSet<&RequestId> = events
                .iter()
                .zip(&keep)
                .filter_map(|(event, keep)| match event {
                    LogEvent::RequestResolved(r) if *keep => Some(&r.request_id),
                    _ => None,
                })
                .collect();
            for (event, keep) in events.iter().zip(keep.iter_mut()) {
                if let LogEvent::RequestOpened(opened) = event
                    && resolutions.contains(&opened.request_id)
                {
                    *keep = true;
                }
            }
            keep
        };
        for (event, _) in events.iter().zip(&keep).filter(|(_, keep)| !**keep) {
            self.selector.dropped(event);
        }
        self.events = events
            .into_iter()
            .zip(keep)
            .filter_map(|(event, keep)| keep.then_some(event))
            .collect();
        // The collect reuses the old allocation; give the dropped part back.
        self.events.shrink_to_fit();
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
        self.finished.shrink_to_fit();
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
    /// The view past its bound that is kept ([Selector::KEEP_NEWEST_LARGE]), last, after those that
    /// were in use when a newer one took their place.
    large: Mutex<Vec<Arc<Mutex<View<S>>>>>,
}

impl<S: Selector> Default for LogViews<S> {
    fn default() -> Self {
        LogViews {
            threads: Mutex::new(HashMap::new()),
            clock: std::sync::atomic::AtomicU64::new(0),
            large: Mutex::new(Vec::new()),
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
        self.with_events_or_whole(store, thread, |_, _| true, decide)
    }

    /// [Self::with_events] for readers whose answer may need events a compaction dropped: when
    /// `covers` says the view's events are not enough, `decide` gets those of one whole read.
    pub fn with_events_or_whole<R>(
        &self,
        store: &dyn ThreadStore,
        thread: &ThreadId,
        covers: impl Fn(&S, &[&LogEvent]) -> bool,
        decide: impl Fn(&[&LogEvent]) -> R,
    ) -> StoreResult<R> {
        let whole = || -> StoreResult<R> {
            let mut whole = View::<S>::default();
            whole.fold(&store.read_after(thread, 0)?);
            Ok(decide(&whole.events.iter().collect::<Vec<_>>()))
        };
        let shared = self.view(thread);
        let mut view = shared.lock().unwrap_or_else(|p| p.into_inner());
        view.used = self
            .clock
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..2 {
            let Some(incarnation) = store.thread_incarnation(thread) else {
                // No incarnation to bind a view to (a missing thread, or a store that cannot
                // tell): one whole read, kept for nothing, as before this view existed.
                view.restart(None);
                return whole();
            };
            if view.incarnation != Some(incarnation) {
                view.restart(Some(incarnation));
            }
            if let Err(error) = view.catch_up(store, thread) {
                view.restart(None);
                return Err(error);
            }
            let viewed = {
                let events: Vec<&LogEvent> = view.events.iter().collect();
                covers(&view.selector, &events).then(|| decide(&events))
            };
            let answer = match viewed {
                Some(answer) => answer,
                None => match whole() {
                    Ok(answer) => answer,
                    Err(error) => {
                        view.restart(None);
                        return Err(error);
                    }
                },
            };
            if store.thread_incarnation(thread) == Some(incarnation) {
                if view.held() > MAX_HELD || view.selector.outgrown() {
                    // More than a view may keep even compacted: decide from whole reads.
                    if S::KEEP_NEWEST_LARGE {
                        drop(view);
                        self.keep_newest_large(&shared);
                    } else {
                        view.restart(None);
                    }
                }
                return Ok(answer);
            }
            // Replaced (deleted, restored or created again) between the read and the decision.
            view.restart(None);
        }
        Err(StoreError::Io(std::io::Error::other(
            "the thread was replaced while its log was read",
        )))
    }

    /// Makes `view` the one kept past its bound and empties the others. It never waits for one that is
    /// in use, because the caller may hold the capability fence: that one stays listed. Its reader
    /// makes it the newest if it is still past its bound at the end, and the next call here tries
    /// again otherwise.
    fn keep_newest_large(&self, view: &Arc<Mutex<View<S>>>) {
        let mut large = self.large.lock().unwrap_or_else(|p| p.into_inner());
        large.retain(|other| {
            if Arc::ptr_eq(other, view) {
                return false;
            }
            match other.try_lock() {
                Ok(mut other) => other.restart(None),
                Err(TryLockError::Poisoned(other)) => other.into_inner().restart(None),
                Err(TryLockError::WouldBlock) => return true,
            }
            false
        });
        large.push(view.clone());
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

#[cfg(any(test, feature = "test-support"))]
impl<S: Selector> LogViews<S> {
    /// How many calls these views took so far, one that still runs included.
    pub fn calls(&self) -> u64 {
        self.clock.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What `thread`'s view holds between calls: its entries (events and finished runs) and
    /// the room allocated for them.
    pub fn retained(&self, thread: &ThreadId) -> (usize, usize) {
        let threads = self.threads.lock().unwrap_or_else(|p| p.into_inner());
        threads.get(thread).map_or((0, 0), |view| {
            let view = view.lock().unwrap_or_else(|p| p.into_inner());
            (
                view.held(),
                view.events.capacity() + view.finished.capacity(),
            )
        })
    }
}

/// Test fixtures shared by the gates' equivalence tests (grants, control, scheduled): a long
/// thread history for one gate and a decision taken from a warm view and from the whole log.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)] // Test fixture: a bad literal fails the test that built it.
pub mod fixture {
    use goat2_contracts::{
        InputId, LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome,
        RequestResolved, RunFinished, RunId, RunOutcome, RunStarted, ThreadId,
    };

    use super::{LogLine, Selector, View};

    pub fn thread() -> ThreadId {
        ThreadId::new("thr_gate_fixture".to_owned())
    }

    pub fn input(id: &str, person: bool) -> LogEvent {
        let from = if person {
            goat2_contracts::InputSource::User
        } else {
            goat2_contracts::InputSource::System
        };
        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: InputId::new(id.to_owned()),
            from,
            mode: goat2_contracts::InputMode::Followup,
            text: "x".to_owned(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: id.to_owned(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
        })
    }

    pub fn started(run: &str, inputs: &[&str]) -> LogEvent {
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run.to_owned()),
            input_ids: inputs
                .iter()
                .map(|i| InputId::new((*i).to_owned()))
                .collect(),
            generation: 1,
            engine_ref: None,
        })
    }

    pub fn finished(run: &str, outcome: RunOutcome) -> LogEvent {
        LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(run.to_owned()),
            outcome,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    }

    /// An engine-origin approval request of `run`, as the gates open them.
    pub fn opened(id: &RequestId, run: &str) -> LogEvent {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(RunId::new(run.to_owned())),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Allow this agent?".into(),
            context: Some("detail".into()),
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    }

    pub fn resolved(id: &RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(RequestResolved {
            request_id: id.clone(),
            outcome,
            option_id: None,
            text: Some("answer".into()),
            answers: None,
        })
    }

    fn attempt(base: &RequestId, n: u32) -> RequestId {
        if n == 0 {
            base.clone()
        } else {
            RequestId::new(format!("{base}_{n}"))
        }
    }

    /// Where the only cross-run Always allow of a history comes from.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Always {
        /// None at all.
        Never,
        /// A person run that completed.
        Person,
        /// A person run that was interrupted (its input is never started by a completed run).
        Interrupted,
        /// A run started from a system input.
        Bot,
        /// A person input whose first run failed, resent in a run that completed.
        Resent,
        /// Every bulk person run (more than a view may keep).
        Every,
    }

    impl Always {
        pub const ALL: [Always; 6] = [
            Always::Never,
            Always::Person,
            Always::Interrupted,
            Always::Bot,
            Always::Resent,
            Always::Every,
        ];
    }

    /// How the live run (the run the gate decides for, last in the history) stands.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Live {
        /// A person run that asked nothing yet.
        Person,
        /// A person run whose first ask was cancelled and whose second is open.
        Retrying,
        /// A person run that was declined.
        Declined,
        /// A run started from a system input.
        Bot,
    }

    impl Live {
        pub const ALL: [Live; 4] = [Live::Person, Live::Retrying, Live::Declined, Live::Bot];
    }

    /// A thread history for the gate whose request id for a run is `ask(run)`, in appends:
    /// `always` places the cross-run Always allow, then `hundreds` appends of 100 runs each
    /// (person runs answered Accept, Decline, or Cancel then Accept on attempt 1, or asking
    /// nothing, a failed run every 7th, a person input no run started after each, a bot run every
    /// 50th), and the live run `run_live`.
    pub fn gate_history(
        ask: &dyn Fn(&RunId) -> RequestId,
        always: Always,
        live: Live,
        hundreds: usize,
    ) -> (Vec<Vec<LogEvent>>, RunId) {
        let id = |run: &str| ask(&RunId::new(run.to_owned()));
        let mut chunks = Vec::new();
        let mut head = Vec::new();
        match always {
            Always::Never | Always::Every => {}
            Always::Person | Always::Interrupted => {
                let ended = if always == Always::Person {
                    RunOutcome::Completed
                } else {
                    RunOutcome::Interrupted
                };
                head.extend([
                    input("in_always", true),
                    started("run_always", &["in_always"]),
                    opened(&id("run_always"), "run_always"),
                    resolved(&id("run_always"), RequestOutcome::AcceptForSession),
                    finished("run_always", ended),
                ]);
            }
            Always::Bot => head.extend([
                input("in_always", false),
                started("run_always", &["in_always"]),
                opened(&id("run_always"), "run_always"),
                resolved(&id("run_always"), RequestOutcome::AcceptForSession),
                finished("run_always", RunOutcome::Completed),
            ]),
            Always::Resent => head.extend([
                input("in_always", true),
                started("run_first", &["in_always"]),
                finished("run_first", RunOutcome::Failed),
                started("run_always", &["in_always"]),
                opened(&id("run_always"), "run_always"),
                resolved(&id("run_always"), RequestOutcome::AcceptForSession),
                finished("run_always", RunOutcome::Completed),
            ]),
        }
        chunks.push(head);
        for chunk in 0..hundreds {
            let mut events = Vec::new();
            for n in chunk * 100..(chunk + 1) * 100 {
                let (run, inp) = (format!("run_{n}"), format!("in_{n}"));
                if n % 50 == 49 {
                    let ask = id(&run);
                    events.extend([
                        input(&inp, false),
                        started(&run, &[&inp]),
                        opened(&ask, &run),
                        resolved(&ask, RequestOutcome::Accept),
                        finished(&run, RunOutcome::Completed),
                    ]);
                    continue;
                }
                events.extend([input(&inp, true), started(&run, &[&inp])]);
                let base = id(&run);
                match n % 4 {
                    _ if always == Always::Every => events.extend([
                        opened(&base, &run),
                        resolved(&base, RequestOutcome::AcceptForSession),
                    ]),
                    0 => events
                        .extend([opened(&base, &run), resolved(&base, RequestOutcome::Accept)]),
                    1 => events.extend([
                        opened(&base, &run),
                        resolved(&base, RequestOutcome::Decline),
                    ]),
                    2 => events.extend([
                        opened(&base, &run),
                        resolved(&base, RequestOutcome::Cancel),
                        opened(&attempt(&base, 1), &run),
                        resolved(&attempt(&base, 1), RequestOutcome::Accept),
                    ]),
                    _ => {}
                }
                let outcome = if n % 7 == 3 {
                    RunOutcome::Failed
                } else {
                    RunOutcome::Completed
                };
                events.push(finished(&run, outcome));
                events.push(input(&format!("queued_{n}"), true));
            }
            chunks.push(events);
        }
        let base = id("run_live");
        let mut tail = vec![
            input("in_live", live != Live::Bot),
            started("run_live", &["in_live"]),
        ];
        match live {
            Live::Person | Live::Bot => {}
            Live::Retrying => tail.extend([
                opened(&base, "run_live"),
                resolved(&base, RequestOutcome::Cancel),
                opened(&attempt(&base, 1), "run_live"),
            ]),
            Live::Declined => tail.extend([
                opened(&base, "run_live"),
                resolved(&base, RequestOutcome::Decline),
            ]),
        }
        chunks.push(tail);
        (chunks, RunId::new("run_live".to_owned()))
    }

    /// Folds `chunks` (one thread's log, in appends) into a view of selector `S` in memory,
    /// compacting after each append as a call does, and returns `decide` on the view, `decide`
    /// on the whole log, and the entries the view holds. The view is never dropped here (even
    /// past [MAX_HELD](super::MAX_HELD)), so the compaction itself is what is compared.
    pub fn decide_both<S: Selector, R>(
        chunks: &[Vec<LogEvent>],
        decide: impl Fn(&[&LogEvent]) -> R,
    ) -> (R, R, usize) {
        let thread = thread();
        let mut view = View::<S>::default();
        let mut seq = 0u64;
        let mut whole = Vec::new();
        for chunk in chunks {
            let lines: Vec<LogLine> = chunk
                .iter()
                .map(|event| {
                    seq += 1;
                    LogLine::new(seq, "2026-12-05T00:00:00Z", event.clone())
                })
                .collect();
            view.fold(&lines);
            view.maybe_compact(&thread);
            whole.extend(lines);
        }
        let viewed = decide(&view.events.iter().collect::<Vec<_>>());
        let all: Vec<&LogEvent> = whole.iter().map(|l| &l.event).collect();
        (viewed, decide(&all), view.held())
    }
}

#[cfg(test)]
mod slim_tests {
    use super::fixture::opened;
    use super::*;
    use goat2_contracts::RequestId;

    /// The gates look at which call a card was for. Its arguments and finished steps are for the person, so the view, which
    /// stays in memory, does not hold them.
    #[test]
    fn a_kept_request_names_its_call_without_the_arguments() {
        let LogEvent::RequestOpened(mut asked) = opened(&RequestId::new("q"), "r") else {
            unreachable!()
        };
        asked.code_cell_approval = Some(
            serde_json::from_value(serde_json::json!({
                "cellId": "c", "lineageId": "l", "blockedStep": 1, "blockedPath": "terminal.list",
                "blockedArgsSummary": "{}",
                "completedSteps": [{"stepIndex": 0, "path": "a.b", "status": "completed"}],
            }))
            .unwrap(),
        );
        let cell = slim_opened(&asked).code_cell_approval.unwrap();
        assert_eq!(cell.blocked_path, "terminal.list");
        assert_eq!(cell.blocked_args_summary, None);
        assert!(cell.completed_steps.is_empty());
    }
}
