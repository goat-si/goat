//! Bots on the host (PRD part2/bot.md): the bot registry and main bot, a bot's default model
//! resolved against the live provider catalog, bot notes (bot.md 6), the session brief and its
//! rotation, receipt guards for a person's messages (bot-reply.md), and the bot commands from the
//! UI. The core calls in through single-call hooks (boundary agreed with lane E).

pub mod alerts;
pub mod asks;
pub mod attention;
pub mod brief;
pub mod commands;
pub mod decisions;
pub mod expiry;
pub mod guards;
pub mod mcp;
pub mod models;
pub mod notes;
pub mod registry;
pub mod routing;

use std::sync::Mutex;

use goat2_contracts::{
    BotProfile, EngineRef, InputId, InputMode, InputSource, RunId, ThreadCard, ThreadId, ThreadKind,
};

use crate::core::Host;
use crate::engine::EngineInput;

/// Bot state the host keeps in memory.
#[derive(Debug)]
pub struct BotState {
    pub(crate) briefed: Mutex<brief::Briefed>,
    pub(crate) guards: Mutex<guards::Guards>,
    pub(crate) routes: Mutex<routing::Routes>,
    pub(crate) attention: Mutex<attention::Attention>,
    pub(crate) alerts: Mutex<alerts::Alerts>,
    /// Newest attention event sequence ([alerts::watch]).
    pub(crate) alerts_seq: tokio::sync::watch::Sender<u64>,
    /// Bumped when routing changes what the inbox shows ([decisions::watch]).
    pub(crate) inbox_gen: tokio::sync::watch::Sender<u64>,
    /// Run items for the session-first receipt task ([guards::start]); None until host start.
    pub(crate) seen: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<guards::Seen>>>>,
    /// Batches sent on `seen` ([guards::seen_batches]).
    pub(crate) seen_batches: std::sync::atomic::AtomicU64,
}

