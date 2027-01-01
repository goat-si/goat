//! Bots on the host (PRD part2/bot.md). Host-core keeps the bot policy kernel the actor consults on
//! every turn (`capabilities`, `registry`, `routing`, `escalation`, `asks`, `models`, `model_policy`),
//! the host-wide feed (`attention`, `alerts`, `decisions`, `expiry`), the bot commands from the UI
//! (`commands`, the registry's write path) and the bot tool limits (`tools`). The bot services
//! (briefs, receipt guards, waits, the Pool, the work ledger and watchdog, proposals, bot notes over
//! MCP, bot chat tabs) live in goat2-host-bot (docs/design/adr-host-core-upward-mcp-bot-split.md,
//! Wave B S3); the core calls them through single-call hooks that forward to the installed
//! [runtime::BotRuntime], and the modules that moved keep their `crate::bot::<module>` paths here
//! (`hooks`).

pub mod alerts;
pub mod asks;
pub use goat2_host_ports::bot::async_promise;
pub mod attention;
pub mod capabilities;
pub mod commands;
pub mod decisions;
pub mod escalation;
pub mod expiry;
#[cfg(test)]
mod expiry_tests;
#[cfg(test)]
mod run_origin_tests;
// Pure, host-free: lives in goat2-host-ports (host-core-src-lines), kept at this path.
pub use goat2_host_ports::bot::fast_tier;
mod hooks;
pub use hooks::{
    brief, chat_tabs, guards, mcp, pool, pool_brain, pool_sync, pool_view, proposals, waits,
    watchdog, work_ledger,
};
pub mod model_policy;
pub mod models;
pub use goat2_host_memory::bot::notes;
pub mod registry;
pub mod routing;
pub mod runtime;
pub mod tools;
pub use goat2_host_ports::untrusted;

use std::sync::Mutex;

use goat2_contracts::{
    EngineRef, InputId, InputMode, InputSource, QueuedInput, RunId, ThreadCard, ThreadId,
    ThreadKind,
};

pub use runtime::PendingBrief;

use crate::core::Host;
use crate::engine::EngineInput;

/// The bot kernel's state the host keeps in memory (the bot services keep theirs in the installed
/// [runtime::BotRuntime]).
#[derive(Debug)]
pub struct BotState {
    pub routes: Mutex<routing::Routes>,
    pub attention: Mutex<attention::Attention>,
    pub attention_flush: Mutex<()>,
    pub alerts: Mutex<alerts::Alerts>,
    /// Newest attention event sequence ([alerts::watch]).
    pub alerts_seq: tokio::sync::watch::Sender<u64>,
    /// Wakes the attention settle timer, which parks while no event waits ([alerts::preload]).
    pub alerts_wake: std::sync::Arc<tokio::sync::Notify>,
    /// Bumped when routing changes what the inbox shows ([decisions::watch]).
    pub inbox_gen: tokio::sync::watch::Sender<u64>,
    /// What the log said about open requests ([decisions::inbox]).
    pub asked: goat2_host_mcp::asked_items::AskedItems,
    /// The bot model policy switch, read once when the host is made ([model_policy::SWITCH_ENV]).
    pub model_policy_on: std::sync::atomic::AtomicBool,
    pub expiry: goat2_host_kit::armed_timer::ArmedTimer, // the expiry tick (Perf-R8)
}

impl Default for BotState {
    fn default() -> Self {
        Self {
            routes: Mutex::default(),
            attention: Mutex::default(),
            attention_flush: Mutex::default(),
            alerts: Mutex::default(),
            alerts_seq: tokio::sync::watch::channel(0).0,
            alerts_wake: std::sync::Arc::default(),
            inbox_gen: tokio::sync::watch::channel(0).0,
            asked: Default::default(),
            model_policy_on: std::sync::atomic::AtomicBool::new(false),
            expiry: Default::default(),
        }
    }
}

impl BotState {
    /// The default state with the bot model policy switch as given.
    pub(crate) fn with_model_policy(on: bool) -> Self {
        let state = Self::default();
        state
            .model_policy_on
            .store(on, std::sync::atomic::Ordering::Relaxed);
        state
    }
}

