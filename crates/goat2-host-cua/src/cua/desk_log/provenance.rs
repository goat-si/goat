//! Fail-closed `FullAccess` CUA ancestry and recursive run-provenance verification, plus the
//! bounded in-memory tracker for MCP-dispatched `(sender_thread_id, sender_run_id)` bindings.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    InputId, InputSource, LaunchLineageKind, LogEvent, RunId, RuntimeMode, ThreadCard, ThreadId,
    ThreadKind,
};
use sha2::{Digest as _, Sha256};

use super::{
    DeskEvents, DispatchedInputRef, RunInputProvenance, inspect_run_inputs_in, person_facing_thread,
};
use crate::gate_log::LogViews;
use crate::store::ThreadStore;

const MAX_DISPATCHED_INPUT_RUNS: usize = 4096;
const MAX_CUA_ANCESTRY_DEPTH: usize = 32;
const MAX_VERIFIED_PROVENANCE_RUNS: usize = 64;

/// Bounded FIFO-evicting map so overflow evicts only the oldest entries instead of wiping
/// active provenance bindings mid-session (`#4917`).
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

/// Bounded in-memory tracker for authenticated `(sender_thread_id, sender_run_id)` provenance on
/// local MCP-dispatched inputs (`thread.launch`, `task.create`/`thread.start`, `thread.send`,
/// `continueFrom`, local launch wakes, and `origin.report`). Evicts oldest entries FIFO on
/// overflow (fail-closed: callers prompt if provenance cannot be verified).
pub struct DispatchedInputRuns {
    inner: Mutex<DispatchedInputRunsInner>,
}

impl Default for DispatchedInputRuns {
    fn default() -> Self {
        Self::with_capacity(MAX_DISPATCHED_INPUT_RUNS)
    }
}

struct DispatchedInputRunsInner {
    pending_by_key: BoundedFifoMap<(ThreadId, String), (ThreadId, RunId)>,
    by_input_id: BoundedFifoMap<(ThreadId, InputId), (ThreadId, RunId)>,
}

impl DispatchedInputRuns {
    fn with_capacity(cap: usize) -> Self {
        Self {
            inner: Mutex::new(DispatchedInputRunsInner {
                pending_by_key: BoundedFifoMap::new(cap),
                by_input_id: BoundedFifoMap::new(cap),
            }),
        }
    }

