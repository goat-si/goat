//! Queue selection and mutation policy.

use crate::api::Refusal;
use crate::api::commands::Reason;
use goat2_contracts::{
    Actor, CreationSource, InputId, InputMode, InputSource, QueuedInput, ThreadId,
};

/// Most inputs one run of a person's queued follow-ups carries (the first one included).
pub const COALESCE_MAX_INPUTS: usize = 8;
/// Most text, in bytes, one run of a person's queued follow-ups carries; the first one always goes.
pub const COALESCE_MAX_TEXT_BYTES: usize = 32 * 1024;

fn child(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::Child { .. })
}

/// A person's own message: a human source that no agent wrote, not sent by another thread and
/// not by an MCP client.
pub fn is_person_authored(
    source: &InputSource,
    created_by: Option<&Actor>,
    sender_thread_id: Option<&ThreadId>,
    creation_source: Option<&CreationSource>,
) -> bool {
    source.is_human()
        && !matches!(created_by, Some(Actor::Agent))
        && sender_thread_id.is_none()
        && creation_source != Some(&CreationSource::Mcp)
}

/// [is_person_authored] for a queued input.
pub fn is_person_queued(q: &QueuedInput) -> bool {
    is_person_authored(
        &q.source,
        q.created_by.as_ref(),
        q.sender_thread_id.as_ref(),
        q.creation_source.as_ref(),
    )
}

/// [is_person_queued] and not a usage-limit retry of an earlier run.
pub fn is_person_message(q: &QueuedInput) -> bool {
    is_person_queued(q) && super::usage_limit::retry_origin_run_of_input(&q.input_id).is_none()
}

/// `/goal` or `/compact` as the first word: a control the engine must see as a turn's only input.
fn control_command(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    first.eq_ignore_ascii_case("/goal") || first.eq_ignore_ascii_case("/compact")
}

/// An input that runs on a turn boundary of its own and never shares a run with its neighbours:
/// a persistence resume, a usage-limit retry (it runs with its own run's other retries only), an
/// engine continuation, a one-reply model override, and a `/goal` or `/compact` control, with or
/// without attachments and context records.
pub fn is_control_boundary(q: &QueuedInput, continuations: &[InputId]) -> bool {
    super::persistence::is_resume(&q.input_id)
        || super::usage_limit::retry_origin_run_of_input(&q.input_id).is_some()
        || continuations.contains(&q.input_id)
        || q.model_override.is_some()
        || control_command(&q.text)
}

/// The inputs the next run carries. An interrupt goes first, alone; then every child's report
/// together; then the oldest input alone, the collect run it starts, or a person's follow-up with
/// the same person's plain follow-ups right behind it in the queue ([coalesce]).
///
/// A bot thread (`bot`) answers the person first (PRD bot redesign 4.1 #3, `user >
/// child.reported > routine`): after an interrupt, the person's oldest message (with the collect
/// run it starts among the person's messages) goes before child reports, and child reports go
/// before routines and other system wakes. Each tier keeps its arrival order. Other threads keep
/// the order above.
pub fn take_batch(pending: &[QueuedInput], bot: bool) -> Vec<QueuedInput> {
    if let Some(q) = pending.iter().find(|q| q.mode == InputMode::Interrupt) {
        return vec![q.clone()];
    }
    if bot {
        let people: Vec<_> = pending
            .iter()
            .filter(|q| q.source.is_human() && q.created_by != Some(goat2_contracts::Actor::Agent))
            .cloned()
            .collect();
        if !people.is_empty() {
            return oldest_batch(&people, pending);
        }
    }
    let children: Vec<_> = pending.iter().filter(|q| child(q)).cloned().collect();
    if !children.is_empty() {
        return children;
    }
    oldest_batch(pending, pending)
}

/// The oldest of `candidates` alone, every retry input belonging to the head's failed run, the
/// contiguous collect run it starts, or a person's coalesced follow-ups (adjacent in `queue`).
fn oldest_batch(candidates: &[QueuedInput], queue: &[QueuedInput]) -> Vec<QueuedInput> {
    let Some(head) = candidates.first() else {
        return Vec::new();
    };
    if let Some(origin_run) = super::usage_limit::retry_origin_run_of_input(&head.input_id) {
        return candidates
            .iter()
            .filter(|q| {
                super::usage_limit::retry_origin_run_of_input(&q.input_id) == Some(origin_run)
            })
            .cloned()
            .collect();
    }
    if head.mode == InputMode::Collect {
        candidates
            .iter()
            .take_while(|q| q.mode == InputMode::Collect)
            .cloned()
            .collect()
    } else {
        coalesce(head, queue)
    }
}

