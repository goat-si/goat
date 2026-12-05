//! The card fold: how each log line changes the card and the contract [Fold].
//!
//! The fold is total: it never fails, so any valid log can be replayed. The store validates events
//! before it appends them (see `Store::append`).

use crate::contract::*;

/// Request id of a run's resend request: an unknown run, an unknown or pending steer, or a run
/// the engine could not start.
pub fn resend_request_id(run: &RunId) -> RequestId {
    RequestId::new(format!("resend:{}", run.as_str()))
}

/// A line's `at` as an IsoDateTime, copied exactly. `LogLine.at` is unchecked, so a malformed
/// legacy value gives None (unknown) instead of an invalid IsoDateTime.
fn iso(at: &str) -> Option<goat2_contracts::IsoDateTime> {
    goat2_contracts::serde_util::is_rfc3339(at).then(|| goat2_contracts::IsoDateTime(at.to_owned()))
}

// A compact control has no prompt payload. Unknown drivers cannot prove that a slash token
// was ordinary text, so retain unknown rather than claiming a conversation.
fn ordinary_input(card: &ThreadCard, text: &str, structured: bool) -> Option<bool> {
    if structured {
        return Some(true);
    }
    if text.trim().is_empty() {
        return Some(false);
    }
    let codex_token = |value: &str| {
        value
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/compact"))
            && value
                .get(8..)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\n', '\t', '\r']))
    };
    let pi_token = |value: &str| {
        value
            .trim()
            .strip_prefix("/compact")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    };
    match card.engine_ref.as_ref().map(|r| &r.driver) {
        Some(EngineDriver::Codex) => Some(!codex_token(text)),
        Some(EngineDriver::Pi | EngineDriver::Omo) => Some(!pi_token(text)),
        _ if codex_token(text) || pi_token(text) => None,
        _ => Some(true),
    }
}

fn note_delivery(card: &mut ThreadCard, input: Option<&QueuedInput>, delivered_as: &DeliveredAs) {
    if card.has_delivered_conversation == Some(true) {
        return;
    }
    let ordinary = input.and_then(|input| {
        ordinary_input(
            card,
            &input.text,
            !input.attachments.is_empty() || !input.context_records.is_empty(),
        )
    });
    match ordinary {
        Some(true) if *delivered_as == DeliveredAs::Turn => {
            card.has_delivered_conversation = Some(true)
        }
        Some(false) => {}
        _ => card.has_delivered_conversation = None,
    }
}

/// Card and fold right after `thread.created` (seq 1).
pub fn initial(
    id: &ThreadId,
    created: &ThreadCreated,
    epoch: &Epoch,
    seq: u64,
    at: &str,
) -> (ThreadCard, Fold) {
    let mut card = ThreadCard {
        has_delivered_conversation: if created.forked_from.is_some() || created.engine_ref.is_some()
        {
            None
        } else {
            Some(false)
        },
        goal: None,
        interaction_mode: Default::default(),
        title_regeneration: None,
        last_title_regeneration: None,
        machine: None,
        fenced: None,
        provider_wait: None,
        limit_recovery: None,
        start_hold: None,
        run_stop: None,
        repository_key: None,
        handoff_pending: None,
        id: id.clone(),
        kind: created.kind.clone(),
        title: clamp_chars(&created.title, CARD_TITLE_MAX_CHARS),
        project_id: created.project_id.clone(),
        bot_id: created.bot_id.clone(),
        parent: created.parent.clone(),
        launched_by: created.launched_by.clone(),
        bot_work_kind: created.bot_work_kind.clone(),
        side_chat_of: created.side_chat_of.clone(),
        engine: created.engine.clone(),
        effective_cwd: None,
        engine_ref: created.engine_ref.clone(),
        status: ThreadStatus::Idle,
        needs_you: None,
        active_run_id: None,
        active_run_started_at: None,
        // C5-34: the thread.created line's own `at`, set once (absent if it is not a timestamp).
        created_at: iso(at),
        latest_user_message_at: None,
        latest_answer_excerpt: String::new(),
        children: ChildCounts::default(),
        follow_up_mode: created.follow_up_mode.clone(),
        archived_at: None,
        pinned_at: None,
        pin_order_key: None,
        workspace: created.workspace.clone(),
        snoozed_until: None,
        snoozed_at: None,
        settled_at: None,
        unsettled_at: None,
        settled_override: None,
        auto_settle_disabled_at: None,
        forked_from: created.forked_from.clone(),
        title_source: None,
        needs_you_at: None,
        last_activity_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        last_snooze_wake_at: None,
        updated_at: at.to_owned(),
        epoch: epoch.clone(),
        applied_seq: seq,
        card_seq: 0,
        open_asks: 0,
        unread: false,
        woke_at: None,
        context_usage: None,
        open_resends: None,
        pull_requests: None,
        background_wake: false,
    };
    // Native agent history is tracked from the thread's first line.
    let fold = Fold {
        native_agents_from: Some(seq),
        ..Fold::default()
    };
    refresh_counts(&mut card, &fold);
    (card, fold)
}

/// Native agents a fold keeps (lane C C5-8: the newest 256 by lastSeq).
pub const NATIVE_AGENTS_MAX: usize = 256;
const NATIVE_TEXT_MAX_CHARS: usize = 200;

/// The summary's driver: the body's driver slug when it names a driver on its own, else the
/// thread's own engine driver when the slug is that driver's kind (an ACP registry agent writes
/// `acpRegistry`; its agent id is on the thread's engine ref).
fn native_driver(card: &ThreadCard, slug: &str) -> Option<EngineDriver> {
    serde_json::from_value::<EngineDriver>(serde_json::Value::String(slug.to_owned()))
        .ok()
        .or_else(|| {
            card.engine_ref
                .as_ref()
                .map(|r| &r.driver)
                .filter(|d| d.driver_kind() == slug)
                .cloned()
        })
}

fn native_text(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty())
        .map(|s| clamp_chars(s, NATIVE_TEXT_MAX_CHARS))
}