/// Hook (host shutdown): queued attention events and read marks reach the disk.
pub(crate) fn shutdown(host: &Host) {
    host.bot_runtime().shutdown(host)
}

/// Hook (host start): background work of the bot module.
pub(crate) fn start(host: &Host) {
    host.bot_runtime().start(host)
}

/// Whether the bot thread's engine can steer a message into a running turn (v1 capability flag
/// supportsActiveSteering of its provider's driver; Codex: true, `CodexCapabilities.ts`). A
/// provider that cannot start queues the message (followup).
pub fn engine_steers(host: &Host, card: &ThreadCard) -> bool {
    host.inner
        .providers
        .startable(card.engine.provider_instance_id.as_str())
        .is_ok_and(|(factory, _)| factory.capabilities().turns.supports_active_steering)
}

/// Hook (accept): the mode of a person's message to a bot. GOAT 2 decision (owner 2026-11-28):
/// v1 queues a message behind the bot's running turn; GOAT 2 steers it into the turn when the
/// engine can, so the bot sees it at once, and queues it as a followup only for engines without
/// steering. The bot chat sends followup (the bot thread's mode) or steer; an explicit interrupt
/// or collect is kept.
pub fn input_mode(
    steers: bool,
    card: &ThreadCard,
    from: &InputSource,
    requested: Option<InputMode>,
) -> Option<InputMode> {
    if card.kind != ThreadKind::Bot || !from.is_human() {
        return requested;
    }
    match requested {
        None | Some(InputMode::Followup | InputMode::Steer) => Some(if steers {
            InputMode::Steer
        } else {
            InputMode::Followup
        }),
        other => other,
    }
}

/// Hook (accept, after the input is on disk): a person's message to a bot starts its guard, whose
/// wait lines follow the language of the message ([receipt_lang]). seq is where the input stands in the log.
pub(crate) fn input_accepted(
    host: &Host,
    card: &ThreadCard,
    input: &InputId,
    seq: u64,
    from: &InputSource,
    text: &str,
) {
    host.bot_runtime()
        .input_accepted(host, card, input, seq, from, text)
}

/// Hook (the MCP router's brain fence for every non-read tool, and the write fence of a bot run):
/// the Pool's main bot changes anything only while this machine holds the Pool's brain under a
/// fence a quorum confirmed ([pool_brain]). Always allowed with the Pool off or outside a Pool.
pub async fn output_allowed(host: &Host, thread: &ThreadId) -> Result<(), String> {
    check_write_freeze(host, thread)?;
    host.bot_runtime().output_allowed(host, thread).await?;
    check_write_freeze(host, thread)
}

/// Hook (right before a reply of a bot run is written, under the same fence): the brain
/// confirmation [output_allowed] got is still good now (the machine did not pause or sleep).
pub fn output_still_valid(host: &Host, thread: &ThreadId) -> Result<(), String> {
    check_write_freeze(host, thread)?;
    host.bot_runtime().output_still_valid(host, thread)
}

fn check_write_freeze(host: &Host, thread: &ThreadId) -> Result<(), String> {
    if host.is_bot_conversation(thread) && host.bot_runtime().bot_writes_frozen(host) {
        return Err("Hub bot effects are frozen".into());
    }
    Ok(())
}

/// Hook (before a start or a steer goes to the engine, so a goat_send_to_user in the start
/// window counts for them): the person's messages it carries.
pub(crate) fn inputs_bound(host: &Host, run: &RunId, inputs: &[InputId]) {
    host.bot_runtime().inputs_bound(host, run, inputs)
}

/// Hook (a steer the engine declined): the input is queued again, its guard goes on.
pub(crate) fn inputs_unbound(host: &Host, run: &RunId, inputs: &[InputId]) {
    host.bot_runtime().inputs_unbound(host, run, inputs)
}

/// Hook (a start or steer refused for good, or held behind a resend request): no guard line
/// for these inputs.
pub(crate) fn inputs_dropped(host: &Host, run: &RunId, inputs: &[InputId]) {
    host.bot_runtime().inputs_dropped(host, run, inputs)
}

