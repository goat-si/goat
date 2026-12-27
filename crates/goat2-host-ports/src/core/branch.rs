//! Pure in-thread conversation rewind & turn branching (`< 1/2 >`) logic.
//!
//! All branch topology reconstruction, MRU leaf resolution, proven session-head native-resume
//! checks, active-branch context isolation, and Track B redacted carryover rendering live here
//! (outside `goat2-host-core`) so host core, bot briefs, Auto Hub, and WS replay share one
//! deterministic implementation.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    BranchExecutionMode, DeliveryOutcome, EngineDriver, EngineRef, EngineTurnRef, InputId,
    LogEvent, LogLine, NativeRefStrength, ProviderCapabilities, ProviderInstanceId, RunId,
    RunOutcome, ThreadId,
};
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_store::ThreadStore;

use super::handoff::{
    BranchCarryoverRender, HANDOFF_PROMPT_MAX_BYTES, render_branch_carryover_from_lines,
};

/// Per-run metadata reconstructed from `goat.jsonl`.
#[derive(Debug, Clone)]
pub struct BranchRunInfo {
    pub run_id: RunId,
    pub parent_run_id: Option<RunId>,
    pub started_seq: u64,
    pub finished_seq: Option<u64>,
    pub outcome: Option<RunOutcome>,
    pub engine_ref: Option<EngineRef>,
    pub engine_turn_ref: Option<EngineTurnRef>,
    pub provider_instance_id: Option<ProviderInstanceId>,
    pub last_active_seq: u64,
    pub creation_order: usize,
}

/// Deterministic branch tree reconstructed from a thread's append-only log.
#[derive(Debug, Clone, Default)]
pub struct BranchTree {
    pub nodes: HashMap<RunId, BranchRunInfo>,
    pub children: HashMap<Option<RunId>, Vec<RunId>>,
    pub active_head: Option<RunId>,
    pub has_branches: bool,
    /// Latest run in the log that ran on each `(driver, sessionId)`. Used to prove that a leaf's
    /// native provider session has not been mutated by another branch before `NativeResume`.
    latest_run_on_engine_ref: HashMap<(EngineDriver, String), (RunId, u64)>,
    /// Native sessions invalidated by `session.cleared` or `provider.switched`.
    invalidated_engine_refs: HashSet<(EngineDriver, String)>,
    /// Owning active head in effect when each log line (`seq`) was appended.
    owner_head_by_seq: HashMap<u64, Option<RunId>>,
    /// Join table from `InputId` to the run that started or accepted delivery of it.
    input_run_by_id: HashMap<InputId, RunId>,
}

/// Return `lines` sorted ascending by `seq`, borrowing with zero allocation when already sorted.
fn normalized_lines(lines: &[LogLine]) -> Cow<'_, [LogLine]> {
    if lines.windows(2).all(|w| w[0].seq <= w[1].seq) {
        Cow::Borrowed(lines)
    } else {
        let mut sorted = lines.to_vec();
        sorted.sort_by_key(|line| line.seq);
        Cow::Owned(sorted)
    }
}

/// Whether `caps` + optional live session probe prove the provider can resume a native session ref.
pub fn provider_supports_native_resume(
    caps: &ProviderCapabilities,
    live_resumable: Option<bool>,
) -> bool {
    if caps.identity.native_thread_ids != NativeRefStrength::Strong {
        return false;
    }
    if live_resumable == Some(false) {
        return false;
    }
    live_resumable == Some(true)
        || caps.turns.supports_native_resume == Some(true)
        || caps.threads.can_read_thread_snapshot
        || caps.threads.can_fork_thread
}

/// Whether `caps` prove the provider supports strong native turn-boundary fork.
pub fn provider_supports_native_turn_fork(caps: &ProviderCapabilities) -> bool {
    caps.threads.can_fork_thread
        && caps.threads.can_fork_from_turn
        && caps.identity.native_thread_ids == NativeRefStrength::Strong
        && caps.identity.native_turn_ids == NativeRefStrength::Strong
}