/// Note a native subagent item (C5-8 store contract): one entry per (driver, subagentId), updated
/// by every `item.completed` for it (late items too), first seq/at fixed, the newest
/// [NATIVE_AGENTS_MAX] by lastSeq kept and evictions counted. An item the contract cannot hold
/// (no driver, an empty or overlong id, a line time that is not RFC 3339) is left out. The body
/// names no model, so `model` stays absent.
fn note_native_agent(card: &ThreadCard, fold: &mut Fold, line: &LogLine, e: &ItemCompleted) {
    let TurnItemBody::Subagent {
        subagent_id,
        driver,
        child_thread_id,
        prompt,
        ..
    } = &e.item.body
    else {
        return;
    };
    if subagent_id.is_empty()
        || subagent_id.encode_utf16().count() > 256
        || !goat2_contracts::serde_util::is_rfc3339(&line.at)
    {
        return;
    }
    let Some(driver) = native_driver(card, driver) else {
        return;
    };
    let title = native_text(e.item.title.as_deref());
    let task = native_text(Some(prompt));
    // C5-10: the item that last updated the entry, and the one that created it. An id the contract
    // cannot carry (empty, over 256 UTF-16 units) is left out rather than breaking card.json.
    let item_id = Some(&e.item.id)
        .filter(|id| !id.as_str().is_empty() && id.as_str().encode_utf16().count() <= 256)
        .cloned();
    if let Some(entry) = fold
        .native_agents
        .iter_mut()
        .find(|a| a.driver == driver && &a.subagent_id == subagent_id)
    {
        entry.run_id = e.run_id.clone();
        entry.status = e.item.status.clone();
        entry.title = title;
        entry.task = task;
        entry.child_thread_id = child_thread_id.clone();
        entry.last_seq = line.seq;
        entry.last_at = line.at.clone();
        entry.item_id = item_id;
        entry.item_ordinal = Some(e.item.ordinal);
        return;
    }
    fold.native_agents.push(NativeAgentSummary {
        driver,
        subagent_id: subagent_id.clone(),
        run_id: e.run_id.clone(),
        status: e.item.status.clone(),
        title,
        task,
        model: None,
        item_id: item_id.clone(),
        first_item_id: item_id,
        item_ordinal: Some(e.item.ordinal),
        child_thread_id: child_thread_id.clone(),
        first_seq: line.seq,
        last_seq: line.seq,
        first_at: line.at.clone(),
        last_at: line.at.clone(),
    });
    while fold.native_agents.len() > NATIVE_AGENTS_MAX {
        let oldest = fold
            .native_agents
            .iter()
            .enumerate()
            .min_by_key(|(_, a)| a.last_seq)
            .map(|(i, _)| i)
            .unwrap_or(0);
        fold.native_agents.remove(oldest);
        fold.native_agents_truncated = fold.native_agents_truncated.saturating_add(1);
    }
}

fn take_queued(fold: &mut Fold, id: &InputId) -> Option<QueuedInput> {
    let pos = fold.queued_inputs.iter().position(|q| &q.input_id == id)?;
    Some(fold.queued_inputs.remove(pos))
}

fn take_pending_steer(fold: &mut Fold, id: &InputId) -> Option<QueuedInput> {
    let pos = fold.pending_steers.iter().position(|q| &q.input_id == id)?;
    Some(fold.pending_steers.remove(pos))
}

/// Index of the hold for `run`, creating it and its `resend` request if needed.
fn ensure_resend(fold: &mut Fold, run: &RunId, at: &str) -> usize {
    let request_id = resend_request_id(run);
    if !fold
        .open_requests
        .iter()
        .any(|r| r.request_id == request_id)
    {
        fold.open_requests.push(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: Some(at.to_owned()),
            request_id: request_id.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Resend,
            summary: clamp_chars(
                &format!("Run {run} may not have reached the engine. Resend or drop it."),
                NEEDS_YOU_SUMMARY_MAX_CHARS,
            ),
            options: None,
            recommended: None,
            context: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        });
    }
    if let Some(i) = fold.held_inputs.iter().position(|h| &h.run_id == run) {
        return i;
    }
    fold.held_inputs.push(HeldInputs {
        request_id,
        run_id: run.clone(),
        inputs: Vec::new(),
    });
    fold.held_inputs.len() - 1
}

fn timestamp(value: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()
}

fn record_activity(card: &mut ThreadCard, at: &str) {
    if timestamp(at).is_some_and(|new| {
        card.last_activity_at
            .as_deref()
            .and_then(timestamp)
            .is_none_or(|old| new > old)
    }) {
        card.last_activity_at = Some(at.to_owned());
    }
}

fn is_active(fold: &Fold, run: &RunId) -> bool {
    fold.active_run_id.as_ref() == Some(run)
}

/// Apply one line. `thread.created` after seq 1 and `checkpoint` lines change nothing but
/// `appliedSeq` / `updatedAt`: the store never restores its own state from a checkpoint.
pub fn apply(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine) {
    if line.v >= goat2_contracts::limits::ENHANCED_RECOVERY_LINE_VERSION {
        fold.enhanced_recovery_seen = true;
    }
    // A fold from an older build tracked no native agents: tracking starts at the first line this
    // fold applies (C5-8; the UI shows the history as partial while this is above 1).
    if fold.native_agents_from.is_none() {
        fold.native_agents_from = Some(line.seq);
    }
    apply_event(card, fold, line);
    // Every input.delivered ends a start admission, whatever the outcome: a declined delivery
    // puts the input back in the queue, waiting (lane C contract rule).
    if let LogEvent::InputDelivered(e) = &line.event {
        fold.starting_input_ids.retain(|id| id != &e.input_id);
    }
    // An input admitted to start stays in startingInputIds only while it is queued and not yet
    // carried by a run (run.started, a steer, a delivery, a cancel or a hold all end it).
    if !fold.starting_input_ids.is_empty() {
        let (queued, active) = (&fold.queued_inputs, &fold.active_run_input_ids);
        fold.starting_input_ids
            .retain(|id| queued.iter().any(|q| &q.input_id == id) && !active.contains(id));
    }
}

