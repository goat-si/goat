//! The card fold: how each log line changes the card and the contract [Fold].
//!
//! The fold is total: it never fails, so any valid log can be replayed. The store validates events
//! before it appends them (see `Store::append`).

use crate::contract::*;

mod event;
pub mod silence;
pub use event::apply;
pub(crate) use event::is_working_note;
#[cfg(test)]
mod restart_durability_tests;
#[cfg(test)]
mod tests;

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

/// Known non-prompt control slash commands (e.g. `/compact`, `/clear`, `/status`) whose delivery
/// must never consume pending branch carryover or provider handoff context. Custom prompt/skill
/// commands such as `/fix-ui` or `/review` are excluded so they still receive context.
pub(crate) fn is_deferred_control_slash_command(text: &str) -> bool {
    const CONTROL_COMMANDS: &[&str] = &[
        "compact",
        "clear",
        "status",
        "help",
        "model",
        "memory",
        "cost",
        "context",
        "usage",
        "doctor",
        "config",
        "permissions",
        "mcp",
    ];
    let Some(first_line) = text.lines().next() else {
        return false;
    };
    let Some(rest) = first_line.strip_prefix('/') else {
        return false;
    };
    let command = rest.split_whitespace().next().unwrap_or("");
    CONTROL_COMMANDS
        .iter()
        .any(|known| command.eq_ignore_ascii_case(known))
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
        Some(EngineDriver::Pi | EngineDriver::Omo | EngineDriver::Mhc) => Some(!pi_token(text)),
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
        start_hold: None,
        run_stop: None,
        repository_key: None,
        root_commit_sha: None,
        checkout: None,
        handoff_pending: None,
        id: id.clone(),
        kind: created.kind.clone(),
        title: clamp_chars(&created.title, CARD_TITLE_MAX_CHARS),
        project_id: created.project_id.clone(),
        bot_id: created.bot_id.clone(),
        parent: created.parent.clone(),
        launched_by: created.launched_by.clone(),
        organized_parent_thread_id: None,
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
        latest_run_reason: None,
        persistence_paused_run_id: None,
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
        queue_held: false,
        queue_revision: None,
        pre_compaction_recommended: false,
        execution_fence: Default::default(),
        bot_api_origin: None,
        cache_keep_warm: None,
        origin_client: None,
        external_job_id: None,
        can_promote_to_steer: None,
        active_background_processes: None,
    };
    // Native agent history is tracked from the thread's first line.
    let fold = Fold {
        native_agents_from: Some(seq),
        google_workspace_connectors: created.google_workspace_connectors.clone(),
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
            request_id: NeedsYou::shared_request_id(&request.request_id),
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
/// section 1) and `openResends` (open `resend` holds, absent when 0), and the other card fields the
/// fold decides (`needsYou.requestId` among them). Returns true when one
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
        needs_you_request_id(card),
    );
    card.effective_cwd = card.resolved_cwd_option();
    // The card names the request its `needsYou` summarises (the newest open one, as in
    // [refresh_status]), so a request already waiting when the host updates gets its id at load.
    if let Some(needs_you) = card.needs_you.as_mut() {
        needs_you.request_id = fold
            .open_requests
            .last()
            .and_then(|r| NeedsYou::shared_request_id(&r.request_id));
    }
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
            needs_you_request_id(card),
        )
}

fn needs_you_request_id(card: &ThreadCard) -> Option<RequestId> {
    card.needs_you.as_ref().and_then(|n| n.request_id.clone())
}
