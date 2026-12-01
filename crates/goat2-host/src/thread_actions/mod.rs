//! Host `thread_actions` module (lane P5-T): settle / unsettle, the auto-settle switch and sweep,
//! snooze / unsnooze and the snooze wake rules, lifted from GOAT v1 at `916b5ccc1b2`
//! (`ThreadSettlementService.ts`, `Orchestrator.ts` thread commands, client-runtime
//! `state/threadSettled.ts`; rows in docs/PROVENANCE.md).
//!
//! Each action is decided and written inside the thread's actor (`Msg::Organize`), so it is
//! ordered with run starts and queue edits the way v1 serialized thread commands. An action writes
//! one `thread.changed` with only the card fields that change, and nothing when none does
//! (PRD part5/thread-actions.md section 6). The auto-settle sweep reads cards only.
//!
//! The sidebar's command frames (lane C C5-2c: `settle_thread`, `unsettle_thread`,
//! `snooze_thread`, `unsnooze_thread`, `set_auto_settle`) reach [Host::organize] through
//! `core/commands.rs`; the agent surface `thread.organize` is the next slice.

pub mod rules;
pub(crate) mod timers;
pub mod title;
pub mod title_prompt;

#[cfg(test)]
mod tests;

use goat2_contracts::{
    Fold, QueuedInput, RequestKind, SettledOverride, ThreadCard, ThreadChanged, ThreadId,
};

use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::{Msg, Refusal};
pub use rules::{CardTimes, format_ms, now_ms, parse_ms};

/// A thread action, named after its v1 command (orchestrationV2.ts:2955-2993).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrganizeOp {
    /// `thread.settle`: optional `settledAt` (RFC 3339; default now) and v1's
    /// `expectedLatestRunId` (refused with `stale_run` when the thread ran again since).
    Settle {
        settled_at: Option<String>,
        expected_latest_run_id: Option<goat2_contracts::RunId>,
    },
    /// `thread.unsettle`.
    Unsettle,
    /// `thread.snooze`: wake time, RFC 3339, in the future.
    Snooze { snoozed_until: String },
    /// `thread.unsnooze`.
    Unsnooze,
    /// `thread.auto-settle.set`.
    SetAutoSettle { enabled: bool },
}

/// What the actor knows that the fold does not.
#[derive(Debug, Clone, Default)]
pub struct ActorFacts {
    /// A run is going, starting or waiting for its slot.
    pub running: bool,
    /// Inputs queued and not yet in a run.
    pub pending: Vec<QueuedInput>,
    /// Which queued inputs are engine continuations (automatic, like a child's result).
    pub automatic: Vec<goat2_contracts::InputId>,
    /// The thread's latest run (the active one, else the last started); filled only when an
    /// action asks for it (`Settle.expected_latest_run_id`).
    pub latest_run_id: Option<goat2_contracts::RunId>,
    /// Open requests the engine raised outside any run (its session requests).
    pub engine_requests: Vec<goat2_contracts::RequestId>,
}

/// What an admitted action does, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub cancel_requests: Vec<goat2_contracts::RequestId>,
    pub cancel_inputs: Vec<goat2_contracts::InputId>,
    pub change: Option<ThreadChanged>,
}

fn refuse(message: String) -> Refusal {
    Refusal::new(Reason::NotAllowed, message)
}

/// v1 Orchestrator.ts:12144-12148 wording.
pub(crate) fn changed_before_auto_settle(id: &ThreadId) -> Refusal {
    refuse(format!("Thread {id} changed before automatic settlement."))
}