/// Hook (before an engine start or a run on a live session): why the bot's engine session must
/// be replaced first, if it must. The caller stops a live session and starts fresh (no resume).
pub(crate) fn rotation_due(
    host: &Host,
    card: &ThreadCard,
    session_ref: Option<&EngineRef>,
) -> Option<&'static str> {
    host.bot_runtime().rotation_due(host, card, session_ref)
}

/// Hook (an engine session started for the thread): whether its first turn must carry the brief.
/// Decided from the durable records of accepted briefs, so a brief whose turn was declined
/// (or whose host restarted before a turn ran) is sent again on the same engine session.
/// A bot thread with a pending provider handoff always briefs its new session.
pub(crate) fn brief_needed(host: &Host, card: &ThreadCard, engine_ref: &EngineRef) -> bool {
    host.bot_runtime().brief_needed(host, card, engine_ref)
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
    host.bot_runtime()
        .apply_brief(host, card, engine_ref, inputs, raw_query, handoff)
}

/// Keep the bot's configured identity and standard rules without importing personal context.
pub(crate) fn apply_restricted_brief(
    host: &Host,
    card: &ThreadCard,
    engine_ref: &EngineRef,
    inputs: &mut [EngineInput],
) -> Option<PendingBrief> {
    host.bot_runtime()
        .apply_restricted_brief(host, card, engine_ref, inputs)
}

/// How a person's message steered into a running bot turn reaches the session (engine text
/// only; the log keeps the person's words).
/// The earlier request is never dropped: if it still needs more than a few seconds it goes to
/// a worker (unless one already has it), so the bot answers now and stays free for the next.
pub const STEERED_MESSAGE: &str = "[A new message from the person arrived while you were working on the one before. Reply to it now with goat_send_to_user {kind: \"result\"}. Keep the earlier request: never drop or cancel it. If it still needs more than a few seconds and no worker has it yet, hand it to one now with task.create or thread.start (mode async) and end your turn; send its result when the worker reports back. Otherwise finish it and send its result too.]";

/// Hook (a person's message steered into a running turn): on a bot thread, say that it arrived
/// mid-turn. GOAT 2 steers where v1 queued (owner decision, PROVENANCE); without this a session
/// that had not written anything yet answered only the newest message and dropped the first
/// (real Codex run of done criterion 4).
pub fn frame_steer(host: &Host, thread: &ThreadId, inputs: &mut [EngineInput]) {
    if !registry::is_bot_thread(host, thread) {
        return;
    }
    for input in inputs {
        input.prepend_context(&format!("{STEERED_MESSAGE}\n\n"));
    }
}

/// Whether a queued input is the person's own message (local UI or Slack), not an agent's send,
/// a child's report or a routine.
pub fn from_person(q: &QueuedInput) -> bool {
    q.source.is_human() && q.created_by != Some(goat2_contracts::Actor::Agent)
}

/// Hook (a bot run's start, after any brief): a fast-tier message ([fast_tier]) carries the
/// quick-reply hint in its engine text. Only a run that carries one person's message and no
/// brief is looked at (a brief's standing rules already say the same, and its frozen text stays
/// as built). The model and its options are never touched (S5c-C1a).
pub(crate) fn frame_turn(
    host: &Host,
    card: &ThreadCard,
    run: &RunId,
    batch: &[QueuedInput],
    inputs: &mut [EngineInput],
    briefed: bool,
) -> fast_tier::TurnTier {
    host.bot_runtime()
        .frame_turn(host, card, run, batch, inputs, briefed)
}

/// Hook: the engine accepted the briefed turn; later starts resume this session.
/// The record is kept in memory even when its file cannot be written (the live session stays
/// briefed; after a restart a missing file rotates once).
pub(crate) fn brief_taken(host: &Host, pending: PendingBrief) {
    pending.taken(host)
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
    host.bot_runtime()
        .run_finished(host, card_kind, thread, run, outcome, last_answer)
}
