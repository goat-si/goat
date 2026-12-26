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

pub(super) struct MemorySendGate {
    /// Weak: a provider session keeps its gate, and must not keep a shut-down host (and its
    /// store) alive through it.
    pub(super) host: std::sync::Weak<crate::core::Inner>,
    pub(super) thread: ThreadId,
    /// Every policy the write's memory was gathered under (the turn's, the session's).
    pub(super) policies: Vec<MemoryPolicy>,
    pub(super) capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
    /// The model the turn goes to, when the thread holds Google Workspace data.
    pub(super) transfer_to: Option<goat2_contracts::ModelSelection>,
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
            && self.transfer_to.as_ref().is_none_or(|selection| {
                host.thread_transfer_refusal(&self.thread, selection)
                    .is_none()
            })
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

pub(super) fn child_title(child: Option<ThreadCard>) -> String {
    child.map(|card| card.title).unwrap_or_default()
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
    let run = outcome.child_run_id.as_ref();
    let run = run.map_or("restart", |r| r.as_str());
    let key = format!("child:{}:{run}", outcome.child_thread_id);
    NewInput {
        from: InputSource::Child {
            thread_id: outcome.child_thread_id.clone(),
        },
        ..NewInput::system(text, key)
    }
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
    mut stream: crate::core::StreamingText,
    now: &str,
) -> Option<ItemCompleted> {
    let _ = stream.gate_emit(None);
    goat2_host_kit::stream_retry_recovery::cut_off_stream_item(
        thread,
        &run.run_id,
        &run.turn_id,
        stream.item_id,
        stream.kind,
        stream.text,
        (!stream.at.is_empty()).then_some(stream.at),
        now,
    )
}

pub(super) use goat2_host_kit::stranded_queue::{pending_in, resend_blocked_in};
pub use goat2_host_ports::core::engine_start::resolve_thread_scratch_dir;
pub(crate) use goat2_host_ports::core::engine_start::{
    START_FAILED_SUMMARY, inject_engine_workspace_env,
};
pub(super) use goat2_host_ports::core::engine_start::{
    model_refused_hold, native_subagent_limit, start_failed_hold, start_failure,
};