/// Decide an action on the thread's current card and fold (v1 Orchestrator.ts:2702-3125 and
/// 12131-12177 for the thread-settlement commands).
pub fn decide(
    op: &OrganizeOp,
    card: &ThreadCard,
    fold: &Fold,
    facts: &ActorFacts,
    now_ms: i64,
) -> Result<Plan, Refusal> {
    let id = &card.id;
    // v1 :2709-2727 (thread.auto-settle runs as thread.settle, so it is refused the same way).
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    let now = format_ms(now_ms);
    let mut change = ThreadChanged::default();
    let mut plan = Plan::default();
    match op {
        OrganizeOp::Settle {
            settled_at,
            expected_latest_run_id,
        } => {
            // v1 settlementAdmission `stale` (goat/ThreadSettlementAdmission.ts:9-12, 27) and its
            // refusal (Orchestrator.ts:2801-2806). v1 queues every message as a run of its own, so
            // any queued message (a child's result or a continuation too) is a run newer than the
            // one the client saw: with an expected run, a queued input is stale, never dropped.
            if let Some(expected) = expected_latest_run_id
                && (facts.latest_run_id.as_ref() != Some(expected) || !facts.pending.is_empty())
            {
                return Err(Refusal::new(
                    Reason::StaleRun,
                    "The thread received another run before settlement.",
                ));
            }
            settle(
                card,
                fold,
                facts,
                settled_at.as_deref(),
                &now,
                &mut plan,
                &mut change,
            )?
        }
        OrganizeOp::Unsettle => {
            // v1 :3088-3097.
            let already_active = card.settled_override == Some(SettledOverride::Active);
            if !already_active {
                change.settled_override = Some(Some(SettledOverride::Active));
                change.unsettled_at = Some(Some(now.clone()));
            }
            if card.settled_at.is_some() {
                change.settled_at = Some(None);
            }
        }
        OrganizeOp::Snooze { snoozed_until } => {
            // v1 :2984-3031.
            let until = parse_ms(snoozed_until)
                .filter(|until| *until > now_ms)
                .ok_or_else(|| {
                    refuse(format!(
                        "Thread {id} snooze wake time {snoozed_until} is not in the future."
                    ))
                })?;
            if fold
                .open_requests
                .iter()
                .any(|r| r.kind != RequestKind::Question)
            {
                return Err(refuse(format!(
                    "Thread {id} has a pending approval and cannot be snoozed."
                )));
            }
            if facts
                .pending
                .iter()
                .any(|q| !rules::is_automatic(q, &facts.automatic))
            {
                return Err(refuse(format!(
                    "Thread {id} has a queued run and cannot be snoozed."
                )));
            }
            // v1 :3098-3107: re-snoozing acknowledges the latest wake even at the same time.
            change.snoozed_until = Some(Some(format_ms(until)));
            change.snoozed_at = Some(Some(now.clone()));
        }
        OrganizeOp::Unsnooze => {
            // v1 :3108-3117: an awake thread changes nothing; a snoozed one wakes now.
            if card.snoozed_until.is_some() {
                change.snoozed_until = Some(None);
                change.last_snooze_wake_at = Some(Some(now.clone()));
            }
            if card.snoozed_at.is_some() {
                change.snoozed_at = Some(None);
            }
        }
        OrganizeOp::SetAutoSettle { enabled } => {
            // v1 :3118-3125.
            match (enabled, card.auto_settle_disabled_at.is_some()) {
                (true, true) => change.auto_settle_disabled_at = Some(None),
                (false, false) => change.auto_settle_disabled_at = Some(Some(now.clone())),
                _ => {}
            }
        }
    }
    if change != ThreadChanged::default() {
        plan.change = Some(change);
    }
    Ok(plan)
}

/// v1 thread.settle admission (:2781-2841) and transition (:3063-3087).
fn settle(
    card: &ThreadCard,
    fold: &Fold,
    facts: &ActorFacts,
    settled_at: Option<&str>,
    now: &str,
    plan: &mut Plan,
    change: &mut ThreadChanged,
) -> Result<(), Refusal> {
    let settled_at = match settled_at {
        Some(value) => Some(parse_ms(value).map(format_ms).ok_or_else(|| {
            Refusal::new(
                Reason::InvalidRequest,
                format!("settledAt {value} is not an RFC 3339 time"),
            )
        })?),
        None => None,
    };
    let admission = rules::settlement_admission(
        &fold.open_requests,
        facts.running,
        &facts.pending,
        &facts.automatic,
        &facts.engine_requests,
    );
    if let Some(blocker) = admission.blocker {
        return Err(refuse(format!("Thread {} {blocker}", card.id)));
    }
    plan.cancel_requests = admission.cancel_requests;
    plan.cancel_inputs = admission.cancel_inputs;
    let was_pinned = card.pinned_at.is_some();
    let already_settled = card.settled_override == Some(SettledOverride::Settled)
        && card.settled_at.is_some()
        && !was_pinned;
    if card.settled_override != Some(SettledOverride::Settled) {
        change.settled_override = Some(Some(SettledOverride::Settled));
    }
    if !already_settled {
        let at = settled_at.unwrap_or_else(|| now.to_owned());
        if card.settled_at.as_deref() != Some(at.as_str()) {
            change.settled_at = Some(Some(at));
        }
    }
    // A settled thread leaves Pinned and its snooze ends.
    if card.unsettled_at.is_some() {
        change.unsettled_at = Some(None);
    }
    if was_pinned {
        change.pinned_at = Some(None);
    }
    if card.pin_order_key.is_some() {
        change.pin_order_key = Some(None);
    }
    if card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
    }
    if card.snoozed_at.is_some() {
        change.snoozed_at = Some(None);
    }
    Ok(())
}

