//! Pure in-thread conversation rewind & turn branching (`< 1/2 >`) logic.
//!
//! All branch topology reconstruction, MRU leaf resolution, proven session-head native-resume
//! checks, active-branch context isolation, and Track B redacted carryover rendering live here
//! (outside `goat2-host-core`) so host core, bot briefs, Auto Hub, and WS replay share one
//! deterministic implementation.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    BranchExecutionMode, DeliveredAs, DeliveryOutcome, EngineDriver, EngineRef, EngineTurnRef,
    InputId, LogEvent, LogLine, ProviderInstanceId, RunId, RunOutcome, ThreadId,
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

impl BranchTree {
    /// Reconstruct the branch tree from chronological log lines, optionally bounded at `through_seq`.
    pub fn from_lines(lines: &[LogLine], through_seq: Option<u64>) -> Self {
        let mut tree = Self::default();
        let mut current_provider: Option<ProviderInstanceId> = None;
        let mut current_engine_ref: Option<EngineRef> = None;
        let mut next_order: usize = 0;

        for line in lines {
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
                    if let Some(head) = &sw.active_head_run_id {
                        tree.stamp_ancestors_active(head, line.seq);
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
                    if !tree.nodes.contains_key(&run_id) {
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
                    tree.active_head = Some(run_id.clone());
                    tree.stamp_ancestors_active(&run_id, line.seq);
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
                    if delivered.outcome == DeliveryOutcome::Accepted
                        && delivered.delivered_as == DeliveredAs::Turn =>
                {
                    tree.input_run_by_id
                        .insert(delivered.input_id.clone(), delivered.run_id.clone());
                }
                LogEvent::RunFinished(finished) => {
                    if let Some(node) = tree.nodes.get_mut(&finished.run_id) {
                        node.finished_seq = Some(line.seq);
                        node.outcome = Some(finished.outcome.clone());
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
                    let rid = finished.run_id.clone();
                    tree.stamp_ancestors_active(&rid, line.seq);
                }
                _ => {}
            }
        }

        tree
    }

    fn stamp_ancestors_active(&mut self, start: &RunId, seq: u64) {
        let mut cur = Some(start.clone());
        let mut seen = HashSet::new();
        while let Some(id) = cur {
            if !seen.insert(id.clone()) {
                break;
            }
            let Some(node) = self.nodes.get_mut(&id) else {
                break;
            };
            if seq > node.last_active_seq {
                node.last_active_seq = seq;
            }
            cur = node.parent_run_id.clone();
        }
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
        let head = target_head.cloned().or_else(|| self.active_head.clone());
        let active_runs = self.ancestor_set(head.as_ref());

        // Find the latest `session.cleared` belonging to the active branch (ignoring clears on
        // inactive sibling branches).
        let active_clear_seq = lines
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
        for line in lines {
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
}

/// Convenience helper: filter `lines` to the active branch at `through_seq` (or at `target_head`
/// when provided), strictly after any active-branch `session.cleared`.
///
/// Fast-path for linear threads without `target_head`/`through_seq`: returns only lines after the
/// latest `session.cleared`.
pub fn active_branch_lines_at(
    lines: &[LogLine],
    target_head: Option<&RunId>,
    through_seq: Option<u64>,
) -> Vec<LogLine> {
    let has_branch = lines
        .iter()
        .any(|line| matches!(line.event, LogEvent::BranchSwitched(_)));
    if !has_branch && target_head.is_none() {
        let bounded: &[LogLine] = match through_seq {
            Some(limit) => {
                let end = lines
                    .iter()
                    .position(|line| line.seq > limit)
                    .unwrap_or(lines.len());
                &lines[..end]
            }
            None => lines,
        };
        let clear_idx = bounded
            .iter()
            .rposition(|line| matches!(line.event, LogEvent::SessionCleared(_)));
        return match clear_idx {
            Some(idx) => bounded[idx + 1..].to_vec(),
            None => bounded.to_vec(),
        };
    }
    let tree = BranchTree::from_lines(lines, through_seq);
    tree.active_lines(lines, target_head, through_seq)
}

/// Choose Track A (`NativeResume`) vs Track B (`ContextCarryover` / `FreshRoot`) when switching to
/// an existing branch leaf (or root).
pub fn plan_branch_switch_execution(
    tree: &BranchTree,
    target_leaf: Option<&RunId>,
    current_provider_instance_id: &ProviderInstanceId,
    bot_invalidated_ref: impl Fn(&str) -> bool,
) -> (BranchExecutionMode, Option<EngineRef>) {
    let Some(leaf) = target_leaf else {
        return (BranchExecutionMode::FreshRoot, None);
    };
    if let Some(er) = tree.proven_native_resume_ref(leaf, current_provider_instance_id)
        && !bot_invalidated_ref(&er.id)
    {
        return (BranchExecutionMode::NativeResume, Some(er));
    }
    (BranchExecutionMode::ContextCarryover, None)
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
    let input_id = req
        .new_text
        .filter(|t| !t.trim().is_empty() || !req.attachments.is_empty())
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
mod tests {
    use super::*;
    use goat2_contracts::{
        BranchSwitched, DeliveredAs, DeliveryOutcome, EngineConfig, FollowUpMode, InputAccepted,
        InputDelivered, InputMode, InputSource, ItemCompleted, ItemId, ModelSelection, RunAccepted,
        RunFinished, RunStarted, RuntimeMode, SessionClearReason, SessionCleared, ThreadCreated,
        ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
    };

    fn ts() -> String {
        "2026-12-16T00:00:00Z".to_owned()
    }

    fn created_line(seq: u64) -> LogLine {
        LogLine::new(
            seq,
            ts(),
            LogEvent::ThreadCreated(Box::new(ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Test".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId::new("codex"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-6.1-terra".into(),
                        options: None,
                    },
                    cwd: "/tmp".into(),
                    runtime_mode: RuntimeMode::FullAccess,
                    interaction_mode: None,
                },
                follow_up_mode: FollowUpMode::Steer,
            })),
        )
    }

    fn append_turn(
        lines: &mut Vec<LogLine>,
        run: &str,
        input: &str,
        user_text: &str,
        reply_text: &str,
        session_id: &str,
    ) {
        let mut seq = lines.last().map_or(0, |l| l.seq);
        let run_id = RunId::new(run);
        let input_id = InputId::new(input);
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::InputAccepted(InputAccepted {
                input_id: input_id.clone(),
                client_request_id: format!("req_{input}"),
                from: InputSource::User,
                text: user_text.into(),
                mode: InputMode::Steer,
                attachments: Vec::new(),
                context_records: Vec::new(),
                starts_run: true,
                kind: None,
                source: None,
                request_hash: None,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                model_override: None,
            }),
        ));
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: vec![input_id.clone()],
                generation: 1,
                engine_ref: Some(EngineRef {
                    driver: EngineDriver::Codex,
                    id: session_id.into(),
                }),
            }),
        ));
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::RunAccepted(RunAccepted {
                run_id: run_id.clone(),
                engine_turn_ref: Some(EngineTurnRef {
                    driver: EngineDriver::Codex,
                    id: format!("turn_{run}"),
                }),
                actual_execution: None,
            }),
        ));
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::InputDelivered(InputDelivered {
                input_id,
                run_id: run_id.clone(),
                delivered_as: DeliveredAs::Turn,
                outcome: DeliveryOutcome::Accepted,
            }),
        ));
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run_id.clone(),
                item: TurnItem {
                    id: ItemId::new(format!("msg_{run}")),
                    thread_id: ThreadId::new("thr_1"),
                    run_id: Some(run_id.clone()),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 1,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: Some(ts()),
                    completed_at: Some(ts()),
                    updated_at: ts(),
                    body: TurnItemBody::AssistantMessage {
                        message_id: format!("msg_{run}").into(),
                        text: reply_text.into(),
                        streaming: false,
                        phase: None,
                        delivery: None,
                        attachments: None,
                    },
                },
                engine_locator: None,
                blob: None,
            })),
        ));
        seq += 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::RunFinished(RunFinished {
                run_id,
                outcome: RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ));
    }

    #[test]
    fn tree_resolves_nested_mru_leaves_and_isolates_active_context() {
        let mut lines = vec![created_line(1)];
        append_turn(&mut lines, "run_1", "in_1", "Build X", "Built X", "sess_a");
        append_turn(
            &mut lines,
            "run_2",
            "in_2",
            "Use SQLite",
            "SQLite done",
            "sess_a",
        );
        append_turn(
            &mut lines,
            "run_3",
            "in_3",
            "Add index",
            "Index done",
            "sess_a",
        );

        // Rewind before run_2 -> active head becomes run_1
        let seq = lines.last().unwrap().seq + 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("run_1")),
                previous_head_run_id: Some(RunId::new("run_3")),
                rewound_before_run_id: Some(RunId::new("run_2")),
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            })),
        ));
        append_turn(
            &mut lines,
            "run_4",
            "in_4",
            "Use Postgres",
            "Postgres done",
            "sess_b",
        );

        let tree = BranchTree::from_lines(&lines, None);
        assert_eq!(tree.active_head, Some(RunId::new("run_4")));
        assert_eq!(
            tree.parent_of(&RunId::new("run_2")),
            Some(Some(RunId::new("run_1")))
        );
        assert_eq!(
            tree.parent_of(&RunId::new("run_4")),
            Some(Some(RunId::new("run_1")))
        );
        assert_eq!(
            tree.resolve_leaf(&RunId::new("run_2")),
            Some(RunId::new("run_3"))
        );
        assert_eq!(
            tree.resolve_leaf(&RunId::new("run_4")),
            Some(RunId::new("run_4"))
        );

        // Proven native resume: sess_a was last run at run_3, NOT mutated by sess_b!
        let provider = ProviderInstanceId::new("codex");
        assert_eq!(
            tree.proven_native_resume_ref(&RunId::new("run_3"), &provider)
                .map(|r| r.id),
            Some("sess_a".into())
        );
        // run_1 is NOT the latest run on sess_a (run_3 ran later on sess_a), so run_1 CANNOT native-resume sess_a!
        assert_eq!(
            tree.proven_native_resume_ref(&RunId::new("run_1"), &provider),
            None
        );

        // Active lines on Branch 2 (run_1 -> run_4) MUST NOT contain run_2 or run_3 or in_2 or in_3!
        let active = active_branch_lines_at(&lines, None, None);
        let texts: Vec<&str> = active
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::InputAccepted(i) => Some(i.text.as_str()),
                LogEvent::ItemCompleted(c) => match &c.item.body {
                    TurnItemBody::AssistantMessage { text, .. } => Some(text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec!["Build X", "Built X", "Use Postgres", "Postgres done"]
        );

        // Inactive branch session.cleared must NOT wipe Branch 2!
        let seq = lines.last().unwrap().seq + 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("run_3")),
                previous_head_run_id: Some(RunId::new("run_4")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::NativeResume,
                engine_ref: Some(EngineRef {
                    driver: EngineDriver::Codex,
                    id: "sess_a".into(),
                }),
                restored_checkpoint_turn: None,
            })),
        ));
        let seq = lines.last().unwrap().seq + 1;
        lines.push(LogLine::new(
            seq,
            ts(),
            LogEvent::SessionCleared(SessionCleared {
                reason: SessionClearReason::UserClear,
                cleared_by: None,
            }),
        ));
        let tree_after_clear = BranchTree::from_lines(&lines, None);
        // sess_a is now invalidated by SessionCleared
        assert_eq!(
            tree_after_clear.proven_native_resume_ref(&RunId::new("run_3"), &provider),
            None
        );
        // Branch 2 (run_4) still retains its full history unaffected by Branch 1's clear!
        let b2_lines = active_branch_lines_at(&lines, Some(&RunId::new("run_4")), None);
        assert!(
            b2_lines.iter().any(
                |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "Use Postgres")
            )
        );
        assert!(
            b2_lines
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "Build X"))
        );
    }
}
