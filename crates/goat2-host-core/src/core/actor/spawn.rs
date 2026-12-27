//! Spawning the actor task and partitioning its messages.

use super::*;

/// Partition index for [`Actor::handle`] so each `Msg` variant is handled inside a compact,
/// `#[inline(never)]` boxed future rather than one monolithic `async fn` match. Exhaustive
/// (no wildcard) so any new `Msg` variant must be placed in a partition at compile time.
pub(super) fn msg_part(msg: &Msg) -> u8 {
    match msg {
        Msg::BotReceipt(..)
        | Msg::Fenced(..)
        | Msg::Ceiling(..)
        | Msg::StopForPurge { .. }
        | Msg::Delete(..)
        | Msg::DeleteIdle(..)
        | Msg::Forget
        | Msg::AcquireForkHead { .. }
        | Msg::ReleaseForkHead { .. }
        | Msg::Interrupt { .. }
        | Msg::StopStalled { .. }
        | Msg::InterruptWithCeiling { .. }
        | Msg::Stop { .. }
        | Msg::StopCascade { .. }
        | Msg::CancelTask { .. }
        | Msg::StopIdleForWorkspace(..)
        | Msg::StopForProviderLogout(..)
        | Msg::ForceStop(..)
        | Msg::StopForProviderAuthChange { .. }
        | Msg::StopForCapabilityChange(..)
        | Msg::RestartIfStale(..)
        | Msg::MemoryLimit { .. }
        | Msg::WithdrawMemory
        | Msg::ForceWithdrawMemory { .. }
        | Msg::ClearSession { .. }
        | Msg::RewindBranch { .. }
        | Msg::SwitchBranch { .. }
        | Msg::MemoryWithdrawalFailed { .. } => 0,
        Msg::Input(..)
        | Msg::FreshSessionInput(..)
        | Msg::UiInput(..)
        | Msg::TracedInput(..)
        | Msg::ChatApproval(..)
        | Msg::InputWithCeiling(..)
        | Msg::ApprovedInput(..)
        | Msg::Wake(..)
        | Msg::BoardWake(..)
        | Msg::CancelWatchWakes(..)
        | Msg::Withdraw(..)
        | Msg::TuiReleased
        | Msg::OpenTui(..)
        | Msg::ResumeQueue(..)
        | Msg::HoldQueue { .. }
        | Msg::StartQueued(..)
        | Msg::Queue(..)
        | Msg::Detach(..)
        | Msg::ChildResult { .. } => 1,
        Msg::SwitchProvider { .. }
        | Msg::MoveAccount(..)
        | Msg::TellUntold
        | Msg::ReconcileBotProvider { .. }
        | Msg::ChangeThread(..)
        | Msg::PersistenceControl { .. }
        | Msg::GoalControl { .. }
        | Msg::Resolve(..)
        | Msg::ResolveEscalation(..)
        | Msg::ResolveWithCeiling(..)
        | Msg::Organize(..)
        | Msg::OrganizeWithCeiling(..)
        | Msg::ArmSettleAfter { .. }
        | Msg::Settled => 2,
        Msg::Permit(..)
        | Msg::DiskPermit { .. }
        | Msg::DiskStartSlot { .. }
        | Msg::OverflowDuringStart { .. }
        | Msg::PlanPermit { .. } => 3,
        Msg::Started { .. }
        | Msg::Engine { .. }
        | Msg::Tick
        | Msg::WorkspaceRecreated(..)
        | Msg::Prepared(..)
        | Msg::PreparationCreated(..)
        | Msg::RetryPreparation(..)
        | Msg::ApproveWorktreeScript(..)
        | Msg::ProviderWaitCheck
        | Msg::AutoResumeUsageLimited { .. }
        | Msg::IdleCheck(..) => 4,
        #[cfg(test)]
        Msg::InspectPreparation(..) => 4,
    }
}