/// v1 `thread.auto-settle` (Orchestrator.ts:12131-12177), the sweep's settle: the change that
/// settles `card` at `settled_at`, decided on the index card alone. Refused when the card is not
/// the one the sweep read (`snapshot` = its epoch and `appliedSeq`, exact where v1's
/// `updatedAt` vs `snapshotAt` could tie, and never matching a thread made again under the same
/// id), when a person set the override (v1 :12140-12149), or when the card is no longer a
/// candidate (archived, pinned, auto-settle off, a request open, a run going or queued, children
/// running, snoozed, a bot's thread: [rules::is_auto_settlement_candidate]). A candidate has
/// nothing to withdraw, so the change is v1's settle transition and nothing else; the caller
/// commits it with a write conditional on `snapshot` (no actor, no fold, no other write first).
pub(crate) fn decide_auto_settle(
    card: &ThreadCard,
    snapshot: &goat2_contracts::ThreadCursor,
    settled_at: i64,
    now_ms: i64,
) -> Result<ThreadChanged, Refusal> {
    let id = &card.id;
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    if card.settled_override.is_some() || crate::store::card_cursor(card) != *snapshot {
        return Err(changed_before_auto_settle(id));
    }
    if !rules::is_auto_settlement_candidate(card, &CardTimes::of(card), now_ms) {
        return Err(refuse(format!(
            "Thread {id} is not a candidate for automatic settlement."
        )));
    }
    let mut plan = Plan::default();
    let mut change = ThreadChanged::default();
    settle(
        card,
        &Fold::default(),
        &ActorFacts::default(),
        Some(&format_ms(settled_at)),
        &format_ms(now_ms),
        &mut plan,
        &mut change,
    )?;
    debug_assert!(plan.cancel_requests.is_empty() && plan.cancel_inputs.is_empty());
    Ok(change)
}

/// v1 `dispatchMessage` (Orchestrator.ts:5211-5258): a message the thread accepts takes it out of
/// Done and, unless it is an automatic wake, out of its snooze. Any explicit settle choice is
/// cleared (`settledOverride` and `settledAt` to null; `unsettledAt` stamped now, or kept when
/// the override was `active`), so the thread is again an auto-settle candidate once it is quiet.
/// `automatic`: v1's `notification` or `delegatedCompletion` wakes, in GOAT 2 a child's result
/// or an engine continuation; those leave a snooze in place (v1 :5235-5238). Written in the same
/// batch as the `input.accepted` line.
pub(crate) fn on_input_accepted(
    card: &ThreadCard,
    automatic: bool,
    now_ms: i64,
) -> Option<ThreadChanged> {
    let mut change = ThreadChanged::default();
    if let Some(over) = &card.settled_override {
        change.settled_override = Some(None);
        if card.settled_at.is_some() {
            change.settled_at = Some(None);
        }
        if *over != SettledOverride::Active {
            change.unsettled_at = Some(Some(format_ms(now_ms)));
        }
    }
    if !automatic && card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
        if card.snoozed_at.is_some() {
            change.snoozed_at = Some(None);
        }
    }
    (change != ThreadChanged::default()).then_some(change)
}

