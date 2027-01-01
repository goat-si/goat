//! Fail-closed `FullAccess` CUA ancestry and recursive run-provenance verification, plus the
//! bounded in-memory tracker for MCP-dispatched `(sender_thread_id, sender_run_id)` bindings.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, InputId, InputSource, LaunchLineageKind, LaunchLineageVia,
    LogEvent, LogLine, RunId, RuntimeMode, ThreadCard, ThreadId, ThreadKind,
};
use sha2::{Digest as _, Sha256};

use super::{
    DeskEvents, DispatchedInputRef, RemoteLaunchOrigin, RunInputProvenance,
    inspect_run_inputs_with_origin, person_facing_thread,
};
use crate::gate_log::LogViews;
use crate::store::ThreadStore;

const MAX_DISPATCHED_INPUT_RUNS: usize = 4096;
const MAX_CUA_ANCESTRY_DEPTH: usize = 32;
const MAX_VERIFIED_PROVENANCE_RUNS: usize = 64;

/// When a dispatch (a launch, a start, a send, a report) left its sender run. The sender run is
/// judged as it stood at that point: a person's input it accepted later does not vouch for the
/// dispatch (owner 2026-12-11).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DispatchPoint {
    /// The sender thread's last log seq when the host recorded the dispatch: exact.
    Seq(u64),
    /// Without dispatch timing after eviction, restart or a key-only wake, no sender steer counts
    /// as personal. The target timestamp comes later and could admit an intervening steer.
    Unknown,
}

impl DispatchPoint {
    fn from_seq(seq: Option<u64>) -> Self {
        seq.map_or(DispatchPoint::Unknown, DispatchPoint::Seq)
    }

    /// Whether this point comes after `line` was written.
    fn is_after(&self, line: &LogLine) -> bool {
        match self {
            DispatchPoint::Seq(seq) => line.seq <= *seq,
            DispatchPoint::Unknown => false,
        }
    }
}

/// The inputs steered into `run` that the run had not accepted at `point`: no
/// `input.delivered {steer, accepted}` for `run` written before it.
fn late_steers(lines: &[LogLine], run: &RunId, point: &DispatchPoint) -> HashSet<InputId> {
    let mut steered = HashSet::new();
    let mut on_time = HashSet::new();
    for line in lines {
        match &line.event {
            LogEvent::InputSteering(s) if &s.run_id == run => {
                steered.insert(s.input_id.clone());
            }
            LogEvent::InputDelivered(d)
                if &d.run_id == run && d.delivered_as == DeliveredAs::Steer =>
            {
                steered.insert(d.input_id.clone());
                if d.outcome == DeliveryOutcome::Accepted && point.is_after(line) {
                    on_time.insert(d.input_id.clone());
                }
            }
            _ => {}
        }
    }
    steered.retain(|id| !on_time.contains(id));
    steered
}

/// The sender run a dispatched input came from, and when it left that run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchedSender {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub point: DispatchPoint,
}

/// FIFO eviction preserves recent provenance bindings on overflow.
struct BoundedFifoMap<K, V> {
    entries: HashMap<K, (V, u64)>,
    order: VecDeque<(K, u64)>,
    next_seq: u64,
    cap: usize,
}

impl<K, V> BoundedFifoMap<K, V>
where
    K: Eq + Hash + Clone,
{
    fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            next_seq: 0,
            cap: cap.max(1),
        }
    }

    fn insert(&mut self, key: K, value: V) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.entries.insert(key.clone(), (value, seq));
        self.order.push_back((key, seq));
        while self.entries.len() > self.cap {
            let Some((oldest_key, oldest_seq)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&oldest_key)
                .is_some_and(|(_, cur_seq)| *cur_seq == oldest_seq)
            {
                self.entries.remove(&oldest_key);
            }
        }
        if self.order.len() > self.cap.saturating_mul(4) {
            let entries = &self.entries;
            self.order
                .retain(|(k, s)| entries.get(k).is_some_and(|(_, cur)| cur == s));
        }
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        self.entries.remove(key).map(|(v, _)| v)
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(v, _)| v)
    }
}