pub(super) fn new_actor(
    host: Host,
    card: ThreadCard,
    tx: mpsc::UnboundedSender<Msg>,
) -> (Actor, bool) {
    let parent = card.parent.as_ref().map(|p| p.thread_id.clone());
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(card.kind.clone());
        rt.parent = parent.clone();
    });
    // Only keep a persisted Stop hold when the thread actually has queued inputs waiting across
    // the restart; a Stop pressed on an empty queue leaves no held queue behind.
    let was_held = host.is_queue_held(&card.id);
    let held = if was_held {
        host.inner
            .store
            .fold(&card.id)
            .is_some_and(|f| !pending_in(&f).is_empty())
    } else {
        false
    };
    let deferred_bot_switch = crate::bot::registry::persisted_pending_deferred_switch(&host, &card);
    // An actor evicted while idle (P4-D) left its process generation in the runtime row: the
    // next session's generation continues from it.
    let pgen = host
        .runtime_of(&card.id)
        .map_or(0, |rt| rt.process_generation);
    let actor = Actor {
        bot_conversation: card.kind == ThreadKind::Bot,
        host,
        id: card.id.clone(),
        parent,
        preparing: false,
        preparation_gen: 0,
        preparation_cancel: None,
        phase: Phase::Idle,
        session: None,
        permit_wait: None,
        plan_probe_wait: None,
        permit_generation: 0,
        pgen,
        held,
        stranded: Default::default(),
        auth_held: false,
        fork_holds: std::collections::HashSet::new(),
        stopped_wait_children: std::collections::HashMap::new(),
        workspace_hold: None,
        portable_delivered: false,
        start_only: None,
        asked: Vec::new(),
        parked: false,
        start_reply: None,
        pending_goal_control: None,
        starts_admitted: false,
        start_admitted: false,
        pending_starts: 0,
        tui_check_needed: true,
        tui_wait_armed: false,
        abandoned_checkpoint: None,
        not_before: None,
        disk_retry_until: None,
        disk_retry_wait: None,
        workspace_restoring: false,
        restore_failure: None,
        idle_gen: 0,
        idle_read_only: false,
        idle_since: Instant::now(),
        wait_timer_at: None,
        usage_limit_snooze: None,
        usage_limit_snooze_attempted_until: None,
        usage_limit_recheck_streak: 0,
        auth_reprobed_at: None,
        session_signins: Vec::new(),
        preserved_signins: Vec::new(),
        signin_keys: Vec::new(),
        undeclined_signin_keys: Vec::new(),
        settled_signin_keys: std::collections::HashSet::new(),
        memory_reset_pending: false,
        fenced: std::sync::atomic::AtomicBool::new(false),
        turn_runs: std::collections::VecDeque::new(),
        cut_items: std::collections::HashMap::new(),
        native: Default::default(),
        last_finished_turn: None,
        session_requests: Vec::new(),
        cardless_session_requests: std::collections::HashSet::new(),
        settled_session_keys: std::collections::HashSet::new(),
        settle_after: None,
        last_run_end: None,
        untold_end: None,
        keep_usage_limit: false,
        fence_retry_at: None,
        fence_backoff: fence::backoff(),
        fence_lifted_at: None,
        deleted: false,
        forgotten: false,
        continuations: Vec::new(),
        progress_wake_inputs: std::collections::HashSet::new(),
        carried_cua_answers: Vec::new(),
        watch_updates_held: false,
        steering_watch_wake: false,
        urgent_wakes: Vec::new(),
        fence_restarts: 0,
        tx,
        brief_due: None,
        deferred_bot_switch,
        deferred_switch_refusal: None,
    };
    (actor, was_held)
}