impl BranchTree {
    /// Reconstruct the branch tree from log lines (normalizing out-of-order inputs), optionally
    /// bounded at `through_seq`. Runs in O(N) time with bottom-up MRU propagation.
    pub fn from_lines(lines: &[LogLine], through_seq: Option<u64>) -> Self {
        let sorted = normalized_lines(lines);
        let mut tree = Self::default();
        let mut current_provider: Option<ProviderInstanceId> = None;
        let mut current_engine_ref: Option<EngineRef> = None;
        let mut next_order: usize = 0;

        for line in sorted.iter() {
            if let Some(limit) = through_seq
                && line.seq > limit
            {
                break;
            }
            tree.owner_head_by_seq
                .insert(line.seq, tree.active_head.clone());

            match &line.event {
                LogEvent::ThreadCreated(created) => {
                    current_provider = Some(created.engine.provider_instance_id.clone());
                    if created.engine_ref.is_some() {
                        current_engine_ref.clone_from(&created.engine_ref);
                    }
                }
                LogEvent::ThreadChanged(changed) => {
                    if let Some(id) = &changed.provider_instance_id {
                        current_provider = Some(id.clone());
                    }
                }
                LogEvent::Checkpoint(cp) => {
                    if current_provider.is_none() {
                        current_provider = Some(cp.card.engine.provider_instance_id.clone());
                    }
                    if cp.card.engine_ref.is_some() && current_engine_ref.is_none() {
                        current_engine_ref.clone_from(&cp.card.engine_ref);
                    }
                }
                LogEvent::SessionCleared(_) => {
                    if let Some(er) = current_engine_ref.take() {
                        tree.invalidated_engine_refs.insert((er.driver, er.id));
                    }
                }
                LogEvent::ProviderSwitched(sw) => {
                    if let Some(er) = current_engine_ref.take() {
                        tree.invalidated_engine_refs.insert((er.driver, er.id));
                    }
                    current_provider = Some(sw.provider_instance_id.clone());
                }
                LogEvent::BranchSwitched(sw) => {
                    tree.has_branches = true;
                    tree.active_head.clone_from(&sw.active_head_run_id);
                    current_engine_ref.clone_from(&sw.engine_ref);
                    if let Some(head) = &sw.active_head_run_id
                        && let Some(node) = tree.nodes.get_mut(head)
                    {
                        node.last_active_seq = node.last_active_seq.max(line.seq);
                    }
                }
                LogEvent::RunStarted(started) => {
                    if let Some(er) = &started.engine_ref {
                        current_engine_ref = Some(er.clone());
                    }
                    let parent = tree.active_head.clone();
                    let run_id = started.run_id.clone();
                    for input_id in &started.input_ids {
                        tree.input_run_by_id
                            .insert(input_id.clone(), run_id.clone());
                    }
                    if let Some(er) = &current_engine_ref
                        && !er.id.trim().is_empty()
                    {
                        tree.latest_run_on_engine_ref.insert(
                            (er.driver.clone(), er.id.clone()),
                            (run_id.clone(), line.seq),
                        );
                    }
                    if let Some(node) = tree.nodes.get_mut(&run_id) {
                        node.last_active_seq = node.last_active_seq.max(line.seq);
                    } else {
                        let order = next_order;
                        next_order = next_order.saturating_add(1);
                        tree.nodes.insert(
                            run_id.clone(),
                            BranchRunInfo {
                                run_id: run_id.clone(),
                                parent_run_id: parent.clone(),
                                started_seq: line.seq,
                                finished_seq: None,
                                outcome: None,
                                engine_ref: current_engine_ref.clone(),
                                engine_turn_ref: None,
                                provider_instance_id: current_provider.clone(),
                                last_active_seq: line.seq,
                                creation_order: order,
                            },
                        );
                        tree.children
                            .entry(parent)
                            .or_default()
                            .push(run_id.clone());
                    }
                    tree.active_head = Some(run_id);
                }
                LogEvent::RunAccepted(accepted) => {
                    if let Some(node) = tree.nodes.get_mut(&accepted.run_id) {
                        if accepted.engine_turn_ref.is_some() {
                            node.engine_turn_ref.clone_from(&accepted.engine_turn_ref);
                        }
                        node.last_active_seq = node.last_active_seq.max(line.seq);
                    }
                }
                LogEvent::InputDelivered(delivered)
                    if delivered.outcome == DeliveryOutcome::Accepted =>
                {
                    tree.input_run_by_id
                        .insert(delivered.input_id.clone(), delivered.run_id.clone());
                }
                LogEvent::RunFinished(finished) => {
                    if let Some(node) = tree.nodes.get_mut(&finished.run_id) {
                        node.finished_seq = Some(line.seq);
                        node.outcome = Some(finished.outcome.clone());
                        node.last_active_seq = node.last_active_seq.max(line.seq);
                        if node.engine_ref.is_none() && current_engine_ref.is_some() {
                            node.engine_ref.clone_from(&current_engine_ref);
                        }
                        if let Some(er) = &node.engine_ref
                            && !er.id.trim().is_empty()
                        {
                            tree.latest_run_on_engine_ref.insert(
                                (er.driver.clone(), er.id.clone()),
                                (finished.run_id.clone(), line.seq),
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        // Single O(N) bottom-up pass (reverse creation order): propagate each child's MRU activity
        // sequence up to its parent so subtree leaf selection is exact without O(N²) ancestor walks.
        let mut by_order: Vec<(usize, RunId)> = tree
            .nodes
            .values()
            .map(|node| (node.creation_order, node.run_id.clone()))
            .collect();
        by_order.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        for (_, rid) in by_order {
            let Some((parent, seq)) = tree
                .nodes
                .get(&rid)
                .map(|n| (n.parent_run_id.clone(), n.last_active_seq))
            else {
                continue;
            };
            if let Some(pid) = parent
                && let Some(pnode) = tree.nodes.get_mut(&pid)
            {
                pnode.last_active_seq = pnode.last_active_seq.max(seq);
            }
        }

        tree
    }

    /// All distinct non-empty native `engine_ref.id` values observed across every branch node.
    pub fn all_engine_ref_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for node in self.nodes.values() {
            if let Some(er) = &node.engine_ref
                && !er.id.trim().is_empty()
                && seen.insert(er.id.clone())
            {
                out.push(er.id.clone());
            }
        }
        out
    }

    /// Parent of `target_run_id`. Returns `None` if `target_run_id` is not in this thread.
    pub fn parent_of(&self, target_run_id: &RunId) -> Option<Option<RunId>> {
        self.nodes
            .get(target_run_id)
            .map(|node| node.parent_run_id.clone())
    }

    /// Set of runs on the path from root to `head` (inclusive).
    pub fn ancestor_set(&self, head: Option<&RunId>) -> HashSet<RunId> {
        let mut set = HashSet::new();
        let mut cur = head.cloned();
        while let Some(id) = cur {
            if !set.insert(id.clone()) {
                break;
            }
            cur = self
                .nodes
                .get(&id)
                .and_then(|node| node.parent_run_id.clone());
        }
        set
    }

    /// Resolve `target_run_id` to the most recently active leaf in its subtree.
    pub fn resolve_leaf(&self, target_run_id: &RunId) -> Option<RunId> {
        if !self.nodes.contains_key(target_run_id) {
            return None;
        }
        let mut cur = target_run_id.clone();
        let mut seen = HashSet::new();
        while seen.insert(cur.clone()) {
            let Some(kids) = self.children.get(&Some(cur.clone())) else {
                break;
            };
            let best = kids
                .iter()
                .filter_map(|cid| self.nodes.get(cid))
                .max_by_key(|n| (n.last_active_seq, n.creation_order))
                .map(|n| n.run_id.clone());
            match best {
                Some(next) => cur = next,
                None => break,
            }
        }
        Some(cur)
    }

    /// Proven session-head identity check for Track A `NativeResume` (A-Gate P1 #3):
    /// returns `Some(EngineRef)` ONLY if `leaf_run_id` completed on `current_provider_instance_id`,
    /// was NOT invalidated by `/clear` or `provider.switched`, and is still the latest run that
    /// executed on that native engine session.
    pub fn proven_native_resume_ref(
        &self,
        leaf_run_id: &RunId,
        current_provider_instance_id: &ProviderInstanceId,
    ) -> Option<EngineRef> {
        let node = self.nodes.get(leaf_run_id)?;
        if node.outcome != Some(RunOutcome::Completed) {
            return None;
        }
        if node.provider_instance_id.as_ref() != Some(current_provider_instance_id) {
            return None;
        }
        let er = node.engine_ref.as_ref()?;
        if er.id.trim().is_empty() {
            return None;
        }
        let key = (er.driver.clone(), er.id.clone());
        if self.invalidated_engine_refs.contains(&key) {
            return None;
        }
        let (latest_run, _) = self.latest_run_on_engine_ref.get(&key)?;
        if latest_run != leaf_run_id {
            return None;
        }
        Some(er.clone())
    }

    /// Source `(EngineRef, EngineTurnRef)` eligible for Track A `NativeFork` at `parent_run_id`.
    pub fn native_fork_source(
        &self,
        parent_run_id: &RunId,
        current_provider_instance_id: &ProviderInstanceId,
    ) -> Option<(EngineRef, EngineTurnRef)> {
        let node = self.nodes.get(parent_run_id)?;
        if node.outcome != Some(RunOutcome::Completed) {
            return None;
        }
        if node.provider_instance_id.as_ref() != Some(current_provider_instance_id) {
            return None;
        }
        let er = node.engine_ref.as_ref()?;
        let turn = node.engine_turn_ref.as_ref()?;
        if er.id.trim().is_empty() || turn.id.trim().is_empty() || turn.driver != er.driver {
            return None;
        }
        let key = (er.driver.clone(), er.id.clone());
        if self.invalidated_engine_refs.contains(&key) {
            return None;
        }
        Some((er.clone(), turn.clone()))
    }

    /// Return ONLY the chronological log lines belonging to the active branch path ending at
    /// `target_head` (or `self.active_head` when `target_head` is `None`), strictly after the
    /// latest `session.cleared` on that active branch (A-Gate P1 #5).
    ///
    /// Guarantees zero context leakage from inactive/replaced branches across carryover,
    /// provider handoff, portable fork, pre-compaction summary, and bot briefs.
    pub fn active_lines(
        &self,
        lines: &[LogLine],
        target_head: Option<&RunId>,
        through_seq: Option<u64>,
    ) -> Vec<LogLine> {
        let sorted = normalized_lines(lines);
        let head = target_head.cloned().or_else(|| self.active_head.clone());
        let active_runs = self.ancestor_set(head.as_ref());

        // Find the latest `session.cleared` belonging to the active branch (ignoring clears on
        // inactive sibling branches).
        let active_clear_seq = sorted
            .iter()
            .filter(|line| through_seq.is_none_or(|limit| line.seq <= limit))
            .filter(|line| matches!(line.event, LogEvent::SessionCleared(_)))
            .filter(|line| {
                self.owner_head_by_seq
                    .get(&line.seq)
                    .is_none_or(|owner| owner.as_ref().is_none_or(|rid| active_runs.contains(rid)))
            })
            .map(|line| line.seq)
            .max();

        let mut out = Vec::new();
        for line in sorted.iter() {
            if let Some(limit) = through_seq
                && line.seq > limit
            {
                break;
            }
            if let Some(clear_seq) = active_clear_seq
                && line.seq <= clear_seq
            {
                continue;
            }
            let keep = match &line.event {
                LogEvent::BranchSwitched(_)
                | LogEvent::Checkpoint(_)
                | LogEvent::SessionCleared(_) => false,
                LogEvent::InputAccepted(e) => self
                    .input_run_by_id
                    .get(&e.input_id)
                    .is_some_and(|rid| active_runs.contains(rid)),
                LogEvent::InputChanged(e) => self
                    .input_run_by_id
                    .get(&e.input_id)
                    .is_some_and(|rid| active_runs.contains(rid)),
                other => match other.run_id() {
                    Some(rid) => active_runs.contains(rid),
                    None => self.owner_head_by_seq.get(&line.seq).is_none_or(|owner| {
                        owner.as_ref().is_none_or(|rid| active_runs.contains(rid))
                    }),
                },
            };
            if keep {
                out.push(line.clone());
            }
        }
        out
    }

    /// Returns seqs of unassigned (not yet bound to a `run.started` / accepted delivery) input
    /// events accepted after the latest `branch.switched` up to `through_seq`, so sparse WS
    /// resets never drop an edit-and-resend or queued prompt whose run permit is still withheld.
    pub fn pending_active_input_seqs(
        &self,
        lines: &[LogLine],
        through_seq: Option<u64>,
    ) -> HashSet<u64> {
        let sorted = normalized_lines(lines);
        let latest_switch_seq = sorted
            .iter()
            .filter(|line| through_seq.is_none_or(|limit| line.seq <= limit))
            .filter(|line| matches!(line.event, LogEvent::BranchSwitched(_)))
            .map(|line| line.seq)
            .max();
        let mut pending_ids: HashSet<InputId> = HashSet::new();
        for line in sorted.iter() {
            if let Some(limit) = through_seq
                && line.seq > limit
            {
                break;
            }
            if let LogEvent::InputAccepted(e) = &line.event
                && latest_switch_seq.is_none_or(|sw| line.seq > sw)
                && !self.input_run_by_id.contains_key(&e.input_id)
            {
                pending_ids.insert(e.input_id.clone());
            }
        }
        if pending_ids.is_empty() {
            return HashSet::new();
        }
        let mut seqs = HashSet::new();
        for line in sorted.iter() {
            if let Some(limit) = through_seq
                && line.seq > limit
            {
                break;
            }
            let input_id = match &line.event {
                LogEvent::InputAccepted(e) => Some(&e.input_id),
                LogEvent::InputChanged(e) => Some(&e.input_id),
                LogEvent::InputDelivered(e) => Some(&e.input_id),
                _ => None,
            };
            if let Some(id) = input_id
                && pending_ids.contains(id)
            {
                seqs.insert(line.seq);
            }
        }
        seqs
    }
}

/// Convenience helper: filter `lines` to the active branch at `through_seq` (or at `target_head`
/// when provided), strictly after any active-branch `session.cleared`.
///
/// Always normalizes out-of-order inputs chronologically; keeps a fast path for linear threads.
pub fn active_branch_lines_at(
    lines: &[LogLine],
    target_head: Option<&RunId>,
    through_seq: Option<u64>,
) -> Vec<LogLine> {
    let sorted = normalized_lines(lines);
    let has_branch = sorted
        .iter()
        .any(|line| matches!(line.event, LogEvent::BranchSwitched(_)));
    if !has_branch && target_head.is_none() {
        let bounded: &[LogLine] = match through_seq {
            Some(limit) => {
                let end = sorted
                    .iter()
                    .position(|line| line.seq > limit)
                    .unwrap_or(sorted.len());
                &sorted[..end]
            }
            None => sorted.as_ref(),
        };
        let clear_idx = bounded
            .iter()
            .rposition(|line| matches!(line.event, LogEvent::SessionCleared(_)));
        return match clear_idx {
            Some(idx) => bounded[idx + 1..].to_vec(),
            None => bounded.to_vec(),
        };
    }
    let tree = BranchTree::from_lines(&sorted, through_seq);
    tree.active_lines(&sorted, target_head, through_seq)
}

/// Collect all distinct native `engine_ref.id`s across every branch of `thread_id` (used when
/// fencing bot memory resets so dormant sibling refs cannot be resumed afterwards). Fails closed
/// if history cannot be read.
pub fn collect_branch_engine_refs(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
) -> Result<Vec<String>, String> {
    let lines =
        super::fork::source::read_source_lines(store, thread_id).map_err(|err| err.message)?;
    Ok(BranchTree::from_lines(&lines, None).all_engine_ref_ids())
}

/// Choose Track A (`NativeResume`) vs Track B (`ContextCarryover` / `FreshRoot`) when switching to
/// an existing branch leaf (or root), requiring proven provider resumability and strong identity.
pub fn plan_branch_switch_execution(
    tree: &BranchTree,
    target_leaf: Option<&RunId>,
    current_provider_instance_id: &ProviderInstanceId,
    can_resume_native: bool,
    bot_invalidated_ref: impl Fn(&str) -> bool,
) -> (BranchExecutionMode, Option<EngineRef>) {
    let Some(leaf) = target_leaf else {
        return (BranchExecutionMode::FreshRoot, None);
    };
    if can_resume_native
        && let Some(er) = tree.proven_native_resume_ref(leaf, current_provider_instance_id)
        && !bot_invalidated_ref(&er.id)
    {
        return (BranchExecutionMode::NativeResume, Some(er));
    }
    (BranchExecutionMode::ContextCarryover, None)
}

/// Resolves whether a rewind request carries a new user input to append atomically: non-empty
/// `new_text` OR any attachment (attachment-only edit-and-resend maps `None` to `""`).
pub fn rewind_input_text(
    new_text: Option<&str>,
    attachments: &[goat2_contracts::ChatAttachment],
) -> Option<String> {
    rewind_input_text_with_context(new_text, attachments, false)
}

/// Resolves whether a rewind request carries a new user input (non-blank text, attachment, or
/// composer context record) to append atomically.
pub fn rewind_input_text_with_context(
    new_text: Option<&str>,
    attachments: &[goat2_contracts::ChatAttachment],
    has_context_records: bool,
) -> Option<String> {
    let has_extra = !attachments.is_empty() || has_context_records;
    match new_text {
        Some(t) if !t.trim().is_empty() || has_extra => Some(t.to_owned()),
        None if has_extra => Some(String::new()),
        _ => None,
    }
}

/// Validates that any `InputAccepted` line produced by `req` fits within the store's 64 KiB line
/// limit BEFORE session retirement or workspace file restoration (matches `actor/accept.rs`).
pub fn validate_rewind_request_input_size(req: &RewindBranchReq) -> Result<(), &'static str> {
    let Some(text) = rewind_input_text_with_context(
        req.new_text.as_deref(),
        &req.attachments,
        !req.context_records.is_empty(),
    ) else {
        return Ok(());
    };
    let ev = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        // Match `new_id("in")` 35-character length so near-limit inputs never pass preflight and fail append.
        input_id: InputId::new("in_00000000000000000000000000000000"),
        client_request_id: req.client_request_id.clone(),
        from: goat2_contracts::InputSource::User,
        text,
        mode: goat2_contracts::InputMode::Steer,
        attachments: req.attachments.clone(),
        context_records: req.context_records.clone(),
        starts_run: true,
        kind: None,
        source: None,
        request_hash: None,
        created_by: Some(goat2_contracts::Actor::User),
        sender_thread_id: None,
        creation_source: Some(goat2_contracts::CreationSource::Web),
        model_override: None,
        quoted_message: req.quoted_message.clone(),
        trigger: None,
    });
    if serde_json::to_vec(&ev).map_or(true, |b| {
        b.len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES
    }) {
        return Err("the message with its attachments and context is larger than 64 KB");
    }
    Ok(())
}

/// Classifies a native turn-fork attempt during rewind: only `EngineError::Unsupported(_)`
/// guarantees the provider had no side effect and may safely fall back to `ContextCarryover`.
pub fn classify_rewind_fork_result(
    source_driver: &EngineDriver,
    outcome: Result<Result<EngineRef, goat2_engine_api::EngineError>, ()>,
) -> Result<(BranchExecutionMode, Option<EngineRef>), String> {
    match outcome {
        Ok(Ok(r)) if &r.driver == source_driver && !r.id.trim().is_empty() => {
            Ok((BranchExecutionMode::NativeFork, Some(r)))
        }
        Ok(Err(goat2_engine_api::EngineError::Unsupported(_))) => {
            Ok((BranchExecutionMode::ContextCarryover, None))
        }
        Ok(Ok(_)) => Err("native fork returned an invalid session reference".into()),
        Ok(Err(err)) => Err(format!("native fork failed with uncertain outcome: {err}")),
        Err(()) => Err("native fork timed out with uncertain outcome".into()),
    }
}

/// Build the redacted Track B context carryover block strictly along the active branch ending at
/// `target_head_run_id`, reusing `handoff.rs` secret redaction and 64 KiB budget selection.
pub fn prepare_branch_carryover(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    target_head_run_id: &RunId,
    current_run_id: &RunId,
    current_input_ids: &[InputId],
    values: &ApprovalValues,
    provider_secrets: &[String],
) -> Result<Option<String>, String> {
    let lines = super::fork::source::read_source_lines(store, thread_id)
        .map_err(|err| err.message.clone())?;
    let active_lines = active_branch_lines_at(&lines, Some(target_head_run_id), None);
    render_branch_carryover_from_lines(
        store,
        BranchCarryoverRender {
            thread_id,
            active_lines: &active_lines,
            current_run_id,
            current_input_ids,
            values,
            provider_secrets,
            prompt_budget: HANDOFF_PROMPT_MAX_BYTES,
        },
    )
}

/// Request payload for `Actor::rewind_branch`.
pub struct RewindBranchReq {
    pub client_request_id: String,
    pub target_run_id: RunId,
    pub new_text: Option<String>,
    pub attachments: Vec<goat2_contracts::ChatAttachment>,
    pub context_records: Vec<goat2_contracts::ComposerContextRecord>,
    pub restore_checkpoint_turn: Option<u32>,
    pub expected_plan_hash: Option<String>,
    /// The message `new_text` replaces, when the client named it.
    pub edited_input_id: Option<InputId>,
    /// Its quote, which the new text keeps; the actor fills it in before the size check.
    pub quoted_message: Option<Box<goat2_contracts::QuotedMessage>>,
    /// The remote caller's live authority (a phone or a peer), read again before files and the log
    /// are written. None for a person at this machine.
    pub authority: Option<goat2_host_mesh::caller_authority::CallerAuthority>,
}

impl RewindBranchReq {
    /// False once the remote caller lost its access.
    pub fn still_allowed(&self) -> bool {
        self.authority.as_ref().is_none_or(|a| a.is_allowed())
    }
}

/// A file-bearing rewind names the plan the person saw. Checked before the request leaves this host
/// and before the owner's actor touches the session.
pub fn check_rewind_restore_fields(
    restore_checkpoint_turn: Option<u32>,
    expected_plan_hash: Option<&str>,
) -> Result<(), &'static str> {
    if restore_checkpoint_turn.is_some()
        && !expected_plan_hash.is_some_and(goat2_contracts::is_checkpoint_plan_hash)
    {
        return Err("restoreCheckpointTurn requires expectedPlanHash");
    }
    Ok(())
}

/// Output payload for `Actor::rewind_branch`.
pub struct RewindBranchOut {
    pub branch_switched: Option<goat2_contracts::BranchSwitchedResult>,
    pub checkpoint_restore: Option<goat2_contracts::CheckpointRestoreAnswer>,
}

/// Builds the durable `branch.switched` (plus optional atomic `input.accepted`) event batch for
/// `rewind_branch`.
pub fn build_rewind_events(
    parent_run_id: Option<RunId>,
    previous_head_run_id: Option<RunId>,
    req: RewindBranchReq,
    execution_mode: BranchExecutionMode,
    engine_ref: Option<EngineRef>,
    new_input_id: impl FnOnce() -> InputId,
) -> (Vec<LogEvent>, Option<InputId>) {
    let mut events = vec![LogEvent::BranchSwitched(Box::new(
        goat2_contracts::BranchSwitched {
            active_head_run_id: parent_run_id,
            previous_head_run_id,
            rewound_before_run_id: Some(req.target_run_id),
            execution_mode,
            engine_ref,
            restored_checkpoint_turn: req.restore_checkpoint_turn,
        },
    ))];
    let input_id = rewind_input_text_with_context(
        req.new_text.as_deref(),
        &req.attachments,
        !req.context_records.is_empty(),
    )
    .map(|text| {
        let id = new_input_id();
        events.push(LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: id.clone(),
            client_request_id: req.client_request_id,
            from: goat2_contracts::InputSource::User,
            text,
            mode: goat2_contracts::InputMode::Steer,
            attachments: req.attachments,
            context_records: req.context_records,
            starts_run: true,
            kind: None,
            source: None,
            request_hash: None,
            created_by: Some(goat2_contracts::Actor::User),
            sender_thread_id: None,
            creation_source: Some(goat2_contracts::CreationSource::Web),
            model_override: None,
            quoted_message: req.quoted_message,
            trigger: None,
        }));
        id
    });
    (events, input_id)
}