/// Track authenticated local MCP sender threads and runs for launches, sends, continuations, wakes
/// and reports. FIFO eviction requires prompting if provenance can no longer be verified.
pub struct DispatchedInputRuns {
    inner: Mutex<DispatchedInputRunsInner>,
}

impl Default for DispatchedInputRuns {
    fn default() -> Self {
        Self::with_capacity(MAX_DISPATCHED_INPUT_RUNS)
    }
}

struct DispatchedInputRunsInner {
    pending_by_key: BoundedFifoMap<(ThreadId, String), DispatchedSender>,
    by_input_id: BoundedFifoMap<(ThreadId, InputId), DispatchedSender>,
    owner_words: BoundedFifoMap<(ThreadId, String), ()>,
}

impl DispatchedInputRuns {
    fn with_capacity(cap: usize) -> Self {
        Self {
            inner: Mutex::new(DispatchedInputRunsInner {
                pending_by_key: BoundedFifoMap::new(cap),
                by_input_id: BoundedFifoMap::new(cap),
                owner_words: BoundedFifoMap::new(cap),
            }),
        }
    }

    /// Records a dispatch from `sender_run` before its input reaches `target_thread`;
    /// `sender_seq` is the sender thread's last log seq right now (None: unknown, which only
    /// makes the check stricter).
    pub fn record_pending(
        &self,
        target_thread: &ThreadId,
        client_request_id: &str,
        sender_thread: &ThreadId,
        sender_run: &RunId,
        sender_seq: Option<u64>,
    ) {
        if client_request_id.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_by_key.insert(
            (target_thread.clone(), client_request_id.to_owned()),
            DispatchedSender {
                thread_id: sender_thread.clone(),
                run_id: sender_run.clone(),
                point: DispatchPoint::from_seq(sender_seq),
            },
        );
    }

    pub fn bind(
        &self,
        target_thread: &ThreadId,
        client_request_id: &str,
        input_id: &InputId,
        sender_thread: &ThreadId,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = (target_thread.clone(), client_request_id.to_owned());
        if let Some(recorded) = guard.pending_by_key.remove(&key)
            && &recorded.thread_id == sender_thread
        {
            guard
                .by_input_id
                .insert((target_thread.clone(), input_id.clone()), recorded);
        }
    }

    /// Remembers whether the words `what` on `thread` are those of this machine's owner. It is an answer, the edit of a
    /// queued message ([super::answer_words], [super::edit_words]) or the key of a message, and the log does not say whose
    /// they are. What nobody remembers, as after a restart, counts as somebody else's.
    pub fn note_owner_words(&self, thread: &ThreadId, what: String, are_theirs: bool) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = (thread.clone(), what);
        if are_theirs {
            guard.owner_words.insert(key, ());
        } else {
            guard.owner_words.remove(&key);
        }
    }

    pub fn are_owner_words(&self, thread: &ThreadId, what: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = (thread.clone(), what.to_owned());
        guard.owner_words.get(&key).is_some()
    }

    pub fn lookup(&self, target_thread: &ThreadId, input_id: &InputId) -> Option<DispatchedSender> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .by_input_id
            .get(&(target_thread.clone(), input_id.clone()))
            .cloned()
    }
}