fn apply_event(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine) {
    match &line.event {
        LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_) => {}
        LogEvent::GoalUpdated(e) => card.goal = e.goal.clone(),
        LogEvent::LimitRecoveryUpdated(e) => {
            let identity_matches = fold
                .latest_recovery_run
                .as_ref()
                .is_some_and(|r| r.run_id == e.run_id && r.generation == e.generation);
            let previous = fold.latest_recovery_request_id.as_ref();
            let replacement_matches = e.recovery.as_ref().is_none_or(|r| {
                r.run_id == e.run_id && r.generation == e.generation && r.request_id == e.request_id
            });
            if identity_matches && previous == e.previous_request_id.as_ref() && replacement_matches
            {
                card.limit_recovery = e.recovery.clone();
                fold.latest_recovery_request_id = Some(e.request_id.clone());
                if let Some(change) = &e.snooze_change {
                    if let Some(value) = &change.snoozed_until {
                        card.snoozed_until = value.clone();
                    }
                    if let Some(value) = &change.snoozed_at {
                        card.snoozed_at = value.clone();
                    }
                    if let Some(value) = &change.last_snooze_wake_at {
                        card.last_snooze_wake_at = value.clone();
                    }
                }
            }
        }
        // G16 (C5-24): the engine follows the move, the old native session never resumes (the
        // next run.started records the new engine ref), and the move waits in pendingHandoff
        // until the handoff item with its id settles. Consecutive moves before a turn runs
        // (A -> B -> C or A -> B -> A) supersede the pending handoff id while preserving the
        // original source provider/model from A. A failed handoff does not undo the move.
        LogEvent::ProviderSwitched(e) => {
            let origin = fold.pending_handoff.take();
            card.engine.provider_instance_id = e.provider_instance_id.clone();
            card.engine.model_selection = e.model_selection.clone();
            card.engine_ref = None;
            let (from_provider_instance_id, from_model_selection) = match origin {
                Some(prev) => (prev.from_provider_instance_id, prev.from_model_selection),
                None => (
                    e.from_provider_instance_id.clone(),
                    e.from_model_selection.clone(),
                ),
            };
            fold.pending_handoff = Some(PendingHandoff {
                context_handoff_id: e.context_handoff_id.clone(),
                from_provider_instance_id,
                from_model_selection,
                to_provider_instance_id: e.provider_instance_id.clone(),
                strategy: e.strategy.clone(),
                at: line.at.clone(),
            });
        }
        // The steer send boundary: the input leaves the queue and waits in pendingSteers until
        // input.delivered {as: steer} settles it or its run ends (then it is held for resend).
        LogEvent::InputSteering(e) => {
            if let Some(input) = take_queued(fold, &e.input_id) {
                fold.pending_steers.push(input);
            }
        }
        LogEvent::ThreadChanged(e) => {
            if let Some(registration) = &e.child_registration {
                fold.running_child_registrations
                    .retain(|r| r.child_thread_id != registration.child_thread_id);
                fold.running_child_registrations.push(registration.clone());
            }
            if let Some(report) = &e.report {
                fold.report = report.clone();
            }
            if let Some(pending) = &e.title_regeneration {
                card.title_regeneration = Some(pending.clone());
            }
            if let Some(result) = &e.last_title_regeneration {
                if card
                    .title_regeneration
                    .as_ref()
                    .is_some_and(|p| p.request_id == result.request_id)
                {
                    card.title_regeneration = None;
                }
                card.last_title_regeneration = Some(result.clone());
            }
            if let Some(id) = &e.provider_instance_id {
                card.engine.provider_instance_id = id.clone();
            }
            if let Some(title) = &e.title {
                card.title = clamp_chars(title, CARD_TITLE_MAX_CHARS);
            }
            if let Some(selection) = &e.model_selection {
                card.engine.model_selection = selection.clone();
            }
            if let Some(mode) = &e.runtime_mode {
                card.engine.runtime_mode = mode.clone();
            }
            if let Some(mode) = &e.interaction_mode {
                card.engine.interaction_mode = Some(mode.clone());
            }
            if let Some(mode) = &e.follow_up_mode {
                card.follow_up_mode = mode.clone();
            }
            if let Some(archived_at) = &e.archived_at {
                card.archived_at = archived_at.clone();
            }
            if let Some(value) = &e.pinned_at {
                card.pinned_at = value.clone();
            }
            if let Some(value) = &e.pin_order_key {
                card.pin_order_key = value.clone();
            }
            if let Some(value) = &e.workspace {
                card.workspace = value.clone();
            }
            if let Some(value) = &e.snoozed_until {
                card.snoozed_until = value.clone();
            }
            if let Some(value) = &e.snoozed_at {
                card.snoozed_at = value.clone();
            }
            if let Some(value) = &e.last_snooze_wake_at {
                card.last_snooze_wake_at = value.clone();
            }
            if let Some(value) = &e.settled_at {
                card.settled_at = value.clone();
            }
            if let Some(value) = &e.unsettled_at {
                card.unsettled_at = value.clone();
            }
            if let Some(value) = &e.settled_override {
                card.settled_override = value.clone();
            }
            if let Some(value) = &e.auto_settle_disabled_at {
                card.auto_settle_disabled_at = value.clone();
            }
            if let Some(value) = &e.forked_from {
                card.forked_from = value.clone();
            }
            if let Some(value) = &e.title_source {
                card.title_source = value.clone();
            }
            if let Some(value) = &e.parent {
                card.parent = value.clone();
            }
            if let Some(value) = &e.kind {
                card.kind = value.clone();
            }
        }
        LogEvent::InputAccepted(e) => {
            if let Some(consumed) = &e.limit_recovery_consumed
                && card.limit_recovery.as_ref().is_some_and(|r| {
                    r.run_id == consumed.run_id
                        && r.generation == consumed.generation
                        && Some(&r.request_id) == consumed.previous_request_id.as_ref()
                })
                && fold.latest_recovery_run.as_ref().is_some_and(|r| {
                    r.run_id == consumed.run_id && r.generation == consumed.generation
                })
                && fold.latest_recovery_request_id.as_ref() == consumed.previous_request_id.as_ref()
                && consumed.recovery.is_none()
            {
                card.limit_recovery = None;
                fold.latest_recovery_request_id = Some(consumed.request_id.clone());
            }
            if e.from.is_human() {
                record_activity(card, &line.at);
            }
            fold.counters.inputs += 1;
            let known = fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                || fold.steered_inputs.iter().any(|q| q.input_id == e.input_id)
                || fold.pending_steers.iter().any(|q| q.input_id == e.input_id)
                || fold
                    .held_inputs
                    .iter()
                    .any(|h| h.inputs.iter().any(|q| q.input_id == e.input_id));
            if !known {
                // C5-34: any source (person, child result, system) moves it.
                card.latest_user_message_at = iso(&line.at);
                fold.queued_inputs.push(QueuedInput {
                    // C5-43b: the sender note travels with the queued input (steer, holds, resend,
                    // checkpoints), so one delivered after a restart still names its sender.
                    created_by: e.created_by.clone(),
                    sender_thread_id: e.sender_thread_id.clone(),
                    creation_source: e.creation_source.clone(),
                    input_id: e.input_id.clone(),
                    text: e.text.clone(),
                    mode: e.mode.clone(),
                    source: e.from.clone(),
                    attachments: e.attachments.clone(),
                    context_records: e.context_records.clone(),
                    model_override: e.model_override.clone(),
                });
                if e.starts_run {
                    fold.starting_input_ids.push(e.input_id.clone());
                }
            }
        }
        LogEvent::InputChanged(e) => {
            if e.starts_run == Some(false) {
                fold.starting_input_ids.retain(|id| id != &e.input_id);
            }
            if e.cancelled == Some(true) {
                take_queued(fold, &e.input_id);
            } else if let Some(pos) = fold
                .queued_inputs
                .iter()
                .position(|q| q.input_id == e.input_id)
            {
                if let Some(text) = &e.text {
                    fold.queued_inputs[pos].text = text.clone();
                    // Replacing a queued input's text drops its previous structured context
                    // records so a mention removed during edit never stays active as a binding
                    // hint or prompt block.
                    fold.queued_inputs[pos].context_records.clear();
                    // C5-34: replacing a queued input's text moves it (v1 message.updated).
                    card.latest_user_message_at = iso(&line.at);
                }
                if let Some(mode) = &e.mode {
                    fold.queued_inputs[pos].mode = mode.clone();
                }
                if let Some(to) = e.position {
                    let item = fold.queued_inputs.remove(pos);
                    let to = (to as usize).min(fold.queued_inputs.len());
                    fold.queued_inputs.insert(to, item);
                }
            }
        }
        LogEvent::InputDelivered(e) => match e.outcome {
            DeliveryOutcome::Accepted => {
                let taken = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id).or_else(|| take_queued(fold, &e.input_id))
                } else {
                    take_queued(fold, &e.input_id)
                };
                note_delivery(card, taken.as_ref(), &e.delivered_as);
                // An accepted steer is kept until the next run.started: the engine can still
                // cancel it, and then it comes back as a followup (owner decision 2026-11-29).
                if e.delivered_as == DeliveredAs::Steer
                    && let Some(input) = taken
                {
                    fold.steered_inputs.push(input);
                }
                if e.delivered_as != DeliveredAs::Steer && is_active(fold, &e.run_id) {
                    fold.active_run_reached_engine = true;
                }
            }
            DeliveryOutcome::Declined => {
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                // Declined in its send window: back to the FRONT of the queue with its original
                // mode (the agreed contract: it was the input being delivered, so it goes next). Its
                // old queue position is not kept; with [a, b] and b steered, a declined b gives [b, a].
                let pending = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id)
                } else {
                    None
                };
                if let Some(input) = pending {
                    fold.queued_inputs.insert(0, input);
                }
                // Declined while still queued: it stays queued. Declined after the engine had
                // accepted it (a cancelled steer): back to the END of the queue as a followup,
                // like v1 re-dispatching the same message (Orchestrator.ts:5004-5030).
                if e.delivered_as == DeliveredAs::Steer
                    && !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                    && let Some(pos) = fold
                        .steered_inputs
                        .iter()
                        .position(|q| q.input_id == e.input_id)
                {
                    let mut input = fold.steered_inputs.remove(pos);
                    input.mode = InputMode::Followup;
                    fold.queued_inputs.push(input);
                }
            }
            DeliveryOutcome::Refused => {
                // Fails closed: the input leaves the queue and is never retried.
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                take_queued(fold, &e.input_id);
                if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id);
                }
            }
            DeliveryOutcome::KnownUnknown | DeliveryOutcome::Unknown(_) => {
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                // Only a steer outcome settles a pending steer; a turn (or an unknown 'as', folded
                // as a turn) leaves it in its send window for its own outcome or the run's end.
                let taken = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id)
                        .or_else(|| take_queued(fold, &e.input_id))
                        .or_else(|| {
                            fold.steered_inputs
                                .iter()
                                .position(|q| q.input_id == e.input_id)
                                .map(|i| fold.steered_inputs.remove(i))
                        })
                } else {
                    take_queued(fold, &e.input_id)
                };
                if let Some(input) = taken {
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.push(input);
                }
            }
        },
        LogEvent::RunStarted(e) => {
            record_activity(card, &line.at);
            card.limit_recovery = None;
            fold.latest_recovery_request_id = None;
            fold.latest_recovery_run = Some(RecoveryRunIdentity {
                run_id: e.run_id.clone(),
                generation: e.generation,
            });
            fold.report = None;
            fold.active_run_id = Some(e.run_id.clone());
            // C5-25: the line's own `at`, copied exactly. `LogLine.at` is unchecked, so a
            // malformed legacy value leaves the start unknown instead of an invalid IsoDateTime.
            fold.active_run_started_at = iso(&line.at);
            fold.active_run_input_ids = e.input_ids.clone();
            fold.active_run_reached_engine = false;
            // Steers of earlier runs can no longer come back.
            fold.steered_inputs.clear();
            fold.counters.runs += 1;
            if let Some(engine_ref) = &e.engine_ref {
                card.engine_ref = Some(engine_ref.clone());
            }
        }
        LogEvent::RunAccepted(e) => {
            if is_active(fold, &e.run_id) {
                fold.active_run_reached_engine = true;
                // Older logs can contain run.accepted without the later delivery record. Until
                // that record (or a completed user item) proves the payload, do not call such
                // a history empty.
                if card.has_delivered_conversation == Some(false)
                    && fold
                        .queued_inputs
                        .iter()
                        .filter(|q| fold.active_run_input_ids.contains(&q.input_id))
                        .any(|q| {
                            ordinary_input(
                                card,
                                &q.text,
                                !q.attachments.is_empty() || !q.context_records.is_empty(),
                            ) != Some(false)
                        })
                {
                    card.has_delivered_conversation = None;
                }
            }
        }
        LogEvent::ItemCompleted(e) => {
            fold.counters.items += 1;
            if let TurnItemBody::UserMessage {
                text, attachments, ..
            } = &e.item.body
                && ordinary_input(card, text, !attachments.is_empty()) == Some(true)
            {
                card.has_delivered_conversation = Some(true);
            }
            // The handoff item of the pending move settles it (ready or failed); one with
            // another id only records its own item.
            if let TurnItemBody::Handoff {
                context_handoff_id,
                handoff_status: HandoffStatus::Ready | HandoffStatus::Failed,
                ..
            } = &e.item.body
                && fold
                    .pending_handoff
                    .as_ref()
                    .is_some_and(|p| &p.context_handoff_id == context_handoff_id)
            {
                fold.pending_handoff = None;
            }
            note_native_agent(card, fold, line, e);
            // A late item (its run already finished, e.g. a background subagent) is kept in the
            // log under its origin run but changes neither the restart evidence nor the excerpt,
            // so it cannot replace a newer run's answer.
            if is_active(fold, &e.run_id) {
                fold.active_run_reached_engine = true;
                if let TurnItemBody::AssistantMessage { text, .. } = &e.item.body {
                    card.latest_answer_excerpt = clamp_chars(text, CARD_EXCERPT_MAX_CHARS);
                }
            }
        }
        LogEvent::RequestOpened(e) => {
            // An engine request is evidence the run reached the engine; the host's own resend
            // request (start failure, unknown steer) is not.
            if e.kind != RequestKind::Resend
                && e.run_id.as_ref().is_some_and(|run| is_active(fold, run))
            {
                fold.active_run_reached_engine = true;
            }
            if let Some(existing) = fold
                .open_requests
                .iter_mut()
                .find(|r| r.request_id == e.request_id)
            {
                if e.response_mode == Some(RequestResponseMode::Message)
                    && e.resumed_after_restart == Some(true)
                {
                    let opened_at = existing.opened_at.clone();
                    *existing = e.clone();
                    existing.opened_at = opened_at;
                }
            } else {
                let mut request = e.clone();
                request.opened_at = Some(line.at.clone());
                fold.open_requests.push(request);
            }
        }
        LogEvent::RequestResolved(e) => {
            fold.open_requests.retain(|r| r.request_id != e.request_id);
            if let Some(i) = fold
                .held_inputs
                .iter()
                .position(|h| h.request_id == e.request_id)
            {
                let hold = fold.held_inputs.remove(i);
                if e.outcome == RequestOutcome::Resend {
                    let mut inputs = hold.inputs;
                    inputs.append(&mut fold.queued_inputs);
                    fold.queued_inputs = inputs;
                }
            }
        }
        LogEvent::RunFinished(e) => {
            if is_active(fold, &e.run_id)
                && let Some(recovery) = &e.initial_recovery
            {
                card.limit_recovery = Some(recovery.clone());
                fold.latest_recovery_request_id = Some(recovery.request_id.clone());
                if recovery.snooze
                    && let Some(reset) = &recovery.reset_at
                {
                    card.snoozed_until = Some(reset.0.clone());
                    card.snoozed_at = Some(line.at.clone());
                }
            }
            // The run's native agents that never reported an end end with it (late items for
            // them still update their entry afterwards). A newer build's status is left as is.
            for agent in fold
                .native_agents
                .iter_mut()
                .filter(|a| a.run_id == e.run_id)
            {
                if matches!(
                    agent.status,
                    TurnItemStatus::Idle
                        | TurnItemStatus::Pending
                        | TurnItemStatus::Running
                        | TurnItemStatus::Waiting
                ) {
                    agent.status = TurnItemStatus::Interrupted;
                }
            }
            record_activity(card, &line.at);
            card.latest_run_completed_at = Some(line.at.clone());
            card.latest_run_outcome = Some(match (&e.outcome, &e.stopped_by) {
                (RunOutcome::Interrupted, Some(StoppedBy::Person)) => {
                    LatestRunOutcome::StoppedByPerson
                }
                (RunOutcome::Completed, _) => LatestRunOutcome::Completed,
                (RunOutcome::Failed, _) => LatestRunOutcome::Failed,
                (RunOutcome::Interrupted, _) => LatestRunOutcome::Interrupted,
                (RunOutcome::KnownUnknown | RunOutcome::Unknown(_), _) => {
                    LatestRunOutcome::KnownUnknown
                }
            });
            if is_active(fold, &e.run_id) {
                if let Some(usage) = &e.token_usage {
                    card.context_usage = Some(usage.clone());
                }
                let run_inputs = std::mem::take(&mut fold.active_run_input_ids);
                // The host opens resend:<runId> just before run.finished when the engine could not
                // start the run (start failure or a declined start): nothing reached the engine, so
                // the inputs wait for the person's resend or drop instead of staying queued forever.
                let resend_open = fold
                    .open_requests
                    .iter()
                    .any(|r| r.request_id == resend_request_id(&e.run_id));
                if fold.active_run_reached_engine {
                    for id in &run_inputs {
                        take_queued(fold, id);
                    }
                } else if matches!(e.outcome, RunOutcome::KnownUnknown | RunOutcome::Unknown(_))
                    || resend_open
                {
                    let held: Vec<QueuedInput> = run_inputs
                        .iter()
                        .filter_map(|id| take_queued(fold, id))
                        .collect();
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.extend(held);
                }
                if matches!(e.outcome, RunOutcome::KnownUnknown | RunOutcome::Unknown(_)) {
                    ensure_resend(fold, &e.run_id, &line.at);
                }
                // Steers still in their send window may have reached the engine: held for the
                // person to resend or drop, never delivered again by themselves.
                if !fold.pending_steers.is_empty() {
                    let pending = std::mem::take(&mut fold.pending_steers);
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.extend(pending);
                }
                fold.active_run_id = None;
                fold.active_run_started_at = None;
                fold.active_run_reached_engine = false;
                fold.last_run_outcome = Some(e.outcome.clone());
                if e.outcome != RunOutcome::Failed {
                    fold.latest_recovery_run = None;
                }
            }
        }
        LogEvent::ChildStarted(e) => {
            // The bot's own record of its children (the host reports unreported ones at restart).
            // The card's ChildCounts are derived by the store from the children themselves.
            if !fold.running_child_ids.contains(&e.child_thread_id) {
                fold.running_child_ids.push(e.child_thread_id.clone());
            }
            if !fold
                .running_child_registrations
                .iter()
                .any(|r| r.child_thread_id == e.child_thread_id)
            {
                fold.running_child_registrations.push(ChildRegistration {
                    child_thread_id: e.child_thread_id.clone(),
                    accepted_inputs_before: None,
                });
            }
        }
        LogEvent::ChildReported(e) => {
            fold.running_child_ids.retain(|id| id != &e.child_thread_id);
            fold.running_child_registrations
                .retain(|r| r.child_thread_id != e.child_thread_id);
        }
        LogEvent::UserNotified(e) => {
            card.latest_answer_excerpt = clamp_chars(&e.text, CARD_EXCERPT_MAX_CHARS);
        }
    }
    card.applied_seq = line.seq;
    card.updated_at = line.at.clone();
    refresh_status(card, fold);
}

