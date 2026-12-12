//! Shared constants and helpers for the actor's runs, sessions and wakes.

use super::*;

/// The persisted `request.opened` summary of a sign-in. It is constant: an engine message can
/// carry codes or tokens in forms no redaction reliably finds (URL paths, `mailto:`, brackets in
/// a path, bare codes), so none of it goes to `goat.jsonl`. The message and link stay in memory
/// only ([crate::core::SigninLink]).
pub(super) const SIGNIN_SUMMARY: &str = "Sign in to continue";
/// Least time between two provider re-probes an engine's AuthRequired triggers on one thread.
pub(super) const AUTH_REPROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// P0-01.8 (v1 #3973): the engine half. An engine passes its real provider write of memory it
/// was handed (a recalled block, a session's frozen memory) through this gate: under the memory
/// send fence (shared; a memory-off change holds it exclusively around storing the change) it
/// checks [memory_send_allowed] again, so no memory gathered before a change reaches the
/// provider after it. A turn on a session that carries frozen memory checks that session's
/// policy too: the engine may send the session's instructions with the turn.
/// Whether `now` differs from the refusal reported last (and remember it): a retry that is
/// refused the same way is reported once.
pub(super) fn first_report<T: PartialEq>(last: &mut Option<T>, now: T) -> bool {
    if last.as_ref() == Some(&now) {
        return false;
    }
    *last = Some(now);
    true
}

/// A one-reply model override runs alone: the batch is that input alone when it comes first, or
/// stops before it (as a continuation does).
pub(super) fn alone_with_override(mut batch: Vec<QueuedInput>) -> Vec<QueuedInput> {
    if let Some(at) = batch.iter().position(|q| q.model_override.is_some()) {
        batch.truncate(at.max(1));
    }
    batch
}

pub(super) struct MemorySendGate {
    /// Weak: a provider session keeps its gate, and must not keep a shut-down host (and its
    /// store) alive through it.
    pub(super) host: std::sync::Weak<crate::core::Inner>,
    pub(super) thread: ThreadId,
    /// Every policy the write's memory was gathered under (the turn's, the session's).
    pub(super) policies: Vec<MemoryPolicy>,
    pub(super) capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
}

#[async_trait::async_trait]
impl crate::engine::SendGate for MemorySendGate {
    async fn acquire(&self) -> Result<crate::engine::SendPermit, crate::engine::SendRefused> {
        let Some(inner) = self.host.upgrade() else {
            return Err(crate::engine::SendRefused);
        };
        let host = Host { inner };
        let fence = host.inner.secrets.memory().send_fence_read().await;
        if capability_policy_current(&host, &self.thread, self.capability_policy)
            && self.policies.iter().all(|&(generation, ceiling)| {
                memory_send_allowed(&host, &self.thread, generation, ceiling)
            })
        {
            Ok(crate::engine::SendPermit::new(fence))
        } else {
            Err(crate::engine::SendRefused)
        }
    }
}

pub(super) fn capability_policy_current(
    host: &Host,
    thread: &ThreadId,
    policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
) -> bool {
    policy.is_none_or(|(generation, caps)| {
        host.inner.secrets.memory().policy_generation_for(thread) == generation
            && crate::bot::capabilities::effective_thread_capabilities(host, thread) == caps
    })
}

/// P0-01.8: the memory policy (generation, ceiling) some memory was gathered under.
pub(super) type MemoryPolicy = (u64, crate::memory::LaunchMemoryCeiling);

/// P0-01.8: a session's [EngineSession::withdraw_memory] call, running on its own task.
#[derive(Clone)]
pub(super) struct SessionWithdrawal {
    /// Turns true once the call has answered (or failed, or reached its bound) and its result is
    /// recorded in [crate::core::memory_withdraw::MemoryWithdrawals].
    pub(super) ended: tokio::sync::watch::Receiver<bool>,
    /// Set when a stop sent the engine's shutdown while the call still ran: its failure is then
    /// the stop's doing and is not counted.
    pub(super) host_stopped: Arc<std::sync::atomic::AtomicBool>,
}

/// P0-01.8: why a session whose frozen memory was withdrawn stops, and why a run that found it
/// out in its send window ends without sending (its inputs go back to the queue and run on the
/// fresh session).
pub(super) const MEMORY_WITHDRAWN_RESTART: &str =
    "memory was turned off: the engine session restarts without its memory before the next turn";
/// P0-01.8: why a session whose memory withdrawal failed or timed out is stopped (and a run on it
/// ends).
pub(super) const MEMORY_WITHDRAWAL_FAILED: &str =
    "memory was turned off and the engine session could not drop it: the session stopped";