/// A person's plain follow-up and the same person's plain follow-ups right behind it in the
/// queue (nothing else between them), up to [COALESCE_MAX_INPUTS] inputs and
/// [COALESCE_MAX_TEXT_BYTES] of text. Each stays its own input: its id, attachments, context
/// records and delivery are untouched. Anything else runs alone.
fn coalesce(head: &QueuedInput, queue: &[QueuedInput]) -> Vec<QueuedInput> {
    let plain_followup = |q: &QueuedInput| {
        q.mode == InputMode::Followup && is_person_message(q) && !is_control_boundary(q, &[])
    };
    let mut batch = vec![head.clone()];
    let Some(at) = queue.iter().position(|q| q.input_id == head.input_id) else {
        return batch;
    };
    if !plain_followup(head) {
        return batch;
    }
    let mut bytes = head.text.len();
    for q in &queue[at + 1..] {
        let same_person = q.source == head.source
            && q.created_by == head.created_by
            && q.sender_thread_id == head.sender_thread_id
            && q.creation_source == head.creation_source;
        if batch.len() >= COALESCE_MAX_INPUTS
            || !same_person
            || !plain_followup(q)
            || bytes + q.text.len() > COALESCE_MAX_TEXT_BYTES
        {
            break;
        }
        bytes += q.text.len();
        batch.push(q.clone());
    }
    batch
}

/// A batch never carries a control boundary ([is_control_boundary]) with other inputs: a
/// boundary at the head runs alone (a retry with its own run's other retries), and otherwise the
/// batch ends before the first boundary, which goes next.
pub fn split_control_boundaries(
    mut batch: Vec<QueuedInput>,
    continuations: &[InputId],
) -> Vec<QueuedInput> {
    let Some(head) = batch.first() else {
        return batch;
    };
    if let Some(origin) = super::usage_limit::retry_origin_run_of_input(&head.input_id) {
        let end = batch
            .iter()
            .position(|q| {
                super::usage_limit::retry_origin_run_of_input(&q.input_id) != Some(origin)
            })
            .unwrap_or(batch.len());
        batch.truncate(end);
        return batch;
    }
    let end = if is_control_boundary(head, continuations) {
        1
    } else {
        batch
            .iter()
            .position(|q| is_control_boundary(q, continuations))
            .unwrap_or(batch.len())
    };
    batch.truncate(end);
    batch
}

/// What the thread tells the selector beyond its queue.
pub struct BatchRules<'a> {
    /// A bot thread answers the person first ([take_batch]).
    pub bot: bool,
    /// Queued inputs the thread starts as engine continuations.
    pub continuations: &'a [InputId],
    /// A usage-limit hold is open: only a person's own message (never a retry, a child's report
    /// or a host wake) may start a run until the hold is resolved.
    pub usage_limit_open: bool,
    /// An archived thread runs only what a person put there ([runs_while_archived]).
    pub archived: bool,
    /// The run whose usage-limit retry a person asked for since this process started.
    pub asked_retry: Option<&'a str>,
}

/// What may start a run on an archived thread (#7240): a person's own message, or the resume or
/// retry they asked for, or their answer to an agent's question. A child's or launched thread's
/// report, a host or board wake, a routine, an engine continuation, an agent's message and a retry
/// the timer queued stay queued until the thread is unarchived.
pub fn runs_while_archived(q: &QueuedInput, asked_retry: Option<&str>) -> bool {
    match super::usage_limit::retry_origin_run_of_input(&q.input_id) {
        Some(run) => asked_retry == Some(run),
        None => {
            is_person_queued(q)
                || super::persistence::is_resume(&q.input_id)
                || (q.source == InputSource::System && q.created_by == Some(Actor::User))
        }
    }
}

/// The one selector for the next run's inputs: begin_run, the permit checks and the start
/// withdrawal all read it, so they always agree.
pub fn next_batch(pending: &[QueuedInput], rules: &BatchRules<'_>) -> Vec<QueuedInput> {
    let open: Vec<_>;
    let pending = if rules.archived {
        open = (pending
            .iter()
            .filter(|q| runs_while_archived(q, rules.asked_retry)))
        .cloned()
        .collect();
        open.as_slice()
    } else {
        pending
    };
    let batch = if rules.usage_limit_open {
        let people: Vec<_> = pending
            .iter()
            .filter(|q| is_person_message(q))
            .cloned()
            .collect();
        match people.iter().find(|q| q.mode == InputMode::Interrupt) {
            Some(interrupt) => vec![interrupt.clone()],
            None => oldest_batch(&people, pending),
        }
    } else {
        take_batch(pending, rules.bot)
    };
    split_control_boundaries(batch, rules.continuations)
}