/// Host capabilities needed to evaluate `FullAccess` CUA thread ancestry and run provenance.
#[async_trait]
pub trait CuaProvenanceHost: Send + Sync {
    fn store(&self) -> Arc<dyn ThreadStore>;
    fn card_in_plan_mode(&self, card: &ThreadCard) -> bool;
    /// True when the card has no bot lineage OR its bot resolves to a `BotTrustOrigin::LocalOwner`
    /// profile (fails closed on untrusted or orphaned bots).
    fn bot_lineage_is_local_owner(&self, thread_id: &ThreadId, card: &ThreadCard) -> bool;
    /// Whether the thread is one of a bot that is archived.
    fn is_archived_bot(&self, thread_id: &ThreadId, card: &ThreadCard) -> bool;
    async fn is_scheduled_task_origin(&self, thread_id: &ThreadId, run_id: &RunId) -> bool;
    fn lookup_dispatched_input(
        &self,
        thread_id: &ThreadId,
        input_id: &InputId,
    ) -> Option<DispatchedSender>;
    /// Who launched `thread_id` from another machine, when that machine vouched for the launching
    /// run (`remote_dispatch.inside_origin/1`).
    fn vouched_remote_launcher(&self, thread_id: &ThreadId) -> Option<ThreadId>;
    /// Whether that machine vouched for the agent input with `key` on `thread_id`: its launch message, or
    /// one message the launcher sent later.
    fn vouched_remote_input(&self, thread_id: &ThreadId, key: &str) -> bool;
    /// The finished runs known to have no outsider behind them.
    fn clean_runs(&self) -> &super::CleanRuns;
    /// Whether the host remembers these words as the owner's ([DispatchedInputRuns::note_owner_words]).
    fn are_owner_words(&self, thread_id: &ThreadId, what: &str) -> bool;
    /// Whether an agent answered the engine in the middle of this run. The log says so only after the engine knows.
    fn agent_answered(&self, thread_id: &ThreadId, run_id: &RunId) -> bool;
}

struct RunAncestry {
    local_ancestors: HashSet<ThreadId>,
    remote_launch: Option<RemoteLaunchOrigin>,
}

fn full_access_cua_ancestry_inner<H: CuaProvenanceHost>(
    host: &H,
    thread_id: &ThreadId,
    visited: &mut HashSet<ThreadId>,
    allow_remote_user_launch: bool,
) -> Option<RunAncestry> {
    let mut ancestors = HashSet::new();
    let mut current = thread_id.clone();

    loop {
        if !visited.insert(current.clone()) || visited.len() > MAX_CUA_ANCESTRY_DEPTH {
            return None;
        }
        if goat2_contracts::is_external_channel_thread_id(current.as_str()) {
            return None;
        }
        let card = host.store().card(&current)?;
        if host.card_in_plan_mode(&card) || card.engine.runtime_mode != RuntimeMode::FullAccess {
            return None;
        }
        if card
            .forked_from
            .as_ref()
            .is_some_and(|f| goat2_contracts::is_external_channel_thread_id(f.thread_id.as_str()))
        {
            return None;
        }
        if !host.bot_lineage_is_local_owner(&current, &card) {
            return None;
        }

        match (&card.parent, &card.launched_by) {
            (None, None) => {
                if !person_facing_thread(&card) {
                    return None;
                }
                if let Some(side_of) = &card.side_chat_of {
                    full_access_cua_ancestry_inner(
                        host,
                        side_of,
                        visited,
                        allow_remote_user_launch,
                    )?;
                }
                return Some(RunAncestry {
                    local_ancestors: ancestors,
                    remote_launch: None,
                });
            }
            (Some(parent_ref), None) => {
                if card.kind != ThreadKind::Worker {
                    return None;
                }
                let next = parent_ref.thread_id.clone();
                ancestors.insert(next.clone());
                current = next;
            }
            (None, Some(lineage)) => {
                if card.kind != ThreadKind::User
                    || lineage.kind != LaunchLineageKind::Launch
                    || lineage.via == Some(LaunchLineageVia::DelegateTask)
                    || lineage.thread_id.as_str().is_empty()
                {
                    return None;
                }
                if lineage.environment_id.is_some() {
                    if !allow_remote_user_launch
                        || goat2_contracts::is_external_channel_thread_id(
                            lineage.thread_id.as_str(),
                        )
                        || goat2_contracts::is_unlinked_external_channel_thread_id(
                            lineage.thread_id.as_str(),
                        )
                    {
                        return None;
                    }
                    if let Some(side_of) = &card.side_chat_of {
                        full_access_cua_ancestry_inner(
                            host,
                            side_of,
                            visited,
                            allow_remote_user_launch,
                        )?;
                    }
                    let remote_launch = (current == *thread_id).then(|| RemoteLaunchOrigin {
                        thread_id: current.clone(),
                        origin_thread_id: lineage.thread_id.as_str().to_owned(),
                    });
                    return Some(RunAncestry {
                        local_ancestors: ancestors,
                        remote_launch,
                    });
                }
                let next = ThreadId::new(lineage.thread_id.as_str());
                ancestors.insert(next.clone());
                current = next;
            }
            (Some(_), Some(_)) => return None,
        }
    }
}

