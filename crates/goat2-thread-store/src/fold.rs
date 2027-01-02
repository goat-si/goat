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

const RESEND_REQUEST_PREFIX: &str = "resend:";

/// Request id of a run's resend request: an unknown run, an unknown or pending steer, or a run
/// the engine could not start.
pub fn resend_request_id(run: &RunId) -> RequestId {
    let mut id = String::with_capacity(RESEND_REQUEST_PREFIX.len() + run.as_str().len());
    id.push_str(RESEND_REQUEST_PREFIX);
    id.push_str(run.as_str());
    RequestId::new(id)
}

fn is_resend_request_id(request_id: &RequestId, run: &RunId) -> bool {
    request_id
        .as_str()
        .strip_prefix(RESEND_REQUEST_PREFIX)
        .is_some_and(|rest| rest == run.as_str())
}

fn clamp_chars_slice(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_index, _)) => &s[..byte_index],
        None => s,
    }
}

fn clamp_chars_in_place(s: &mut String, max_chars: usize) {
    if let Some((byte_index, _)) = s.char_indices().nth(max_chars) {
        s.truncate(byte_index);
    }
}

fn assign_str(slot: &mut String, value: &str) {
    if slot != value {
        slot.clear();
        slot.push_str(value);
    }
}

fn assign_opt_str(slot: &mut Option<String>, value: Option<&str>) {
    match (slot.as_mut(), value) {
        (Some(existing), Some(next)) => assign_str(existing, next),
        (None, Some(next)) => *slot = Some(next.to_owned()),
        (Some(_), None) => *slot = None,
        (None, None) => {}
    }
}

fn assign_opt_iso(slot: &mut Option<goat2_contracts::IsoDateTime>, at: &str) {
    if goat2_contracts::serde_util::is_rfc3339(at) {
        match slot {
            Some(existing) => assign_str(&mut existing.0, at),
            None => *slot = Some(goat2_contracts::IsoDateTime(at.to_owned())),
        }
    } else {
        *slot = None;
    }
}

fn assign_some<T: PartialEq + Clone>(slot: &mut Option<T>, value: &T) {
    match slot {
        Some(existing) if *existing == *value => {}
        Some(existing) => existing.clone_from(value),
        None => *slot = Some(value.clone()),
    }
}

fn apply_patch<T: PartialEq + Clone>(slot: &mut T, patch: &Option<T>) {
    if let Some(value) = patch
        && *slot != *value
    {
        slot.clone_from(value);
    }
}

fn apply_some_patch<T: PartialEq + Clone>(slot: &mut Option<T>, patch: &Option<T>) {
    if let Some(value) = patch {
        assign_some(slot, value);
    }
}

trait StringNewtype: Clone {
    fn as_inner(&self) -> &str;
    fn as_inner_mut(&mut self) -> &mut String;
}

macro_rules! impl_string_newtype {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl StringNewtype for $ty {
                fn as_inner(&self) -> &str {
                    &self.0
                }

                fn as_inner_mut(&mut self) -> &mut String {
                    &mut self.0
                }
            }
        )+
    };
}

impl_string_newtype!(RunId, RequestId, ItemId, goat2_contracts::IsoDateTime,);

fn sync_opt_newtype<T: StringNewtype>(slot: &mut Option<T>, next: Option<&T>) -> bool {
    match (slot.as_mut(), next) {
        (Some(existing), Some(next)) => {
            if existing.as_inner() != next.as_inner() {
                assign_str(existing.as_inner_mut(), next.as_inner());
                true
            } else {
                false
            }
        }
        (None, Some(next)) => {
            *slot = Some(next.clone());
            true
        }
        (Some(_), None) => {
            *slot = None;
            true
        }
        (None, None) => false,
    }
}

fn shrink_if_empty<T>(vec: &mut Vec<T>) {
    if vec.is_empty() && vec.capacity() > 0 {
        vec.shrink_to_fit();
    }
}

fn shared_request_id(id: &RequestId) -> Option<&RequestId> {
    (!id.as_str().starts_with(ESCALATION_REQUEST_PREFIX)).then_some(id)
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
        Some(EngineDriver::Pi | EngineDriver::Omo | EngineDriver::Mhc) => Some(!pi_token(text)),
        _ if codex_token(text) || pi_token(text) => None,
        _ => Some(true),
    }
}

fn ordinary_queued_input(card: &ThreadCard, input: &QueuedInput) -> Option<bool> {
    ordinary_input(
        card,
        &input.text,
        !input.attachments.is_empty() || !input.context_records.is_empty(),
    )
}

fn note_delivery(card: &mut ThreadCard, ordinary: Option<bool>, delivered_as: &DeliveredAs) {
    if card.has_delivered_conversation == Some(true) {
        return;
    }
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
    use serde::Deserialize;
    use serde::de::IntoDeserializer;

    let deserializer: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
        slug.into_deserializer();
    EngineDriver::deserialize(deserializer).ok().or_else(|| {
        card.engine_ref
            .as_ref()
            .map(|r| &r.driver)
            .filter(|d| d.driver_kind() == slug)
            .cloned()
    })
}