/// P0-01.8 (v1 #3973): whether memory gathered under `generation` and `ceiling` may still go to
/// the provider: memory is on, the thread's ceiling is the one it was gathered under, and no
/// memory-off or ceiling change happened in between (the policy generation did not move).
pub(super) fn memory_send_allowed(
    host: &Host,
    thread: &ThreadId,
    generation: u64,
    ceiling: crate::memory::LaunchMemoryCeiling,
) -> bool {
    let memory = host.inner.secrets.memory();
    memory.policy_generation_for(thread) == generation
        && memory.is_enabled()
        && host.inner.settings.get().memory_enabled
        && crate::bot::capabilities::personal_memory_access(host, thread)
        && memory.thread_ceiling(thread) == ceiling
}

/// Queued work held by the session's terminal UI looks again this often when no terminal event
/// arrives (core offline or an event missed); normally a `finished` event wakes it at once.
pub(super) const TUI_RECHECK: std::time::Duration = std::time::Duration::from_secs(30);
/// Item id prefix of a runless engine request (`SessionRequestOpened`): marks it across a
/// restart, when the session that raised it is gone.
pub(crate) const SESSION_REQUEST_ITEM_PREFIX: &str = "engine-session:";
/// `clientRequestId` prefix of an engine continuation input (`continuation:<key>`).
pub(super) const CONTINUATION_PREFIX: &str = "continuation:";
/// Key prefix of a peer thread's send to a thread it did not launch (`mcp/remote_dispatch.rs`).
pub(crate) const FOREIGN_PEER_SEND: &str = "remote-other";

/// Turns of one engine session remembered for late items.
pub(super) const TURN_RUNS_KEPT: usize = 64;

/// An engine-native subagent of the session: the turn it came from (unknown = `None`) and
/// when it reported its end, if it did.
pub(super) struct LiveSubagent {
    pub(super) origin: Option<String>,
    pub(super) ended: Option<Instant>,
}

/// A subagent status after which nothing more happens.
pub(super) fn is_terminal(status: goat2_contracts::TurnItemStatus) -> bool {
    use goat2_contracts::TurnItemStatus as S;
    matches!(
        status,
        S::Completed | S::Failed | S::Cancelled | S::Interrupted
    )
}