/// Walks `thread_id`'s local ancestry (`parent` or local `launched_by`) up to a top-level
/// `person_facing_thread`. Returns `Some(ancestors)` (strictly above `thread_id`) only when every
/// hop stays local, non-Plan, `RuntimeMode::FullAccess`, non-external, and local-owner.
pub fn full_access_cua_ancestry<H: CuaProvenanceHost>(
    host: &H,
    thread_id: &ThreadId,
) -> Option<HashSet<ThreadId>> {
    let mut visited = HashSet::new();
    full_access_cua_ancestry_inner(host, thread_id, &mut visited, false)
        .map(|ancestry| ancestry.local_ancestors)
}

fn full_access_cua_run_ancestry<H: CuaProvenanceHost>(
    host: &H,
    thread_id: &ThreadId,
) -> Option<RunAncestry> {
    let mut visited = HashSet::new();
    full_access_cua_ancestry_inner(host, thread_id, &mut visited, true)
}

/// Whether `thread_id` (and its entire local ancestry chain, if dispatched) is eligible for
/// `RuntimeMode::FullAccess` Computer Use admission.
pub fn is_full_access_cua_thread<H: CuaProvenanceHost>(host: &H, thread_id: &ThreadId) -> bool {
    full_access_cua_ancestry(host, thread_id).is_some()
}

/// App and window mentions require a local, undispatched person-facing thread in FullAccess
/// outside Plan mode.
pub fn is_top_level_full_access_person_facing_thread<H: CuaProvenanceHost>(
    host: &H,
    thread_id: &ThreadId,
) -> bool {
    let Some(card) = host.store().card(thread_id) else {
        return false;
    };
    card.parent.is_none()
        && card.launched_by.is_none()
        && person_facing_thread(&card)
        && is_full_access_cua_thread(host, thread_id)
}

fn parse_parent_run_from_item_id(by_item_id: &str) -> Option<RunId> {
    let rest = by_item_id.strip_prefix("mcp:")?;
    let (run_id, _) = rest.split_once(":thread.start:")?;
    (!run_id.is_empty()).then(|| RunId::new(run_id.to_owned()))
}

pub(super) fn resolve_durable_creation_sender_run(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    dep: &DispatchedInputRef,
) -> Option<DispatchedSender> {
    let card = store.card(thread_id)?;
    let lines = store.read_after(thread_id, 0).ok()?;
    let input = lines.iter().find_map(|line| match &line.event {
        LogEvent::InputAccepted(i) if i.input_id == dep.input_id => Some(i),
        _ => None,
    })?;
    if input.sender_thread_id.as_ref() != Some(&dep.sender_thread_id) {
        return None;
    }
    // Nothing durable records when the dispatch left the sender run: judge it without any of
    // its mid-run person steers (fail closed).
    let sender = |run_id: RunId| DispatchedSender {
        thread_id: dep.sender_thread_id.clone(),
        run_id,
        point: DispatchPoint::Unknown,
    };
    if let Some(lineage) = &card.launched_by
        && lineage.environment_id.is_none()
        && lineage.kind == LaunchLineageKind::Launch
        && lineage.thread_id.as_str() == dep.sender_thread_id.as_str()
        && let Some(run_text) = &lineage.run_id
        && !run_text.as_str().is_empty()
    {
        let exact_default = format!("mcp:{thread_id}:launch");
        let keyed_prefix = format!("mcp:{}:launch:", dep.sender_thread_id);
        if input.from == InputSource::User
            && (input.client_request_id == exact_default
                || input.client_request_id.starts_with(&keyed_prefix))
        {
            return Some(sender(RunId::new(run_text.as_str())));
        }
    }
    if let Some(parent_ref) = &card.parent
        && parent_ref.thread_id == dep.sender_thread_id
        && let Some(parent_run) = parse_parent_run_from_item_id(parent_ref.by_item_id.as_str())
    {
        let start_key = format!("mcp:{thread_id}:start");
        if input.from == InputSource::System && input.client_request_id == start_key {
            return Some(sender(parent_run));
        }
    }
    None
}