fn native_text_slice(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
        .map(|s| clamp_chars_slice(s, NATIVE_TEXT_MAX_CHARS))
}

fn oldest_native_agent(agents: &[NativeAgentSummary]) -> Option<(usize, u64)> {
    agents
        .iter()
        .enumerate()
        .min_by_key(|(_, a)| a.last_seq)
        .map(|(i, a)| (i, a.last_seq))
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
    let title = native_text_slice(e.item.title.as_deref());
    let task = native_text_slice(Some(prompt));
    // C5-10: the item that last updated the entry, and the one that created it. An id the contract
    // cannot carry (empty, over 256 UTF-16 units) is left out rather than breaking card.json.
    let item_id = Some(&e.item.id)
        .filter(|id| !id.as_str().is_empty() && id.as_str().encode_utf16().count() <= 256);
    if let Some(entry) = fold
        .native_agents
        .iter_mut()
        .find(|a| a.driver == driver && &a.subagent_id == subagent_id)
    {
        assign_str(&mut entry.run_id.0, e.run_id.as_str());
        if entry.status != e.item.status {
            entry.status.clone_from(&e.item.status);
        }
        assign_opt_str(&mut entry.title, title);
        assign_opt_str(&mut entry.task, task);
        if entry.child_thread_id != *child_thread_id {
            entry.child_thread_id.clone_from(child_thread_id);
        }
        entry.last_seq = line.seq;
        assign_str(&mut entry.last_at, &line.at);
        sync_opt_newtype(&mut entry.item_id, item_id);
        entry.item_ordinal = Some(e.item.ordinal);
        return;
    }
    if fold.native_agents.len() == NATIVE_AGENTS_MAX
        && let Some((oldest_idx, oldest_seq)) = oldest_native_agent(&fold.native_agents)
    {
        if line.seq < oldest_seq {
            fold.native_agents_truncated = fold.native_agents_truncated.saturating_add(1);
            return;
        }
        fold.native_agents.remove(oldest_idx);
        fold.native_agents_truncated = fold.native_agents_truncated.saturating_add(1);
    }
    let first_item_id = item_id.cloned();
    fold.native_agents.push(NativeAgentSummary {
        driver,
        subagent_id: subagent_id.clone(),
        run_id: e.run_id.clone(),
        status: e.item.status.clone(),
        title: title.map(str::to_owned),
        task: task.map(str::to_owned),
        model: None,
        item_id: first_item_id.clone(),
        first_item_id,
        item_ordinal: Some(e.item.ordinal),
        child_thread_id: child_thread_id.clone(),
        first_seq: line.seq,
        last_seq: line.seq,
        first_at: line.at.clone(),
        last_at: line.at.clone(),
    });
    while fold.native_agents.len() > NATIVE_AGENTS_MAX {
        let oldest = oldest_native_agent(&fold.native_agents)
            .map(|(i, _)| i)
            .unwrap_or(0);
        fold.native_agents.remove(oldest);
        fold.native_agents_truncated = fold.native_agents_truncated.saturating_add(1);
    }
}

fn take_input_by_id(list: &mut Vec<QueuedInput>, id: &InputId) -> Option<QueuedInput> {
    let pos = list.iter().position(|q| &q.input_id == id)?;
    let item = list.remove(pos);
    shrink_if_empty(list);
    Some(item)
}