/// Card status precedence (docs/structure/20_data.md): open request (incl. an unresolved unknown run,
/// kind `resend`) -> needs_you; active run -> running; a failed workspace preparation -> failed
/// (its input waits for Retry, nothing runs; v1 marks that run failed, threadStatus.ts:105);
/// queued inputs -> queued; last run failed -> failed; else idle.
pub fn refresh_status(card: &mut ThreadCard, fold: &Fold) {
    refresh_counts(card, fold);
    if let Some(request) = fold.open_requests.last() {
        card.status = ThreadStatus::NeedsYou;
        card.needs_you = Some(NeedsYou {
            kind: request.kind.clone(),
            summary: clamp_chars(&request.summary, NEEDS_YOU_SUMMARY_MAX_CHARS),
        });
        return;
    }
    card.needs_you = None;
    card.status = if fold.active_run_id.is_some() {
        ThreadStatus::Running
    } else if card
        .workspace
        .as_ref()
        .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
    {
        ThreadStatus::Failed
    } else if !fold.queued_inputs.is_empty() {
        ThreadStatus::Queued
    } else if fold.last_run_outcome == Some(RunOutcome::Failed) {
        ThreadStatus::Failed
    } else {
        ThreadStatus::Idle
    };
}

/// The request counts on the card, derived from the fold: `openAsks` (open requests except the
/// store's own `resend` holds and usage limits, the bot's needs-you strip only, docs/structure/71
/// section 1) and `openResends` (open `resend` holds, absent when 0). Returns true when a count
/// changed, e.g. for a card cached by a build older than a count (step 3h-2 `openResends`).
pub fn refresh_counts(card: &mut ThreadCard, fold: &Fold) -> bool {
    let before = (
        card.open_asks,
        card.open_resends,
        card.needs_you_at.clone(),
        card.active_run_id.clone(),
        card.active_run_started_at.clone(),
        card.handoff_pending.clone(),
        card.effective_cwd.clone(),
    );
    card.effective_cwd = card.resolved_cwd_option();
    // C5-9: the card names the active run (absent when none), from the fold like the counts, so a
    // card cached by an older build is corrected wherever it is loaded.
    card.active_run_id = fold.active_run_id.clone();
    // C5-25: and when it started (absent when unknown, e.g. a run resumed from an older checkpoint).
    card.active_run_started_at = fold.active_run_started_at.clone();
    // G16: the card names a pending provider move so the host finds it from the cards at start.
    card.handoff_pending = fold.pending_handoff.as_ref().map(|p| HandoffPending {
        context_handoff_id: p.context_handoff_id.clone(),
    });
    let counted = fold
        .open_requests
        .iter()
        .filter(|r| r.kind != RequestKind::UsageLimit);
    card.needs_you_at = if counted
        .clone()
        .any(|r| r.opened_at.as_deref().and_then(timestamp).is_none())
    {
        None
    } else {
        counted
            .filter_map(|r| {
                r.opened_at
                    .as_ref()
                    .and_then(|at| timestamp(at).map(|instant| (instant, at)))
            })
            .min_by_key(|(instant, _)| *instant)
            .map(|(_, at)| at.clone())
    };
    card.open_asks = fold
        .open_requests
        .iter()
        .filter(|r| r.kind != RequestKind::Resend && r.kind != RequestKind::UsageLimit)
        .count() as u32;
    let resends = fold
        .open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::Resend)
        .count() as u32;
    card.open_resends = (resends > 0).then_some(resends);
    before
        != (
            card.open_asks,
            card.open_resends,
            card.needs_you_at.clone(),
            card.active_run_id.clone(),
            card.active_run_started_at.clone(),
            card.handoff_pending.clone(),
            card.effective_cwd.clone(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_created() -> ThreadCreated {
        ThreadCreated {
            kind: ThreadKind::User,
            title: "Context fold test".into(),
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
                provider_instance_id: ProviderInstanceId::new("pi-1"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::new("pi-1"),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                interaction_mode: None,
                cwd: "/w".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
        }
    }

    #[test]
    fn goal_update_and_clear_fold_and_round_trip() {
        let (mut card, mut fold) = initial(
            &ThreadId::new("goal"),
            &sample_created(),
            &Epoch::new("ep"),
            1,
            "2026-12-02T00:00:00Z",
        );
        let goal = ProviderGoal {
            objective: "Ship".into(),
            status: ProviderGoalStatus::Active,
            tokens_used: Some(5),
            token_budget: Some(None),
            time_used_seconds: Some(3),
            checks: None,
            last_check: None,
        };
        let line = LogLine::new(
            2,
            "2026-12-02T00:00:01Z",
            LogEvent::GoalUpdated(GoalUpdated {
                goal: Some(goal.clone()),
            }),
        );
        let line: LogLine = serde_json::from_str(&serde_json::to_string(&line).unwrap()).unwrap();
        apply(&mut card, &mut fold, &line);
        let restored: ThreadCard =
            serde_json::from_str(&serde_json::to_string(&card).unwrap()).unwrap();
        assert_eq!(restored.goal, Some(goal));
        let clear = LogLine::new(
            3,
            "2026-12-02T00:00:02Z",
            LogEvent::GoalUpdated(GoalUpdated { goal: None }),
        );
        apply(&mut card, &mut fold, &clear);
        assert_eq!(card.goal, None);
    }

    #[test]
    fn input_accepted_context_records_fold_into_queued_input_and_round_trip() {
        let tid = ThreadId::new("t-ctx");
        let epoch = Epoch::new("ep-1");
        let created = sample_created();
        let (mut card, mut fold) = initial(&tid, &created, &epoch, 1, "2026-12-02T00:00:00Z");

        let records = vec![
            ComposerContextRecord::Tab {
                mention_id: "tab_1".into(),
                tab_id: "t-9".into(),
                title: Some("Specs".into()),
                url: Some("https://example.com/specs".into()),
                environment_id: Some("env-local".into()),
                browser_instance_id: None,
            },
            ComposerContextRecord::Window {
                mention_id: "win_1".into(),
                app_bundle_id: "com.apple.Terminal".into(),
                window_id: "w-3".into(),
                app_name: Some("Terminal".into()),
                window_title: Some("goat2".into()),
            },
        ];

        let line = LogLine::new(
            2,
            "2026-12-02T00:00:01Z",
            LogEvent::InputAccepted(InputAccepted {
                limit_recovery_consumed: None,
                input_id: InputId::new("in-1"),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "Check @tab_1 and @win_1".into(),
                attachments: Vec::new(),
                context_records: records.clone(),
                client_request_id: "cr-1".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
            }),
        );
        apply(&mut card, &mut fold, &line);

        assert_eq!(fold.queued_inputs.len(), 1);
        assert_eq!(fold.queued_inputs[0].context_records, records);

        // Round-trip the Fold through JSON and ensure contextRecords survive intact.
        let fold_json = serde_json::to_value(&fold).unwrap();
        assert_eq!(
            fold_json["queuedInputs"][0]["contextRecords"],
            serde_json::to_value(&records).unwrap()
        );
        let decoded_fold: Fold = serde_json::from_value(fold_json).unwrap();
        assert_eq!(decoded_fold, fold);

        // An input without context_records omits `contextRecords` on the wire.
        let plain_line = LogLine::new(
            3,
            "2026-12-02T00:00:02Z",
            LogEvent::InputAccepted(InputAccepted {
                limit_recovery_consumed: None,
                input_id: InputId::new("in-2"),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "Plain message".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: "cr-2".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
            }),
        );
        apply(&mut card, &mut fold, &plain_line);
        let fold_json = serde_json::to_value(&fold).unwrap();
        assert!(fold_json["queuedInputs"][1].get("contextRecords").is_none());

        // Reordering or changing mode without replacing text preserves context_records.
        let mode_only = LogLine::new(
            4,
            "2026-12-02T00:00:03Z",
            LogEvent::InputChanged(InputChanged {
                input_id: InputId::new("in-1"),
                text: None,
                mode: Some(InputMode::Steer),
                cancelled: None,
                position: None,
                starts_run: None,
            }),
        );
        apply(&mut card, &mut fold, &mode_only);
        assert_eq!(fold.queued_inputs[0].context_records, records);

        // Editing the queued text clears stale context_records so deleted mentions never bind.
        let edited = LogLine::new(
            5,
            "2026-12-02T00:00:04Z",
            LogEvent::InputChanged(InputChanged {
                input_id: InputId::new("in-1"),
                text: Some("Edited without mentions".into()),
                mode: None,
                cancelled: None,
                position: None,
                starts_run: None,
            }),
        );
        apply(&mut card, &mut fold, &edited);
        assert!(fold.queued_inputs[0].context_records.is_empty());
    }

    #[test]
    fn preparing_worktree_card_omits_effective_cwd_until_ready_while_local_keeps_root() {
        let epoch = Epoch::new("ep-wt");
        // 1. Local (root) thread advertises workspace.root as effective_cwd.
        let mut local_created = sample_created();
        local_created.engine.cwd = "/repo/main".into();
        local_created.workspace = Some(ThreadWorkspace {
            mode: ThreadEnvMode::Local,
            root: "/repo/main".into(),
            worktree_path: None,
            branch: Some("main".into()),
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        let (local_card, _) = initial(
            &ThreadId::new("t-local"),
            &local_created,
            &epoch,
            1,
            "2026-12-03T05:00:00Z",
        );
        assert_eq!(local_card.effective_cwd.as_deref(), Some("/repo/main"));

        // 2. Preparing worktree thread (no worktree_path yet) omits effective_cwd (never /repo/main).
        let mut wt_created = sample_created();
        wt_created.engine.cwd = "/repo/main".into();
        wt_created.workspace = Some(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: "/repo/main".into(),
            worktree_path: None,
            branch: None,
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        let (mut wt_card, mut wt_fold) = initial(
            &ThreadId::new("t-wt"),
            &wt_created,
            &epoch,
            1,
            "2026-12-03T05:00:00Z",
        );
        assert_eq!(wt_card.effective_cwd, None);

        // 3. Preparation fails: still omits effective_cwd (never falls back to /repo/main).
        let failed = LogLine::new(
            2,
            "2026-12-03T05:00:01Z",
            LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(ThreadWorkspace {
                    preparation: Some(WorktreePreparation::Failed),
                    ..wt_created.workspace.clone().unwrap()
                })),
                ..Default::default()
            })),
        );
        apply(&mut wt_card, &mut wt_fold, &failed);
        assert_eq!(wt_card.effective_cwd, None);

        // 4. Preparation completes (Ready + worktree_path): effective_cwd becomes the worktree path.
        let ready = LogLine::new(
            3,
            "2026-12-03T05:00:02Z",
            LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(ThreadWorkspace {
                    worktree_path: Some("/worktrees/t-wt".into()),
                    branch: Some("goat/12345678".into()),
                    preparation: Some(WorktreePreparation::Ready),
                    ..wt_created.workspace.unwrap()
                })),
                ..Default::default()
            })),
        );
        apply(&mut wt_card, &mut wt_fold, &ready);
        assert_eq!(wt_card.effective_cwd.as_deref(), Some("/worktrees/t-wt"));
    }
}