fn resolve_durable_question_child_run(
    store: &dyn ThreadStore,
    child_thread_id: &ThreadId,
    request_id_sha256: &str,
) -> Option<RunId> {
    let lines = store.read_after(child_thread_id, 0).ok()?;
    lines.iter().find_map(|line| match &line.event {
        LogEvent::RequestOpened(opened) => {
            let digest = format!("{:x}", Sha256::digest(opened.request_id.as_str()));
            if digest == request_id_sha256 {
                opened.run_id.clone().filter(|r| !r.as_str().is_empty())
            } else {
                None
            }
        }
        _ => None,
    })
}

/// One provenance check's walk: the runs on the current path (cycle guard) and the runs already
/// verified, each at the dispatch point it was judged at.
#[derive(Default)]
struct ProvenanceWalk {
    active_stack: HashSet<(ThreadId, RunId)>,
    verified_runs: HashSet<(ThreadId, RunId, Option<DispatchPoint>)>,
}

/// `point` is None for the run asking (depth 0, judged as it stands now) and the dispatch point
/// for every sender run above it.
async fn is_full_access_cua_run_inner<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
    point: Option<&DispatchPoint>,
    depth: usize,
    walk: &mut ProvenanceWalk,
) -> bool {
    let key = (thread_id.clone(), run_id.clone());
    let verified_key = (thread_id.clone(), run_id.clone(), point.cloned());
    if walk.verified_runs.contains(&verified_key) {
        return true;
    }
    if depth >= MAX_CUA_ANCESTRY_DEPTH
        || walk.verified_runs.len() >= MAX_VERIFIED_PROVENANCE_RUNS
        || !walk.active_stack.insert(key.clone())
    {
        return false;
    }
    let result = async {
        let Some(ancestry) = full_access_cua_run_ancestry(host, thread_id) else {
            return false;
        };
        if host.is_scheduled_task_origin(thread_id, run_id).await {
            return false;
        }
        let store = host.store();
        let thread = thread_id.clone();
        let run = run_id.clone();
        let cutoff = point.cloned();
        let use_views = if depth == 0 { views.cloned() } else { None };
        // At every depth, verify child wakes through local ownership and recursive FullAccess
        // provenance.
        let allow_child_wakes = true;
        let provenance = tokio::task::spawn_blocking(move || match use_views {
            Some(views) => views
                .with_events(store.as_ref(), &thread, |events| {
                    inspect_run_inputs_with_origin(
                        events.iter().copied(),
                        &run,
                        &ancestry.local_ancestors,
                        allow_child_wakes,
                        &HashSet::new(),
                        ancestry.remote_launch.as_ref(),
                    )
                })
                .unwrap_or(RunInputProvenance::Unauthorized),
            None => store
                .read_after(&thread, 0)
                .map(|lines| {
                    let late = cutoff
                        .as_ref()
                        .map(|point| late_steers(&lines, &run, point))
                        .unwrap_or_default();
                    inspect_run_inputs_with_origin(
                        lines.iter().map(|l| &l.event),
                        &run,
                        &ancestry.local_ancestors,
                        allow_child_wakes,
                        &late,
                        ancestry.remote_launch.as_ref(),
                    )
                })
                .unwrap_or(RunInputProvenance::Unauthorized),
        })
        .await
        .unwrap_or(RunInputProvenance::Unauthorized);

        let RunInputProvenance::Authorized {
            agent_deps,
            child_wake_deps,
        } = provenance
        else {
            return false;
        };

        for dep in agent_deps {
            let resolved = host
                .lookup_dispatched_input(thread_id, &dep.input_id)
                .filter(|sender| sender.thread_id == dep.sender_thread_id);
            let sender = match resolved {
                Some(sender) => Some(sender),
                None => {
                    let store_fb = host.store();
                    let tid_fb = thread_id.clone();
                    let dep_fb = dep.clone();
                    tokio::task::spawn_blocking(move || {
                        resolve_durable_creation_sender_run(store_fb.as_ref(), &tid_fb, &dep_fb)
                    })
                    .await
                    .ok()
                    .flatten()
                }
            };
            let Some(sender) = sender else {
                return false;
            };
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &sender.thread_id,
                &sender.run_id,
                Some(&sender.point),
                depth + 1,
                walk,
            ))
            .await
            {
                return false;
            }
        }

        for wake in child_wake_deps {
            let Some(child_card) = host.store().card(&wake.child_thread_id) else {
                return false;
            };
            let is_owned_local_child = child_card
                .parent
                .as_ref()
                .is_some_and(|parent_ref| &parent_ref.thread_id == thread_id)
                || child_card.launched_by.as_ref().is_some_and(|lineage| {
                    lineage.environment_id.is_none()
                        && lineage.kind == LaunchLineageKind::Launch
                        && lineage.thread_id.as_str() == thread_id.as_str()
                });
            if !is_owned_local_child {
                return false;
            }
            // A report the child sent: its run is judged as it stood when the report left it
            // (exact from the in-memory binding; from the wake key alone nothing proves when, so
            // no person input steered into the child's run counts).
            let resolved_child_run = host
                .lookup_dispatched_input(thread_id, &wake.input_id)
                .filter(|sender| sender.thread_id == wake.child_thread_id)
                .map(|sender| (sender.run_id, sender.point))
                .or_else(|| {
                    wake.durable_child_run_id
                        .map(|run_id| (run_id, DispatchPoint::Unknown))
                });
            let child_run_id = match resolved_child_run {
                Some(found) => Some(found),
                None => match wake.legacy_question_request_hash {
                    Some(hash_hex) => {
                        let store_fb = host.store();
                        let child_tid = wake.child_thread_id.clone();
                        tokio::task::spawn_blocking(move || {
                            resolve_durable_question_child_run(
                                store_fb.as_ref(),
                                &child_tid,
                                &hash_hex,
                            )
                        })
                        .await
                        .ok()
                        .flatten()
                        .map(|run_id| (run_id, DispatchPoint::Unknown))
                    }
                    None => None,
                },
            };
            let Some((child_run_id, child_point)) = child_run_id else {
                return false;
            };
            if wake.is_steer
                && walk
                    .active_stack
                    .contains(&(wake.child_thread_id.clone(), child_run_id.clone()))
            {
                continue;
            }
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &wake.child_thread_id,
                &child_run_id,
                Some(&child_point),
                depth + 1,
                walk,
            ))
            .await
            {
                return false;
            }
        }

        true
    }
    .await;
    walk.active_stack.remove(&key);
    if result {
        walk.verified_runs.insert(verified_key);
    }
    result
}