impl Default for BotState {
    fn default() -> Self {
        Self {
            briefed: Mutex::default(),
            guards: Mutex::default(),
            routes: Mutex::default(),
            attention: Mutex::default(),
            alerts: Mutex::default(),
            alerts_seq: tokio::sync::watch::channel(0).0,
            inbox_gen: tokio::sync::watch::channel(0).0,
            seen: Mutex::default(),
            seen_batches: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// Hook (host shutdown): queued attention events and read marks reach the disk.
pub(crate) fn shutdown(host: &Host) {
    alerts::settle_for_shutdown(host);
    alerts::flush(host);
    if let Err(err) = attention::flush(host) {
        tracing::warn!(%err, "ui-state.json not written at shutdown");
    }
}

/// Hook (host start): background work of the bot module.
pub(crate) fn start(host: &Host) {
    alerts::preload(host);
    attention::start(host);
    expiry::start(host);
    models::start(host);
    routing::reconcile(host);
    guards::start(host);
}

/// Whether the bot thread's engine can steer a message into a running turn (v1 capability flag
/// supportsActiveSteering of its provider's driver; Codex: true, `CodexCapabilities.ts`). A
/// provider that cannot start queues the message (followup).
pub(crate) fn engine_steers(host: &Host, card: &ThreadCard) -> bool {
    host.inner
        .providers
        .factory_for_start(card.engine.provider_instance_id.as_str())
        .is_ok_and(|(factory, _, _)| factory.capabilities().turns.supports_active_steering)
}

/// Hook (accept): the mode of a person's message to a bot. GOAT 2 decision (owner 2026-11-28):
/// v1 queues a message behind the bot's running turn; GOAT 2 steers it into the turn when the
/// engine can, so the bot sees it at once, and queues it as a followup only for engines without
/// steering. The bot chat sends followup (the bot thread's mode) or steer; an explicit interrupt
/// or collect is kept.
pub(crate) fn input_mode(
    host: &Host,
    card: &ThreadCard,
    from: &InputSource,
    requested: Option<InputMode>,
) -> Option<InputMode> {
    if card.kind != ThreadKind::Bot || !from.is_human() {
        return requested;
    }
    match requested {
        None | Some(InputMode::Followup | InputMode::Steer) => Some(if engine_steers(host, card) {
            InputMode::Steer
        } else {
            InputMode::Followup
        }),
        other => other,
    }
}

/// Hook (accept, after the input is on disk): a person's message to a bot starts its guard.
pub(crate) fn input_accepted(host: &Host, card: &ThreadCard, input: &InputId, from: &InputSource) {
    if card.kind == ThreadKind::Bot && from.is_human() {
        guards::watch(host, &card.id, input);
    }
}

/// Hook (before a start or a steer goes to the engine, so a goat_send_to_user in the start
/// window counts for them): the person's messages it carries.
pub(crate) fn inputs_bound(host: &Host, run: &RunId, inputs: &[InputId]) {
    guards::bind(host, run, inputs);
}

/// Hook (a steer the engine declined): the input is queued again, its guard goes on.
pub(crate) fn inputs_unbound(host: &Host, run: &RunId, inputs: &[InputId]) {
    guards::unbind(host, run, inputs);
}

/// Hook (a start or steer refused for good, or held behind a resend request): no guard line
/// for these inputs.
pub(crate) fn inputs_dropped(host: &Host, run: &RunId, inputs: &[InputId]) {
    guards::drop_inputs(host, run, inputs);
}

/// Hook (before an engine start or a run on a live session): why the bot's engine session must
/// be replaced first, if it must. The caller stops a live session and starts fresh (no resume).
pub(crate) fn rotation_due(
    host: &Host,
    card: &ThreadCard,
    session_ref: Option<&EngineRef>,
) -> Option<&'static str> {
    if card.kind != ThreadKind::Bot {
        return None;
    }
    let bot = registry::bot_of_thread(host, &card.id)?;
    brief::rotation_reason(host, &bot, session_ref)
}

/// Hook (an engine session started for the thread): whether its first turn must carry the brief.
/// Decided from the durable records of accepted briefs, so a brief whose turn was declined
/// (or whose host restarted before a turn ran) is sent again on the same engine session.
/// A bot thread with a pending provider handoff always briefs its new session.
pub(crate) fn brief_needed(host: &Host, card: &ThreadCard, engine_ref: &EngineRef) -> bool {
    match card.kind {
        ThreadKind::Bot => registry::bot_of_thread(host, &card.id).is_some_and(|bot| {
            card.handoff_pending.is_some()
                || brief::read_record(host, &bot)
                    .and_then(|r| r.engine_ref)
                    .as_ref()
                    != Some(engine_ref)
        }),
        ThreadKind::Worker => card
            .parent
            .as_ref()
            .and_then(|p| registry::bot_of_thread(host, &p.thread_id))
            .is_some_and(|bot| {
                brief::worker_briefed(host, &bot, &card.id).as_ref() != Some(engine_ref)
            }),
        ThreadKind::User | ThreadKind::Unknown(_) => false,
    }
}

/// A brief waiting for the first turn of a new bot or worker session.
#[derive(Debug, Clone)]
pub(crate) struct PendingBrief {
    bot: BotProfile,
    record: Option<brief::SessionRecord>,
    /// A worker's brief: the worker and the engine session that takes it.
    worker: Option<(ThreadId, EngineRef)>,
}

/// Hook (first turn of a new engine session): a bot thread's first message carries the frozen
/// brief, as v1 sends its frozen prefix as the session's first message; a worker a bot started
/// gets v1's worker instruction around its task. Returns what [brief_taken] records once the
/// engine accepted the turn; None = nothing to add.
pub(crate) fn apply_brief(
    host: &Host,
    card: &ThreadCard,
    engine_ref: &EngineRef,
    inputs: &mut [EngineInput],
    raw_query: Option<&str>,
    handoff: Option<&brief::HandoffContext>,
) -> Option<PendingBrief> {
    match card.kind {
        ThreadKind::Bot => {
            let bot = registry::bot_of_thread(host, &card.id)?;
            let ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
            let first = inputs.first_mut()?;
            let query = raw_query.unwrap_or(&first.text);
            let (prefix, mut record, message_range) =
                brief::build_with_handoff_and_range(host, &bot, &first.text, query, &ids, handoff);
            record.engine_ref = Some(engine_ref.clone());
            apply_bot_message_mapping(first, prefix, message_range);
            Some(PendingBrief {
                bot,
                record: Some(record),
                worker: None,
            })
        }
        ThreadKind::Worker => {
            let parent = card.parent.as_ref()?;
            let bot = registry::bot_of_thread(host, &parent.thread_id)?;
            let first = inputs.first_mut()?;
            let (text, task_range) = brief::worker_prefix(host, &bot, &first.text, &card.id);
            first.authored_range = first
                .authored_range
                .take()
                .map(|range| range.start + task_range.start..range.end + task_range.start);
            first.text = text;
            Some(PendingBrief {
                bot,
                record: None,
                worker: Some((card.id.clone(), engine_ref.clone())),
            })
        }
        ThreadKind::User | ThreadKind::Unknown(_) => None,
    }
}

fn apply_bot_message_mapping(
    input: &mut EngineInput,
    formatted: String,
    message_range: std::ops::Range<usize>,
) {
    input.authored_range = input
        .authored_range
        .take()
        .and_then(|range| brief::map_message_range(&input.text, message_range, range));
    input.authored_text = input
        .authored_range
        .as_ref()
        .and_then(|range| formatted.get(range.clone()))
        .map(str::to_owned);
    if input.authored_text.is_none() {
        input.authored_range = None;
    }
    input.text = formatted;
}

/// How a person's message steered into a running bot turn reaches the session (engine text
/// only; the log keeps the person's words).
pub const STEERED_MESSAGE: &str = "[A new message from the person arrived while you were working on the one before. Reply to it now with goat_send_to_user {kind: \"result\"}, then finish the earlier request and send its result too.]";

/// Hook (a person's message steered into a running turn): on a bot thread, say that it arrived
/// mid-turn. GOAT 2 steers where v1 queued (owner decision, PROVENANCE); without this a session
/// that had not written anything yet answered only the newest message and dropped the first
/// (real Codex run of done criterion 4).
pub(crate) fn frame_steer(host: &Host, thread: &ThreadId, inputs: &mut [EngineInput]) {
    if !registry::is_bot_thread(host, thread) {
        return;
    }
    for input in inputs {
        input.prepend_context(&format!("{STEERED_MESSAGE}\n\n"));
    }
}

/// Hook: the engine accepted the briefed turn; later starts resume this session.
/// The record is kept in memory even when its file cannot be written (the live session stays
/// briefed; after a restart a missing file rotates once).
pub(crate) fn brief_taken(host: &Host, pending: PendingBrief) {
    if let Some(record) = &pending.record
        && let Err(err) = brief::write_record(host, &pending.bot, record)
    {
        tracing::warn!(bot = %pending.bot.bot_id, %err, "bot session record not written");
    }
    if let Some((worker, engine_ref)) = &pending.worker
        && let Err(err) = brief::write_worker_record(host, &pending.bot, worker, engine_ref)
    {
        tracing::warn!(bot = %pending.bot.bot_id, %worker, %err, "worker brief record not written");
    }
}

/// Hook (finish_run, under the run fence, after `run.finished`).
pub(crate) fn run_finished(
    host: &Host,
    card_kind: ThreadKind,
    thread: &ThreadId,
    run: &RunId,
    outcome: &goat2_contracts::RunOutcome,
    last_answer: &str,
) {
    if card_kind == ThreadKind::Bot {
        guards::run_finished(host, thread, run, outcome, last_answer);
    }
}

#[cfg(test)]
mod authored_mapping_tests {
    use super::*;

    #[test]
    fn invalid_mapping_preserves_prompt_and_disables_authored_dispatch() {
        let mut input = EngineInput {
            kind: goat2_engine_api::EngineInputKind::Prompt,
            input_id: "test".into(),
            text: "ordinary message".into(),
            authored_text: Some("ordinary message".into()),
            authored_range: Some(0..100),
            source_range: None,
            native_skills: None,
            attachments: vec![],
        };
        apply_bot_message_mapping(&mut input, "brief\nordinary message".into(), 6..22);
        assert_eq!(input.text, "brief\nordinary message");
        assert_eq!(input.verified_authored_range(), Ok(None));
    }
}