pub(crate) fn spawn(host: Host, card: ThreadCard) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let tracker = host.clone();
    let (mut actor, was_held) = new_actor(host, card, tx.clone());
    // A message's stall is its time inside poll (crate::stall::PollMeter), never its awaits.
    let task = tokio::spawn(crate::stall::PollMeter::new().run(move |meter| async move {
        let mut writes = bot_write::Writes::default();
        let mut startup_pending = actor.bot_conversation;
        if !startup_pending {
            actor.recover_mailbox(was_held).await;
        }
        // P4-D: an actor that never starts an engine still leaves after its retention.
        if let Some(after) = actor.host.inner.opts.actor_idle_retention {
            actor.arm_idle_in(after);
        }
        while let Some(msg) = rx.recv().await {
            let window = meter.window();
            // The Pool's main bot (GOAT2_POOL=1): a message taken after its brain deadline is
            // dropped unanswered (the asker refuses it as fenced); else it runs inside the
            // deadline, whose effects check it right before they commit. Unwrapped here so the
            // large handle future is never nested.
            let (deadline, msg) = match msg {
                Msg::Fenced(deadline, inner) => (Some(deadline), *inner),
                msg => (None, msg),
            };
            if deadline.is_some_and(|d| d.passed()) {
                continue;
            }
            // Another machine's write (owner directive 2026-12-09): refused here, in the same step
            // as its effect, when this thread's live runtime mode is above the caller's.
            let msg = match msg {
                Msg::Ceiling(ceiling, inner) => match actor.ceiling_refusal(&ceiling) {
                    Some(refusal) => {
                        refuse(*inner, &|| refusal.clone());
                        continue;
                    }
                    None => *inner,
                },
                msg => msg,
            };
            let msg = match actor.purge_refusal(&msg) {
                Some(refusal) => {
                    refuse(msg, &|| refusal.clone());
                    continue;
                }
                None => msg,
            };
            let Some((msg, mutation)) = writes.enter(&mut actor, msg, deadline.is_some()).await
            else {
                actor.keep_fence_retry();
                continue;
            };
            if startup_pending && !mutation.read_only {
                actor.recover_mailbox(was_held).await;
                startup_pending = false;
            }
            if deadline.is_some_and(|d| d.passed()) {
                writes.leave(&actor, mutation).await;
                continue;
            }
            let label = format!("{msg:?}");
            // P4-D: an idle timer of the current generation with no engine may end this actor.
            let idle_check = matches!(&msg, Msg::IdleCheck(g) if *g == actor.idle_gen)
                && actor.session.is_none();
            let trace = match &msg {
                Msg::TracedInput(_, _, trace) | Msg::UiInput(_, _, _, Some(trace)) => {
                    Some(trace.clone())
                }
                _ => None,
            };
            // `Actor::handle` is a `#[inline(never)]` dispatcher returning a boxed per-partition
            // future, so neither this loop task nor `tokio::spawn`'s caller stack ever holds the
            // combined debug state machine of every `Msg` arm.
            actor.idle_read_only = mutation.read_only;
            let handled = actor.handle(msg);
            let brain = &goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE;
            match (trace, deadline) {
                (Some(trace), Some(d)) => {
                    brain
                        .scope(d, crate::send_trace::ACTIVE.scope(trace, handled))
                        .await
                }
                (Some(trace), None) => crate::send_trace::ACTIVE.scope(trace, handled).await,
                (None, Some(d)) => brain.scope(d, handled).await,
                (None, None) => handled.await,
            }
            actor.idle_read_only = false;
            actor.tell_untold().await;
            // A start that did not become a run (an engine start error, an unstarted run) lets its
            // workspace hold go here, whatever path set the phase back (lane E P3).
            if matches!(actor.phase, Phase::Idle | Phase::WaitingPermit) {
                actor.workspace_hold = None;
            }
            if !matches!(actor.phase, Phase::WaitingPermit)
                && let Some(wait) = actor.plan_probe_wait.take()
            {
                wait.abort();
            }
            if !matches!(actor.phase, Phase::WaitingPermit)
                && let Some(wait) = actor.permit_wait.take()
            {
                wait.abort();
            }
            if (actor.deleted || actor.is_fenced() || (actor.held && actor.start_only.is_none()))
                && let Some(wait) = actor.disk_retry_wait.take()
            {
                wait.abort();
                actor.disk_retry_until = None;
            }
            // A deleted thread's actor stays (refusing everything) until the host has deleted the
            // store thread and forgotten it, so no command can find a closed mailbox while the card
            // still exists and spawn a replacement; then it ends once no engine start is still to
            // be answered.
            if actor.deleted {
                writes.leave(&actor, mutation).await;
                if actor.forgotten && actor.pending_starts == 0 {
                    break;
                }
                continue;
            }
            actor.park_archived();
            actor.withdraw_stale_starts();
            // Watch updates held during a turn go now, together, once nothing runs.
            if actor.watch_updates_held && matches!(actor.phase, Phase::Idle) {
                actor.watch_updates_held = false;
                crate::core::pr_watch::flush_soon(&actor.host, &actor.id);
            }
            if actor.deferred_bot_switch.is_some()
                && matches!(actor.phase, Phase::Idle)
                && actor.apply_deferred_bot_switch().await
            {
                actor.maybe_start();
            }
            if actor.is_fenced() {
                actor.settle_fenced().await;
                if let Some(wait) = actor.permit_wait.take() {
                    wait.abort();
                }
                // A message a bot thread takes without write admission recovers nothing.
                if mutation.read_only {
                    actor.keep_fence_retry();
                } else {
                    actor.recover_fenced().await;
                }
            }
            actor.answer_queued_start();
            actor.sync_runtime();
            writes.leave(&actor, mutation).await;
            let fields = || serde_json::json!({ "thread": actor.id, "msg": label });
            let stall = &actor.host.inner.stall;
            stall.record_polled("actor", window.finish(), fields);
            if idle_check && actor.evict(&mut rx) {
                break;
            }
        }
    }));
    tracker.track(&task);
    tx
}

impl Actor {
    // A bot actor opened before the Hub is ready defers this work until its
    // first admitted message. Recovery itself can append to the thread.
    pub(super) async fn recover_mailbox(&mut self, was_held: bool) {
        if was_held && !self.held {
            self.host.set_queue_held(&self.id, false);
        }
        self.settle_interrupted_preparation();
        self.close_stale_session_signins();
        self.close_stale_session_work().await;
        if self.deferred_bot_switch.is_some() && matches!(self.phase, Phase::Idle) {
            self.apply_deferred_bot_switch().await;
        }
    }
}