/// Whether `(thread_id, run_id)` qualifies for `RuntimeMode::FullAccess` CUA auto-admission.
pub async fn is_full_access_cua_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    let mut walk = ProvenanceWalk::default();
    is_full_access_cua_run_inner(host, views, thread_id, run_id, None, 0, &mut walk).await
}

/// The thread is in full-access and not in Plan mode right now.
pub fn full_access_mode_now<H: CuaProvenanceHost>(host: &H, thread_id: &ThreadId) -> bool {
    host.store().card(thread_id).is_some_and(|card| {
        card.engine.runtime_mode == RuntimeMode::FullAccess && !host.card_in_plan_mode(&card)
    })
}

/// Require FullAccess outside Plan and [is_full_access_cua_run_with_views] provenance to skip the
/// card. Recheck mode after the walk so a concurrent downgrade refuses the shortcut.
pub async fn full_access_person_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    full_access_mode_now(host, thread_id)
        && is_full_access_cua_run_with_views(host, views, thread_id, run_id).await
        && full_access_mode_now(host, thread_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatched_input_runs_evicts_fifo_without_clearing_recent_bindings() {
        let tracker = DispatchedInputRuns::with_capacity(4);
        let target = ThreadId::new("thr_target");
        let sender = ThreadId::new("thr_sender");

        for i in 0..5 {
            let key = format!("k_{i}");
            let input_id = InputId::new(format!("in_{i}"));
            let run_id = RunId::new(format!("run_{i}"));
            tracker.record_pending(&target, &key, &sender, &run_id, Some(i));
            tracker.bind(&target, &key, &input_id, &sender);
        }

        // Oldest entry (`in_0`) was evicted FIFO, while active recent entries (`in_1..=in_4`)
        // remain intact instead of being wiped by `.clear()`.
        assert_eq!(tracker.lookup(&target, &InputId::new("in_0")), None);
        for i in 1..5 {
            assert_eq!(
                tracker.lookup(&target, &InputId::new(format!("in_{i}"))),
                Some(DispatchedSender {
                    thread_id: sender.clone(),
                    run_id: RunId::new(format!("run_{i}")),
                    point: DispatchPoint::Seq(i),
                })
            );
        }

        // Pending map also evicts FIFO without wiping recent pending keys.
        for i in 10..15 {
            tracker.record_pending(
                &target,
                &format!("pk_{i}"),
                &sender,
                &RunId::new(format!("pr_{i}")),
                None,
            );
        }
        tracker.bind(&target, "pk_10", &InputId::new("in_p10"), &sender);
        assert_eq!(tracker.lookup(&target, &InputId::new("in_p10")), None);
        tracker.bind(&target, "pk_14", &InputId::new("in_p14"), &sender);
        assert_eq!(
            tracker.lookup(&target, &InputId::new("in_p14")),
            Some(DispatchedSender {
                thread_id: sender.clone(),
                run_id: RunId::new("pr_14"),
                point: DispatchPoint::Unknown,
            })
        );
    }

    fn line(seq: u64, at: &str, event: LogEvent) -> LogLine {
        LogLine {
            v: goat2_contracts::limits::LOG_FORMAT_VERSION,
            seq,
            at: at.to_owned(),
            event,
        }
    }

    fn delivered(input: &str, outcome: DeliveryOutcome) -> LogEvent {
        LogEvent::InputDelivered(goat2_contracts::InputDelivered {
            input_id: InputId::new(input),
            run_id: RunId::new("run_1"),
            delivered_as: DeliveredAs::Steer,
            outcome,
        })
    }

    #[test]
    fn late_steers_are_those_not_accepted_before_the_dispatch_point() {
        let steering = |input: &str| {
            LogEvent::InputSteering(goat2_contracts::InputSteering {
                input_id: InputId::new(input),
                run_id: RunId::new("run_1"),
            })
        };
        let lines = vec![
            line(10, "2026-12-11T00:00:10Z", steering("in_early")),
            line(
                11,
                "2026-12-11T00:00:11Z",
                delivered("in_early", DeliveryOutcome::Accepted),
            ),
            line(12, "2026-12-11T00:00:12Z", steering("in_late")),
            line(
                13,
                "2026-12-11T00:00:13Z",
                delivered("in_late", DeliveryOutcome::Accepted),
            ),
            line(14, "2026-12-11T00:00:14Z", steering("in_unknown")),
            line(
                15,
                "2026-12-11T00:00:15Z",
                delivered("in_unknown", DeliveryOutcome::KnownUnknown),
            ),
        ];
        let run = RunId::new("run_1");
        let ids = |names: &[&str]| {
            names
                .iter()
                .map(|n| InputId::new(*n))
                .collect::<HashSet<_>>()
        };
        assert_eq!(
            late_steers(&lines, &run, &DispatchPoint::Seq(12)),
            ids(&["in_late", "in_unknown"])
        );
        // The seq recorded at the dispatch is the sender's last line then: a steer accepted on
        // that very line came first.
        assert_eq!(
            late_steers(&lines, &run, &DispatchPoint::Seq(11)),
            ids(&["in_late", "in_unknown"])
        );
        assert_eq!(
            late_steers(&lines, &run, &DispatchPoint::Seq(10)),
            ids(&["in_early", "in_late", "in_unknown"])
        );
        assert_eq!(
            late_steers(&lines, &run, &DispatchPoint::Unknown),
            ids(&["in_early", "in_late", "in_unknown"])
        );
        assert!(late_steers(&lines, &RunId::new("run_other"), &DispatchPoint::Unknown).is_empty());
    }
}