/// Builds a `branch.switched` event for a sibling branch switch.
pub fn build_switch_event(
    leaf: RunId,
    previous_head_run_id: Option<RunId>,
    execution_mode: BranchExecutionMode,
    engine_ref: Option<EngineRef>,
) -> LogEvent {
    LogEvent::BranchSwitched(Box::new(goat2_contracts::BranchSwitched {
        active_head_run_id: Some(leaf),
        previous_head_run_id,
        rewound_before_run_id: None,
        execution_mode,
        engine_ref,
        restored_checkpoint_turn: None,
    }))
}

/// Builds a [goat2_contracts::BranchSwitchedResult] for switch or rewind replies.
pub fn branch_result(
    thread_id: ThreadId,
    seq: u64,
    active_head_run_id: Option<RunId>,
    execution_mode: BranchExecutionMode,
    switched: bool,
    restored_checkpoint_turn: Option<u32>,
    input_id: Option<InputId>,
) -> goat2_contracts::BranchSwitchedResult {
    goat2_contracts::BranchSwitchedResult {
        thread_id,
        seq,
        active_head_run_id,
        execution_mode,
        switched,
        restored_checkpoint_turn,
        input_id,
    }
}

#[cfg(test)]
#[path = "branch_tests.rs"]
mod tests;