/// Who may undo a person's Stop hold with a new input.
pub struct HoldRelease<'a> {
    pub source: &'a InputSource,
    pub created_by: Option<&'a Actor>,
    /// A host-made input that never undoes a Stop (a pull request watch update, a child's result).
    pub automatic: bool,
    /// The engine asked to continue its own turn.
    pub continuation: bool,
    pub merge_back: bool,
    /// The input answers an open request (it is admitted with that request's resolution).
    pub answers_request: bool,
}

/// A person's input, or an agent's explicit send (a parent's or launcher's `thread.send`, an
/// approved escalation, a child's continue; others are refused before this), releases a Stop
/// hold. Host wakes (a background process or wait finishing, a wait match, a decision routed to
/// the parent, a routine), child results, continuations and answers never do.
pub fn releases_stop_hold(release: HoldRelease<'_>) -> bool {
    !release.automatic
        && !release.continuation
        && !release.merge_back
        && !release.answers_request
        && (release.source.is_human()
            || (matches!(release.source, InputSource::System)
                && matches!(release.created_by, Some(Actor::Agent))))
}

/// A pull request watch update that waits for the end of a turn a person started instead of
/// steering into it: routine progress (new comments, passing checks). Failed checks and the end of
/// a watch (`pr-watch:terminal:`) still steer at once.
pub fn watch_update_waits_for_turn_end(
    client_request_id: &str,
    text: &str,
    person_turn: bool,
) -> bool {
    person_turn
        && client_request_id.starts_with("pr-watch:progress:")
        && !text
            .lines()
            .any(|line| line.trim_start().starts_with("- Checks failed"))
}

pub fn editable(q: &QueuedInput, text: Option<&str>) -> Result<(), Refusal> {
    if child(q) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "child-completion wakes cannot be edited or cancelled",
        ));
    }
    if text.is_some() && super::persistence::is_resume(&q.input_id) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "Cancel the resume to send a different message.",
        ));
    }
    if text.is_some_and(|text| text.trim().is_empty()) {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            "queued input text cannot be blank",
        ));
    }
    Ok(())
}

/// Simulate the fold's ordered position changes, including unnamed starting inputs.
pub fn reorder(pending: &[QueuedInput], moved: &[InputId]) -> Result<(), Refusal> {
    let mut result: Vec<_> = pending.iter().collect();
    for (position, id) in moved.iter().enumerate() {
        let Some(index) = result.iter().position(|q| q.input_id == *id) else {
            return Err(Refusal::new(
                Reason::NotQueued,
                "the input is no longer queued",
            ));
        };
        let item = result.remove(index);
        result.insert(position.min(result.len()), item);
    }
    let before: Vec<_> = pending
        .iter()
        .enumerate()
        .filter(|(_, q)| child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    let after: Vec<_> = result
        .iter()
        .enumerate()
        .filter(|(_, q)| child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    if before != after {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "child-completion wakes cannot be moved or reordered",
        ));
    }
    // Ordinary inputs cannot cross a child-completion wake in either direction (including
    // swaps across a child that leave the child's numeric index unchanged).
    for (ci, c) in pending.iter().enumerate() {
        if !child(c) {
            continue;
        }
        let Some(new_ci) = result.iter().position(|q| q.input_id == c.input_id) else {
            continue;
        };
        for (oi, o) in pending.iter().enumerate() {
            if child(o) {
                continue;
            }
            if let Some(new_oi) = result.iter().position(|q| q.input_id == o.input_id)
                && (oi < ci) != (new_oi < new_ci)
            {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "child-completion wakes cannot be moved or reordered",
                ));
            }
        }
    }
    Ok(())
}

pub struct PromoteState {
    pub continuation: bool,
    pub running: bool,
    pub stopping: bool,
    pub resend_blocked: bool,
    pub steerable: bool,
    pub turn_ready: bool,
}

pub fn promote(q: Option<&QueuedInput>, state: PromoteState) -> Result<(), Refusal> {
    let q = q.ok_or_else(|| Refusal::new(Reason::NotQueued, "the input is no longer queued"))?;
    let reason = if state.continuation || super::persistence::is_resume(&q.input_id) {
        Some("an engine continuation cannot be steered")
    } else if child(q) {
        Some("a child-completion wake cannot be steered")
    } else if !state.running {
        Some("no active run to steer into")
    } else if state.stopping {
        Some("the active run is stopping; the message stays queued")
    } else if state.resend_blocked {
        Some("a resend decision is pending; the message stays queued")
    } else if !state.steerable {
        Some("the active engine session cannot be steered")
    } else if !state.turn_ready {
        Some("the running turn is still starting; the message stays queued")
    } else {
        None
    };
    match reason {
        Some(message) => Err(Refusal::new(Reason::SteerRefused, message)),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "queue_policy_tests.rs"]
mod tests;