    pub fn record_pending(
        &self,
        target_thread: &ThreadId,
        client_request_id: &str,
        sender_thread: &ThreadId,
        sender_run: &RunId,
    ) {
        if client_request_id.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_by_key.insert(
            (target_thread.clone(), client_request_id.to_owned()),
            (sender_thread.clone(), sender_run.clone()),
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
        if let Some((recorded_sender, sender_run)) = guard.pending_by_key.remove(&key)
            && &recorded_sender == sender_thread
        {
            guard.by_input_id.insert(
                (target_thread.clone(), input_id.clone()),
                (recorded_sender, sender_run),
            );
        }
    }

    pub fn lookup(
        &self,
        target_thread: &ThreadId,
        input_id: &InputId,
    ) -> Option<(ThreadId, RunId)> {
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
    async fn is_scheduled_task_origin(&self, thread_id: &ThreadId, run_id: &RunId) -> bool;
    fn lookup_dispatched_input(
        &self,
        thread_id: &ThreadId,
        input_id: &InputId,
    ) -> Option<(ThreadId, RunId)>;
}

fn full_access_cua_ancestry_inner<H: CuaProvenanceHost>(
    host: &H,
    thread_id: &ThreadId,
    visited: &mut HashSet<ThreadId>,
) -> Option<HashSet<ThreadId>> {
    let mut ancestors = HashSet::new();
    let mut current = thread_id.clone();

    loop {
        if !visited.insert(current.clone()) || visited.len() > MAX_CUA_ANCESTRY_DEPTH {
            return None;
        }
        if current.as_str().starts_with("thr_slack_") {
            return None;
        }
        let card = host.store().card(&current)?;
        if host.card_in_plan_mode(&card) || card.engine.runtime_mode != RuntimeMode::FullAccess {
            return None;
        }
        if card
            .forked_from
            .as_ref()
            .is_some_and(|f| f.thread_id.as_str().starts_with("thr_slack_"))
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
                    full_access_cua_ancestry_inner(host, side_of, visited)?;
                }
                return Some(ancestors);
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
                    || lineage.environment_id.is_some()
                    || lineage.thread_id.as_str().is_empty()
                {
                    return None;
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
    full_access_cua_ancestry_inner(host, thread_id, &mut visited)
}

/// Whether `thread_id` (and its entire local ancestry chain, if dispatched) is eligible for
/// `RuntimeMode::FullAccess` Computer Use admission.
pub fn is_full_access_cua_thread<H: CuaProvenanceHost>(host: &H, thread_id: &ThreadId) -> bool {
    full_access_cua_ancestry(host, thread_id).is_some()
}

/// Top-level (non-dispatched) local `person_facing_thread` in `RuntimeMode::FullAccess` and not in
/// Plan mode — the exact original scope for `#4443` thread-scoped `@App` / `@Window` mentions.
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

fn resolve_durable_creation_sender_run(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    dep: &DispatchedInputRef,
) -> Option<(ThreadId, RunId)> {
    let card = store.card(thread_id)?;
    let lines = store.read_after(thread_id, 0).ok()?;
    let input = lines.iter().find_map(|line| match &line.event {
        LogEvent::InputAccepted(i) if i.input_id == dep.input_id => Some(i),
        _ => None,
    })?;
    if input.sender_thread_id.as_ref() != Some(&dep.sender_thread_id) {
        return None;
    }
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
            return Some((dep.sender_thread_id.clone(), RunId::new(run_text.as_str())));
        }
    }
    if let Some(parent_ref) = &card.parent
        && parent_ref.thread_id == dep.sender_thread_id
        && let Some(parent_run) = parse_parent_run_from_item_id(parent_ref.by_item_id.as_str())
    {
        let start_key = format!("mcp:{thread_id}:start");
        if input.from == InputSource::System && input.client_request_id == start_key {
            return Some((dep.sender_thread_id.clone(), parent_run));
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

async fn is_full_access_cua_run_inner<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
    depth: usize,
    active_stack: &mut HashSet<(ThreadId, RunId)>,
    verified_runs: &mut HashSet<(ThreadId, RunId)>,
) -> bool {
    let key = (thread_id.clone(), run_id.clone());
    if verified_runs.contains(&key) {
        return true;
    }
    if depth >= MAX_CUA_ANCESTRY_DEPTH
        || verified_runs.len() >= MAX_VERIFIED_PROVENANCE_RUNS
        || !active_stack.insert(key.clone())
    {
        return false;
    }
    let result = async {
        let Some(ancestors) = full_access_cua_ancestry(host, thread_id) else {
            return false;
        };
        if host.is_scheduled_task_origin(thread_id, run_id).await {
            return false;
        }
        let store = host.store();
        let thread = thread_id.clone();
        let run = run_id.clone();
        let use_views = if depth == 0 { views.cloned() } else { None };
        // Evaluate `child_wake_deps` uniformly at `depth >= 0` (`#4917`): every wake is strictly
        // validated below through `is_owned_local_child` and recursive `FullAccess` provenance.
        let allow_child_wakes = true;
        let provenance = tokio::task::spawn_blocking(move || match use_views {
            Some(views) => views
                .with_events(store.as_ref(), &thread, |events| {
                    inspect_run_inputs_in(
                        events.iter().copied(),
                        &run,
                        &ancestors,
                        allow_child_wakes,
                    )
                })
                .unwrap_or(RunInputProvenance::Unauthorized),
            None => store
                .read_after(&thread, 0)
                .map(|lines| {
                    inspect_run_inputs_in(
                        lines.iter().map(|l| &l.event),
                        &run,
                        &ancestors,
                        allow_child_wakes,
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
                .filter(|(sender, _)| sender == &dep.sender_thread_id);
            let sender_pair = match resolved {
                Some(pair) => Some(pair),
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
            let Some((sender_tid, sender_run_id)) = sender_pair else {
                return false;
            };
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &sender_tid,
                &sender_run_id,
                depth + 1,
                active_stack,
                verified_runs,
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
            let resolved_child_run = host
                .lookup_dispatched_input(thread_id, &wake.input_id)
                .filter(|(sender, _)| sender == &wake.child_thread_id)
                .map(|(_, run_id)| run_id)
                .or(wake.durable_child_run_id);
            let child_run_id = match resolved_child_run {
                Some(run_id) => Some(run_id),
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
                    }
                    None => None,
                },
            };
            let Some(child_run_id) = child_run_id else {
                return false;
            };
            if wake.is_steer
                && active_stack.contains(&(wake.child_thread_id.clone(), child_run_id.clone()))
            {
                continue;
            }
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &wake.child_thread_id,
                &child_run_id,
                depth + 1,
                active_stack,
                verified_runs,
            ))
            .await
            {
                return false;
            }
        }

        true
    }
    .await;
    active_stack.remove(&key);
    if result {
        verified_runs.insert(key);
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
    let mut active_stack = HashSet::new();
    let mut verified_runs = HashSet::new();
    is_full_access_cua_run_inner(
        host,
        views,
        thread_id,
        run_id,
        0,
        &mut active_stack,
        &mut verified_runs,
    )
    .await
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
            tracker.record_pending(&target, &key, &sender, &run_id);
            tracker.bind(&target, &key, &input_id, &sender);
        }

        // Oldest entry (`in_0`) was evicted FIFO, while active recent entries (`in_1..=in_4`)
        // remain intact instead of being wiped by `.clear()`.
        assert_eq!(tracker.lookup(&target, &InputId::new("in_0")), None);
        for i in 1..5 {
            assert_eq!(
                tracker.lookup(&target, &InputId::new(format!("in_{i}"))),
                Some((sender.clone(), RunId::new(format!("run_{i}"))))
            );
        }

        // Pending map also evicts FIFO without wiping recent pending keys.
        for i in 10..15 {
            tracker.record_pending(
                &target,
                &format!("pk_{i}"),
                &sender,
                &RunId::new(format!("pr_{i}")),
            );
        }
        tracker.bind(&target, "pk_10", &InputId::new("in_p10"), &sender);
        assert_eq!(tracker.lookup(&target, &InputId::new("in_p10")), None);
        tracker.bind(&target, "pk_14", &InputId::new("in_p14"), &sender);
        assert_eq!(
            tracker.lookup(&target, &InputId::new("in_p14")),
            Some((sender.clone(), RunId::new("pr_14")))
        );
    }
}