#[cfg(test)]
mod restart_durability_tests {
    use super::*;

    #[test]
    fn recovery_survives_card_roundtrip() {
        let (card, _) = fixture();
        let mut value = serde_json::to_value(card).unwrap();
        value["limitRecovery"] = serde_json::json!({
            "runId": "run-old", "resetAt": "2026-12-03T00:00:00Z", "autoResume": true, "snooze": true,
            "requestId": "request-1", "generation": 1
        });
        let card: ThreadCard = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(card).unwrap()["limitRecovery"],
            value["limitRecovery"]
        );
        value["limitRecovery"]["autoResume"] = false.into();
        value["limitRecovery"]["snooze"] = false.into();
        value["limitRecovery"]
            .as_object_mut()
            .unwrap()
            .remove("resetAt");
        let card: ThreadCard = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(card).unwrap()["limitRecovery"],
            value["limitRecovery"]
        );
    }

    fn fixture() -> (ThreadCard, Fold) {
        let value: serde_json::Value = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        (
            serde_json::from_value(value["card"].clone()).unwrap(),
            serde_json::from_value(value["fold"].clone()).unwrap(),
        )
    }

    fn event(card: &mut ThreadCard, fold: &mut Fold, seq: u64, event: LogEvent) {
        apply(
            card,
            fold,
            &LogLine::new(seq, "2026-12-02T00:00:00Z", event),
        );
    }

    #[test]
    fn report_is_checkpointed_and_explicitly_clearable() {
        let (mut card, mut fold) = fixture();
        assert!(fold.report.is_none());
        let report = ThreadReport {
            run_id: RunId::new("r"),
            outcome: ThreadReportOutcome::Blocked,
            summary: "waiting".into(),
        };
        event(
            &mut card,
            &mut fold,
            2,
            LogEvent::ThreadChanged(Box::new(ThreadChanged {
                report: Some(Some(report.clone())),
                ..Default::default()
            })),
        );
        let saved = serde_json::to_string(&fold).unwrap();
        let mut fold: Fold = serde_json::from_str(&saved).unwrap();
        assert_eq!(fold.report, Some(report));
        let clear: ThreadChanged = serde_json::from_str(r#"{"report":null}"#).unwrap();
        event(
            &mut card,
            &mut fold,
            3,
            LogEvent::ThreadChanged(Box::new(clear)),
        );
        assert!(fold.report.is_none());
    }

    #[test]
    fn new_run_clears_previous_report() {
        let (mut card, mut fold) = fixture();
        fold.report = Some(ThreadReport {
            run_id: RunId::new("old"),
            outcome: ThreadReportOutcome::Succeeded,
            summary: "done".into(),
        });
        event(
            &mut card,
            &mut fold,
            2,
            LogEvent::RunStarted(RunStarted {
                run_id: RunId::new("new"),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            }),
        );
        assert!(fold.report.is_none());
    }

    #[test]
    fn message_question_replaces_itself_and_is_superseded() {
        let (mut card, mut fold) = fixture();
        let old: RequestOpened = serde_json::from_str(r#"{"requestId":"q1","runId":"r","itemId":null,"kind":"question","summary":"Question"}"#).unwrap();
        assert_eq!(old.response_mode, None);
        event(
            &mut card,
            &mut fold,
            2,
            LogEvent::RequestOpened(old.clone()),
        );
        let mut resumed = old.clone();
        resumed.response_mode = Some(RequestResponseMode::Message);
        resumed.resumed_after_restart = Some(true);
        event(
            &mut card,
            &mut fold,
            3,
            LogEvent::RequestOpened(resumed.clone()),
        );
        assert_eq!(
            fold.open_requests,
            vec![RequestOpened {
                opened_at: Some("2026-12-02T00:00:00Z".into()),
                ..resumed
            }]
        );
        let mut newer = old;
        newer.request_id = RequestId::new("q2");
        event(
            &mut card,
            &mut fold,
            4,
            LogEvent::RequestResolved(RequestResolved {
                request_id: RequestId::new("q1"),
                outcome: RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
            }),
        );
        event(&mut card, &mut fold, 5, LogEvent::RequestOpened(newer));
        assert_eq!(fold.open_requests.len(), 1);
        assert_eq!(fold.open_requests[0].request_id, RequestId::new("q2"));
    }

    #[test]
    fn uncertain_accepted_and_pending_steers_share_one_hold() {
        let (mut card, mut fold) = fixture();
        let run = RunId::new("r");
        fold.active_run_id = Some(run.clone());
        fold.active_run_reached_engine = true;
        let input = |id: &str| QueuedInput {
            input_id: InputId::new(id),
            text: id.into(),
            mode: InputMode::Steer,
            source: InputSource::User,
            attachments: vec![],
            context_records: vec![],
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
        };
        fold.steered_inputs.push(input("accepted"));
        fold.pending_steers.push(input("pending"));
        event(
            &mut card,
            &mut fold,
            2,
            LogEvent::InputDelivered(InputDelivered {
                input_id: InputId::new("accepted"),
                run_id: run.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome: DeliveryOutcome::KnownUnknown,
            }),
        );
        event(
            &mut card,
            &mut fold,
            3,
            LogEvent::RunFinished(RunFinished {
                initial_recovery: None,
                run_id: run,
                outcome: RunOutcome::Interrupted,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        );
        assert!(fold.queued_inputs.is_empty());
        assert!(fold.steered_inputs.is_empty());
        assert!(fold.pending_steers.is_empty());
        assert_eq!(fold.held_inputs.len(), 1);
        assert_eq!(
            fold.held_inputs[0]
                .inputs
                .iter()
                .map(|i| i.input_id.as_str())
                .collect::<Vec<_>>(),
            vec!["accepted", "pending"]
        );
        assert_eq!(
            fold.open_requests
                .iter()
                .filter(|r| r.kind == RequestKind::Resend)
                .count(),
            1
        );
    }
}