/// v1 `thread.pin` (Orchestrator.ts:3126-3140, goat/PinSettlement.ts): pinning keeps an existing
/// pin's time and key, brings a settled thread back (`settledOverride` active, `settledAt` null,
/// `unsettledAt` now) and ends a snooze. `None` when nothing changes (already pinned, not
/// settled, not snoozed). A snoozed thread also gets `lastSnoozeWakeAt` now (v1 :3138).
pub(crate) fn pin_change(
    card: &ThreadCard,
    order_key: Option<String>,
    now_ms: i64,
) -> Option<ThreadChanged> {
    let mut change = ThreadChanged::default();
    if card.pinned_at.is_none() {
        change.pinned_at = Some(Some(format_ms(now_ms)));
        if let Some(key) = order_key {
            change.pin_order_key = Some(Some(key));
        }
    }
    if card.settled_override == Some(SettledOverride::Settled) {
        change.settled_override = Some(Some(SettledOverride::Active));
        if card.settled_at.is_some() {
            change.settled_at = Some(None);
        }
        change.unsettled_at = Some(Some(format_ms(now_ms)));
    }
    if card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
        // v1 :3138: pinning a snoozed thread wakes it now.
        change.last_snooze_wake_at = Some(Some(format_ms(now_ms)));
    }
    if card.snoozed_at.is_some() {
        change.snoozed_at = Some(None);
    }
    (change != ThreadChanged::default()).then_some(change)
}

/// Whether the sidebar shows the thread as snoozed now (v1 client `effectiveSnoozed`).
pub fn effective_snoozed(card: &ThreadCard, now_ms: i64) -> bool {
    rules::is_snoozed(card, &CardTimes::of(card), now_ms)
}

impl Host {
    /// Run a thread action in the thread's actor and return the card after it.
    pub async fn organize(&self, id: &ThreadId, op: OrganizeOp) -> Result<ThreadCard, Refusal> {
        crate::core::commands::ask(self, id, |tx| Msg::Organize(op, tx)).await
    }

    /// Delete a thread as a person does (v1 `thread.delete`, ThreadDeletion.ts:57-88; PRD
    /// part5/thread-actions.md row 18): its run ends and its engine stops in its actor, then the
    /// store deletes its folder and card row and every card subscriber gets the removal. A
    /// person's delete is never refused for running work (v1 refuses only an agent caller,
    /// McpThreadDeletionPolicy.ts:18-41). Children keep running as threads of their own; a
    /// waiting parent hears that this thread's run ended.
    pub async fn delete_thread(&self, id: &ThreadId) -> Result<(), Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        // The actor that takes the delete is the one retired below (never a newer one).
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor.send(Msg::Delete(reply)).map_err(|_| not_found())?;
        answer.await.unwrap_or_else(|_| {
            Err(Refusal::new(
                crate::api::Reason::Internal,
                "the thread's actor stopped",
            ))
        })?;
        let had_worktree = self
            .inner
            .store
            .card(id)
            .and_then(|c| c.workspace)
            .and_then(|w| w.worktree_path)
            .is_some();
        // The deleted actor still holds the id (and refuses everything) through the store delete,
        // so a concurrent command never spawns a replacement for a card that still exists.
        let (seq, result) = self.delete_published(id);
        self.retire_actor(id, &actor);
        // The host's other state for the thread goes only once its card is gone; after a failed
        // delete the thread is still there, and a fresh actor may already be using it.
        if seq.is_some() || result.is_ok() {
            self.forget_thread(id);
            let terminals = self.inner.terminals.clone();
            let thread_id = id.clone();
            let cleanup = tokio::spawn(async move {
                if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                    tracing::warn!(
                        thread_id = %thread_id,
                        error = %err,
                        "failed to close terminals for deleted thread"
                    );
                }
            });
            self.track(&cleanup);
            if had_worktree
                && crate::worktree::cleanup_run::rules(&self.inner.settings.get())
                    .is_some_and(|r| r.worktree_on_delete)
            {
                self.inner.storage_cleanup.request_sweep();
            }
        }
        match (seq, result) {
            (_, Ok(())) => Ok(()),
            (Some(_), Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread was deleted but not all of it reached the disk: {err}"),
            )),
            // Nothing changed in the store: the thread is still there (its actor already
            // stopped its work and refuses; the next command spawns a fresh one).
            (None, Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread could not be deleted: {err}"),
            )),
        }
    }

    /// One auto-settle pass over the card index with the host's quiet time (what the timer
    /// runs); returns how many threads it settled.
    pub async fn sweep_auto_settle(&self) -> usize {
        timers::sweep(self, self.inner.opts.auto_settle_after).await
    }

    /// One auto-settle pass with an explicit quiet time (tests and tools; the background sweep
    /// uses `HostOptions::auto_settle_after`).
    pub async fn sweep_auto_settle_after(&self, after: std::time::Duration) -> usize {
        timers::sweep(self, Some(after)).await
    }
}