/// The parent's wake input for a child result. The clientRequestId names (child, child run).
pub(crate) fn wake_input(outcome: &ChildOutcome, child_title: &str) -> NewInput {
    let status = serde_json::to_value(&outcome.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let text = format!(
        "[child thread {} \"{}\" finished: {}]\n{}",
        outcome.child_thread_id, child_title, status, outcome.summary
    );
    NewInput {
        caller_run: None,
        from: InputSource::Child {
            thread_id: outcome.child_thread_id.clone(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: format!(
            "child:{}:{}",
            outcome.child_thread_id,
            outcome
                .child_run_id
                .as_ref()
                .map_or("restart", |r| r.as_str())
        ),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
    }
}

/// The reason a failed engine start records: one "engine start failed:" prefix whatever the
/// error (a StartFailed error already names it in its Display).
pub(super) fn start_failure(error: &crate::engine::EngineError) -> String {
    match error {
        crate::engine::EngineError::StartFailed(reason) => format!("engine start failed: {reason}"),
        other => format!("engine start failed: {other}"),
    }
}

/// The summary of the hold a run whose engine could not start opens: an agent may answer this
/// one over MCP (`thread.resend`), since nothing reached the engine (the screens match it too,
/// apps/web/src/host/cardSelectors.ts FAILED_START_SUMMARY).
pub(crate) const START_FAILED_SUMMARY: &str = "The engine could not start. Retry or drop?";

/// The resend request a run that never reached the engine opens (an engine start that failed
/// or was declined). Written before that run's run.finished in the same append: the store then
/// holds the run's still-queued inputs behind it (structure: Fold resend rule), and the person
/// chooses resend (safe, nothing was sent) or drop.
pub(super) fn model_refused_hold(run_id: &RunId) -> LogEvent {
    let mut hold = start_failed_hold(run_id, None);
    if let LogEvent::RequestOpened(request) = &mut hold {
        request.summary =
            "The model could not run here, so nothing was sent. Retry or drop?".to_owned();
    }
    hold
}

/// `context` says why when the start failed after its missing worktree could not be restored.
pub(super) fn start_failed_hold(run_id: &RunId, context: Option<String>) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: crate::store::resend_request_id(run_id),
        run_id: Some(run_id.clone()),
        item_id: None,
        kind: RequestKind::Resend,
        summary: START_FAILED_SUMMARY.to_owned(),
        context,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

/// The item a stream the ending run cut off becomes: the streamed item's id, the text streamed so
/// far, status interrupted. Assistant text, reasoning and plan streams only: command and
/// file-change output belong to their tool's item, and an unknown kind has no body to fill. Ids
/// follow the drivers (Codex and ACP use the item id as message and plan id). The engine's ordinal
/// is unknown here: the item's place is its log line, just before the run's run.finished. Text over
/// the line limit moves to a blob in the store, as for any item.
pub(super) fn cut_off_item(
    thread: &ThreadId,
    run: &ActiveRun,
    stream: crate::core::StreamingText,
    now: &str,
) -> Option<ItemCompleted> {
    if stream.text.trim().is_empty() {
        return None;
    }
    let id = stream.item_id;
    let body = match stream.kind {
        ContentStreamKind::AssistantText => TurnItemBody::AssistantMessage {
            phase: None,
            delivery: None,
            message_id: MessageId::new(id.as_str()),
            text: stream.text,
            attachments: None,
            streaming: false,
        },
        ContentStreamKind::ReasoningText | ContentStreamKind::ReasoningSummaryText => {
            TurnItemBody::Reasoning {
                text: stream.text,
                streaming: false,
            }
        }
        ContentStreamKind::PlanText => TurnItemBody::ProposedPlan {
            plan_id: PlanId::new(id.as_str()),
            markdown: stream.text,
            streaming: false,
        },
        ContentStreamKind::CommandOutput
        | ContentStreamKind::FileChangeOutput
        | ContentStreamKind::WidgetHtml
        | ContentStreamKind::Unknown => return None,
    };
    Some(ItemCompleted {
        run_id: run.run_id.clone(),
        item: TurnItem {
            id,
            thread_id: thread.clone(),
            run_id: Some(run.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!run.turn_id.is_empty()).then(|| run.turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Interrupted,
            title: None,
            started_at: (!stream.at.is_empty()).then_some(stream.at),
            completed_at: Some(now.to_owned()),
            updated_at: now.to_owned(),
            body,
        },
        engine_locator: None,
        blob: None,
    })
}

/// v1's worker profile `maxLanes` (packages/contracts/src/permissionProfiles.ts:43 @ 916b5ccc1b2):
/// a worker's native subagents may research and review (RoleTemplates.ts:64), although it cannot
/// start GOAT children.
const WORKER_NATIVE_SUBAGENTS: u32 = 3;

/// The most engine-native subagents a thread's engine may run (GOAT v1 goatclaw `maxLanes` as
/// `nativeSubagentLimit`, apps/server/src/orchestration-v2/goatSessionConfig.ts:10-26 @
/// 916b5ccc1b2), as v1 with goatclaw on (lane E): a person's thread gets its child budget
/// (`max_children`, default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32); a worker gets v1's worker
/// profile ([WORKER_NATIVE_SUBAGENTS]); a bot thread none, as v1's bot session
/// (`sessionNativeSubagentLimit` 0), and delegates through workers; a kind this build does not
/// know none (fail closed).
pub(super) fn native_subagent_limit(
    kind: &goat2_contracts::ThreadKind,
    max_children: usize,
) -> u32 {
    match kind {
        goat2_contracts::ThreadKind::User => u32::try_from(max_children).unwrap_or(u32::MAX),
        goat2_contracts::ThreadKind::Worker => WORKER_NATIVE_SUBAGENTS,
        _ => 0,
    }
}

/// Resolves the per-worktree scratch directory (`GOAT_SCRATCH`) consistently with
/// `crate::worktree::directory::resolve_worktree_scratch_dir`.
///
/// Scoped to threads with an explicit `worktree_path` so non-worktree threads (e.g. `$HOME`) do
/// not create unmanaged scratch directories that worktree cleanup would never reclaim.
pub fn resolve_thread_scratch_dir(
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    _cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let target = workspace
        .and_then(|w| w.worktree_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())?;
    crate::worktree::directory::resolve_worktree_scratch_dir(
        home,
        &data_dir.join("worktrees"),
        std::path::Path::new(target),
    )
    .ok()
}

/// Injects `GOAT_SCRATCH` into an engine provider target's launch environment without overriding
/// an explicitly configured value.
pub(crate) fn inject_engine_workspace_env(
    target: &mut crate::engine::ProviderTarget,
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) {
    let Some(scratch_dir) = resolve_thread_scratch_dir(workspace, cwd, home, data_dir) else {
        return;
    };
    let _ = std::fs::create_dir_all(&scratch_dir);
    let launch = target.launch.get_or_insert_with(Default::default);
    launch
        .env
        .entry("GOAT_SCRATCH".to_owned())
        .or_insert_with(|| scratch_dir.to_string_lossy().into_owned());
}

/// Queued inputs no run carries yet.
pub(super) fn pending_in(fold: &goat2_contracts::Fold) -> Vec<QueuedInput> {
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .cloned()
        .collect()
}

/// Ambiguous deliveries wait for a person (a resend request or held inputs).
pub(super) fn resend_blocked_in(fold: &goat2_contracts::Fold) -> bool {
    !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
}