fn resend_summary(run: &RunId) -> String {
    const PREFIX: &str = "Run ";
    const SUFFIX: &str = " may not have reached the engine. Resend or drop it.";
    let mut summary = String::with_capacity(PREFIX.len() + run.as_str().len() + SUFFIX.len());
    summary.push_str(PREFIX);
    summary.push_str(run.as_str());
    summary.push_str(SUFFIX);
    clamp_chars_in_place(&mut summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
    summary
}

fn make_resend_request(request_id: RequestId, run: &RunId, at: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: Some(at.to_owned()),
        request_id,
        run_id: Some(run.clone()),
        item_id: None,
        kind: RequestKind::Resend,
        summary: resend_summary(run),
        options: None,
        recommended: None,
        context: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

/// Index of the hold for `run`, creating it and its `resend` request if needed.
fn ensure_resend(fold: &mut Fold, run: &RunId, at: &str) -> usize {
    let has_request = fold
        .open_requests
        .iter()
        .any(|r| is_resend_request_id(&r.request_id, run));
    if let Some(pos) = fold.held_inputs.iter().position(|h| &h.run_id == run) {
        if !has_request {
            fold.open_requests
                .push(make_resend_request(resend_request_id(run), run, at));
        }
        return pos;
    }
    let request_id = resend_request_id(run);
    if !has_request {
        fold.open_requests
            .push(make_resend_request(request_id.clone(), run, at));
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
        assign_opt_str(&mut card.last_activity_at, Some(at));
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
    if let Some(request) = fold.open_requests.last() {
        card.status = ThreadStatus::NeedsYou;
        let summary = clamp_chars_slice(&request.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let next_req_id = shared_request_id(&request.request_id);
        match card.needs_you.as_mut() {
            Some(existing) => {
                if existing.kind != request.kind {
                    existing.kind.clone_from(&request.kind);
                }
                assign_str(&mut existing.summary, summary);
                sync_opt_newtype(&mut existing.request_id, next_req_id);
            }
            None => {
                card.needs_you = Some(NeedsYou {
                    kind: request.kind.clone(),
                    summary: summary.to_owned(),
                    request_id: next_req_id.cloned(),
                });
            }
        }
        refresh_counts(card, fold);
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
    refresh_counts(card, fold);
}

/// The request counts on the card, derived from the fold: `openAsks` (open requests except the
/// store's own `resend` holds and usage limits, the bot's needs-you strip only, docs/structure/71
/// section 1) and `openResends` (open `resend` holds, absent when 0), and the other card fields the
/// fold decides (`needsYou.requestId` among them). Returns true when one
/// changed, e.g. for a card cached by a build older than a count (step 3h-2 `openResends`).
pub fn refresh_counts(card: &mut ThreadCard, fold: &Fold) -> bool {
    let mut changed = false;

    let resolved = card.resolved_cwd();
    let next_cwd = (!resolved.is_empty()).then_some(resolved);
    if card.effective_cwd.as_deref() != next_cwd {
        let next = next_cwd.map(str::to_owned);
        card.effective_cwd = next;
        changed = true;
    }

    // The card names the request its `needsYou` summarises (the newest open one, as in
    // [refresh_status]), so a request already waiting when the host updates gets its id at load.
    if let Some(needs_you) = card.needs_you.as_mut() {
        let next_req_id = fold
            .open_requests
            .last()
            .and_then(|r| shared_request_id(&r.request_id));
        changed |= sync_opt_newtype(&mut needs_you.request_id, next_req_id);
    }

    // C5-9: the card names the active run (absent when none), from the fold like the counts, so a
    // card cached by an older build is corrected wherever it is loaded.
    changed |= sync_opt_newtype(&mut card.active_run_id, fold.active_run_id.as_ref());
    // C5-25: and when it started (absent when unknown, e.g. a run resumed from an older checkpoint).
    changed |= sync_opt_newtype(
        &mut card.active_run_started_at,
        fold.active_run_started_at.as_ref(),
    );

    // G16: the card names a pending provider move so the host finds it from the cards at start.
    match (card.handoff_pending.as_mut(), fold.pending_handoff.as_ref()) {
        (Some(existing), Some(pending)) => {
            if existing.context_handoff_id.as_str() != pending.context_handoff_id.as_str() {
                assign_str(
                    &mut existing.context_handoff_id.0,
                    pending.context_handoff_id.as_str(),
                );
                changed = true;
            }
        }
        (None, Some(pending)) => {
            card.handoff_pending = Some(HandoffPending {
                context_handoff_id: pending.context_handoff_id.clone(),
            });
            changed = true;
        }
        (Some(_), None) => {
            card.handoff_pending = None;
            changed = true;
        }
        (None, None) => {}
    }

    let mut open_asks = 0u32;
    let mut resends = 0u32;
    let mut earliest_needs_you: Option<(time::OffsetDateTime, &str)> = None;
    let mut missing_opened_at = false;
    for req in &fold.open_requests {
        if req.kind == RequestKind::UsageLimit {
            continue;
        }
        if req.kind == RequestKind::Resend {
            resends += 1;
        } else {
            open_asks += 1;
        }
        if !missing_opened_at {
            match req
                .opened_at
                .as_deref()
                .and_then(|at| timestamp(at).map(|instant| (instant, at)))
            {
                Some((instant, at)) => {
                    if earliest_needs_you.is_none_or(|(min_instant, _)| instant < min_instant) {
                        earliest_needs_you = Some((instant, at));
                    }
                }
                None => {
                    missing_opened_at = true;
                    earliest_needs_you = None;
                }
            }
        }
    }

    let next_needs_you_at = earliest_needs_you.map(|(_, at)| at);
    if card.needs_you_at.as_deref() != next_needs_you_at {
        assign_opt_str(&mut card.needs_you_at, next_needs_you_at);
        changed = true;
    }
    if card.open_asks != open_asks {
        card.open_asks = open_asks;
        changed = true;
    }
    let next_resends = (resends > 0).then_some(resends);
    if card.open_resends != next_resends {
        card.open_resends = next_resends;
        changed = true;
    }
    changed
}
