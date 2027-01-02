//! The bot services (PRD part2/bot.md), moved up out of goat2-host-core
//! (docs/design/adr-host-core-upward-mcp-bot-split.md, Wave B S3): a bot's default model resolved
//! against the live provider catalog, bot notes (bot.md 6), the session brief and its rotation,
//! receipt guards for a person's messages (bot-reply.md), waits, the Pool, the work ledger and
//! proposals. Host-core calls in through [runtime::BotService]; the kernel modules it
//! keeps are re-exported here at their old paths.

// The bot kernel and the host-wide feed, kept in goat2-host-core.
pub use goat2_host_core::bot::{
    STEERED_MESSAGE, alerts, asks, async_promise, attention, capabilities, commands, decisions,
    engine_steers, escalation, expiry, fast_tier, frame_steer, from_person, input_mode,
    model_policy, models, notes, registry, routing, tools, untrusted,
};

pub mod approval_rules;
pub mod auto_hub;
/// One board frame to a Pen 2 peer (`board/1`); `board.*` on a remote-owned board uses it too.
pub use auto_hub::board_wake::board_peer_rpc;
pub mod board_collab;
pub mod brief;
pub mod cache_keepwarm;
pub mod cache_lifecycle;
#[cfg(test)]
mod capabilities_moved_tests;
pub mod chat_tabs;
#[cfg(test)]
mod core_tests;
pub mod fast_route;
pub mod guards;
pub mod mcp;
pub mod pool;
pub mod pool_backpressure;
pub mod pool_brain;
pub mod pool_sync;
pub mod pool_view;
pub mod proactive;
pub mod proposals;
pub mod receipt_lang;
mod report_boundary;
pub mod routine_thread;
pub mod runtime;
#[cfg(test)]
mod runtime_mode_tests;
pub mod silent_recap;
pub(crate) mod waits;
pub mod waits_ssrf;
pub mod watchdog;
pub mod work_ledger;

use std::sync::Mutex;

use goat2_contracts::{
    BotProfile, EngineRef, InputId, InputSource, LogEvent, QueuedInput, RunId, ThreadCard,
    ThreadId, ThreadKind,
};

use crate::core::Host;
use crate::engine::EngineInput;

/// Bot state the host keeps in memory.
#[derive(Debug)]
pub struct BotState {
    pub(crate) waits: Mutex<waits::WaitsState>,
    pub(crate) waits_tick: tokio::sync::Mutex<()>,
    pub(crate) waits_fs: std::sync::Arc<tokio::sync::Semaphore>,
    /// Wakes the waits poller, which parks while no wait and no wake delivery is pending
    /// ([waits::start], P4-B 0 Hz idle).
    pub(crate) waits_wake: std::sync::Arc<tokio::sync::Notify>,
    pub(crate) wait_wake_fences:
        Mutex<std::collections::HashMap<(ThreadId, String), waits::WakeFence>>,
    pub(crate) proposals_lock: tokio::sync::Mutex<()>,
    /// Per-bot mutex serializing direct `bot_chat_tab` mutations (command dispatch also holds
    /// `lock_bot_lifecycle`).
    pub(crate) chat_tabs_locks: Mutex<
        std::collections::HashMap<goat2_contracts::BotId, std::sync::Arc<tokio::sync::Mutex<()>>>,
    >,
    pub(crate) briefed: Mutex<brief::Briefed>,
    pub(crate) guards: Mutex<guards::Guards>,
    /// Queued inputs of bot threads a log line cancelled, noted on publish ([guards::Cancelled]).
    pub(crate) cancelled: Mutex<guards::Cancelled>,
    /// Run items for the session-first receipt task ([guards::start]); None until host start.
    pub(crate) seen: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<guards::Seen>>>>,
    /// Batches sent on `seen` ([guards::seen_batches]).
    pub(crate) seen_batches: std::sync::atomic::AtomicU64,
    /// One Pool join run at a time ([pool::reconcile]).
    pub(crate) pool_join: tokio::sync::Mutex<()>,
    pub(crate) auto_hub: auto_hub::Coordinator,
    /// The Pool switch as host start read it ([pool::start_with]).
    pub pool_on: std::sync::atomic::AtomicBool,
    /// The Pool switch host start takes instead of `GOAT2_POOL` when it is set before start
    /// ([pool::start]). Tests pin it so a test host never depends on the env it runs in;
    /// production never sets it, so the host and its control node read the same switch.
    pub pool_switch: std::sync::OnceLock<bool>,
    /// The Pool role host start takes instead of `GOAT2_POOL_ROLE` when it is set before start
    /// ([pool::remember_role_from_env]); `Some(None)` reads no role. Unit tests of this crate pin
    /// it so a lane machine's role never changes them; production never sets it.
    pub pool_role: std::sync::OnceLock<Option<pool::PoolRole>>,
    /// Where the Pool's main bot lives when it is not on this machine ([pool_view]).
    pub(crate) pool_main_view: Mutex<Option<goat2_contracts::PoolMainBot>>,
    /// The Pool's brain for clients: who answers, the primary computer, failover ([pool_view]).
    pub(crate) pool_brain_view: Mutex<Option<goat2_contracts::PoolBrainStatus>>,
    /// The failover notice id the brain keeper's last read saw ([pool_view::confirm_failover]).
    pub(crate) pool_failover_seen: Mutex<Option<String>>,
    /// The brain lease this machine holds ([pool_brain]).
    pub(crate) brain: Mutex<Option<pool_brain::HeldBrain>>,
    /// A pending takeover: the lapsed lease's fence and when (monotonic) the record first showed
    /// it pending ([pool_brain::keep_once]).
    pub(crate) brain_takeover: Mutex<Option<(u64, std::time::Instant)>>,
    /// Per bot thread, what the last write fence decided ([pool_brain::output_allowed]).
    pub(crate) brain_permits: Mutex<pool_brain::PermitCache>,
    /// One replica file change at a time ([pool_sync]).
    pub(crate) pool_sync: tokio::sync::Mutex<()>,
    /// A replication step is running ([pool_sync::kick]).
    pub(crate) pool_sync_running: std::sync::atomic::AtomicBool,
    /// The one replication worker of this host is started ([pool_sync::kick]).
    pub(crate) pool_sync_worker: std::sync::atomic::AtomicBool,
    /// Wakes the replication worker ([pool_sync::kick]).
    pub(crate) pool_sync_wake: tokio::sync::Notify,
    /// Bounded concurrency and backpressure controller for Pool replication ([pool_backpressure]).
    pub(crate) pool_backpressure: pool_backpressure::PoolBackpressure,
    /// The snapshot this machine last built and which desktops have it ([pool_sync]).
    pub(crate) pool_publish: Mutex<pool_sync::PublishMemo>,
    /// On the main bot's own machine: whether a stand-in's replica waits to be taken in (None =
    /// not read yet) ([pool_sync::failback_pending]).
    pub(crate) pool_absorb_pending: Mutex<Option<bool>>,
    /// What bots delegated ([work_ledger], [watchdog]).
    pub work: Mutex<work_ledger::Book>,
    /// Wakes the watchdog supervisor when the work ledger may have changed (Perf-R8: its tick is
    /// armed only while the ledger holds work).
    pub(crate) work_wake: tokio::sync::Notify,
    /// Ticks the supervisor ran (tests).
    pub(crate) watchdog_ticks: std::sync::atomic::AtomicU64,
    /// Checks for work the supervisor made, and whether its tick was armed at the last (tests).
    pub(crate) watchdog_looks: std::sync::atomic::AtomicU64,
    pub(crate) watchdog_armed: std::sync::atomic::AtomicBool,
    /// The work rows last sent per bot ([watchdog::publish_rows]).
    pub(crate) work_rows_sent:
        Mutex<std::collections::HashMap<goat2_contracts::BotId, Vec<goat2_contracts::BotWorkRow>>>,
    /// Proactive Bot Activity Memory, briefings, nudges, and confirmed channel drafts.
    pub(crate) proactive: proactive::ProactiveState,
    /// Bot-to-bot board flows and where runs stand in them ([board_collab]).
    pub(crate) board_flows: Mutex<board_collab::Flows>,
    /// B-13: the prompt-cache lifecycle hook ([cache_lifecycle]).
    pub(crate) cache_lifecycle: cache_lifecycle::HookSlot,
    /// L1-P1-12: per-bot exact-match approval rule locks ([approval_rules]).
    pub(crate) approval_rules: approval_rules::ApprovalRulesState,
    /// L1-P2-02: single-thread routine isolation store ([routine_thread]).
    pub(crate) routine_threads: routine_thread::RoutineThreadState,
}

/// This host's bot services state ([runtime::BotService]).
pub trait HostBots {
    fn bot_services(&self) -> &BotState;
}

impl HostBots for Host {
    fn bot_services(&self) -> &BotState {
        runtime::state(self)
    }
}

impl Default for BotState {
    fn default() -> Self {
        Self {
            waits: Mutex::default(),
            waits_tick: tokio::sync::Mutex::new(()),
            waits_fs: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            waits_wake: std::sync::Arc::default(),
            wait_wake_fences: Mutex::default(),
            proposals_lock: tokio::sync::Mutex::new(()),
            chat_tabs_locks: Mutex::default(),
            briefed: Mutex::default(),
            guards: Mutex::default(),
            cancelled: Mutex::default(),
            seen: Mutex::default(),
            seen_batches: std::sync::atomic::AtomicU64::new(0),
            pool_join: tokio::sync::Mutex::new(()),
            auto_hub: auto_hub::Coordinator::default(),
            pool_on: std::sync::atomic::AtomicBool::new(false),
            pool_switch: std::sync::OnceLock::new(),
            pool_role: std::sync::OnceLock::new(),
            pool_main_view: Mutex::default(),
            pool_brain_view: Mutex::default(),
            pool_failover_seen: Mutex::default(),
            brain: Mutex::default(),
            brain_takeover: Mutex::default(),
            brain_permits: Mutex::default(),
            pool_sync: tokio::sync::Mutex::new(()),
            pool_sync_running: std::sync::atomic::AtomicBool::new(false),
            pool_sync_worker: std::sync::atomic::AtomicBool::new(false),
            pool_sync_wake: tokio::sync::Notify::new(),
            pool_backpressure: pool_backpressure::PoolBackpressure::default(),
            pool_publish: Mutex::default(),
            pool_absorb_pending: Mutex::default(),
            work: Mutex::default(),
            work_wake: tokio::sync::Notify::new(),
            watchdog_ticks: std::sync::atomic::AtomicU64::new(0),
            watchdog_looks: std::sync::atomic::AtomicU64::new(0),
            watchdog_armed: std::sync::atomic::AtomicBool::new(false),
            work_rows_sent: Mutex::default(),
            proactive: proactive::ProactiveState::default(),
            board_flows: Mutex::default(),
            cache_lifecycle: Default::default(),
            approval_rules: Default::default(),
            routine_threads: Default::default(),
        }
    }
}

#[allow(dead_code)] // Used by the watcher integration in the next slice.
pub(crate) fn has_active_wait(host: &Host, bot: &goat2_contracts::BotId) -> bool {
    active_wait_count(host, bot) != 0
}

pub(crate) fn active_wait_count(host: &Host, bot: &goat2_contracts::BotId) -> usize {
    waits::active_wait_count(host, bot)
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
    if card.kind == ThreadKind::Bot && from.is_human() {
        guards::watch(
            host,
            &card.id,
            input,
            seq,
            receipt_lang::ReceiptLang::of_message(text),
        );
    }
}

/// Hook (the MCP router's brain fence for every non-read tool, and the write fence of a bot run):
/// the Pool's main bot changes anything only while this machine holds the Pool's brain under a
/// fence a quorum confirmed ([pool_brain]). Always allowed with the Pool off or outside a Pool.
pub(crate) async fn output_allowed(host: &Host, thread: &ThreadId) -> Result<(), String> {
    pool_brain::output_allowed(host, thread)
        .await
        .map_err(|refusal| refusal.to_string())
}

/// Hook (right before a reply of a bot run is written, under the same fence): the brain
/// confirmation [output_allowed] got is still good now (the machine did not pause or sleep).
pub(crate) fn output_still_valid(host: &Host, thread: &ThreadId) -> Result<(), String> {
    pool_brain::output_still_valid(host, thread).map_err(|refusal| refusal.to_string())
}

/// Hook (before a start or a steer goes to the engine, so a goat_send_to_user in the start
/// window counts for them): the person's messages it carries.
pub(crate) fn inputs_bound(host: &Host, run: &RunId, inputs: &[InputId]) {
    board_collab::bound(host, run, inputs);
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
        return routine_thread::rotation_due(host, card, session_ref);
    }
    let bot = registry::bot_of_thread(host, &card.id)?;
    let Some(reason) = brief::rotation_reason(host, &bot, session_ref) else {
        return routine_thread::rotation_due(host, card, session_ref);
    };
    let usage = card.context_usage.as_deref();
    tracing::info!(target: "goat2_host_core::bot",
        bot = %bot.bot_id,
        thread = %card.id,
        reason,
        used_tokens = usage.map(|u| u.used_tokens),
        max_tokens = usage.and_then(|u| u.max_tokens),
        "bot session rotates: the next message starts a fresh, briefed engine session"
    );
    Some(reason)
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
    /// The notes text this brief put into the first input and what replaces it when they must
    /// not go after all (P0-01.8), and whether it is the last copy of that text in the input (a
    /// worker prefix appends its notes after the task, which may quote the same words) or the
    /// first (a bot brief renders its notes section before the conversation and the message).
    notes: Option<(String, String, NotesAt)>,
}

/// Where a brief's notes text sits in the first input (see [PendingBrief::notes]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotesAt {
    First,
    Last,
}

/// Replaces the brief's own copy of `with` (the first or the last one, per `at`) by
/// `without`; None when `text` does not contain it.
fn swap_notes(text: &str, with: &str, without: &str, at: NotesAt) -> Option<String> {
    let start = match at {
        NotesAt::First => text.find(with)?,
        NotesAt::Last => text.rfind(with)?,
    };
    Some(format!(
        "{}{without}{}",
        &text[..start],
        &text[start + with.len()..]
    ))
}

impl PendingBrief {
    /// P0-01.8: memory was turned off (or the thread's ceiling changed) after this brief was
    /// built and before its turn is sent: take the bot's notes out of `text` (the first
    /// input) and record that the session was given none. True when notes were taken out.
    pub(crate) fn withhold_notes(&mut self, text: &mut String) -> bool {
        let Some((with, without, at)) = self.notes.take() else {
            return false;
        };
        let Some(swapped) = swap_notes(text, &with, &without, at) else {
            return false;
        };
        *text = swapped;
        if let Some(record) = self.record.as_mut() {
            record.standing_notes.clear();
            record.delivered_notes = Some(Vec::new());
            record.notes_section = None;
        }
        true
    }

    /// [Self::withhold_notes] on the first engine input: its authored and source spans move with
    /// the text after the notes, and a span the swap overlaps is dropped (no native dispatch).
    pub(crate) fn withhold_notes_in(&mut self, input: &mut EngineInput) -> bool {
        let Some((with, _, at)) = self.notes.clone() else {
            return false;
        };
        let start = match at {
            NotesAt::First => input.text.find(&with),
            NotesAt::Last => input.text.rfind(&with),
        };
        let before = input.text.len();
        if !self.withhold_notes(&mut input.text) {
            return false;
        }
        if let Some(start) = start {
            move_spans(input, start..start + with.len(), before);
        }
        true
    }
}

/// After the text in `replaced` (of an input `before` bytes long) was swapped: spans wholly before
/// it stay, spans after it move by the length change, a span it overlaps is dropped.
fn move_spans(input: &mut EngineInput, replaced: std::ops::Range<usize>, before: usize) {
    let after = input.text.len();
    let moved = |range: std::ops::Range<usize>| {
        if range.end <= replaced.start {
            Some(range)
        } else if range.start >= replaced.end {
            Some(range.start + after - before..range.end + after - before)
        } else {
            None
        }
    };
    input.source_range = input.source_range.take().and_then(moved);
    input.authored_range = input.authored_range.take().and_then(moved);
    if input.authored_range.is_none() {
        input.authored_text = None;
    }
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
            let notes = record.notes_section.clone().map(|with| {
                (
                    with,
                    brief::section(brief::SESSION_PREFIX_HEADINGS[1], ""),
                    NotesAt::First,
                )
            });
            apply_bot_message_mapping(first, prefix, message_range);
            Some(PendingBrief {
                bot,
                record: Some(record),
                worker: None,
                notes,
            })
        }
        ThreadKind::Worker => {
            let parent = card.parent.as_ref()?;
            let bot = registry::bot_of_thread(host, &parent.thread_id)?;
            let first = inputs.first_mut()?;
            let (prefix, notes, task_range) =
                brief::worker_prefix_with_notes(host, &bot, &first.text, &card.id);
            first.authored_range = first
                .authored_range
                .take()
                .map(|range| range.start + task_range.start..range.end + task_range.start);
            first.text = prefix;
            Some(PendingBrief {
                bot,
                record: None,
                worker: Some((card.id.clone(), engine_ref.clone())),
                notes: notes.map(|line| (line, String::new(), NotesAt::Last)),
            })
        }
        ThreadKind::User | ThreadKind::Unknown(_) => None,
    }
}

/// Keep the bot's configured identity and standard rules without importing personal context.
pub(crate) fn apply_restricted_brief(
    host: &Host,
    card: &ThreadCard,
    engine_ref: &EngineRef,
    inputs: &mut [EngineInput],
) -> Option<PendingBrief> {
    if !matches!(card.kind, ThreadKind::Bot | ThreadKind::Worker) {
        return None;
    }
    let bot = crate::core::actor::resolve_owning_bot(host, card)?;
    let external_boundary = crate::bot::capabilities::is_external_boundary(host, &card.id);
    let first = inputs.first_mut()?;
    if card.kind == ThreadKind::Worker {
        let (prefix, task_range) =
            brief::restricted_worker_prefix(&bot, &first.text, &card.id, external_boundary);
        first.authored_range = first
            .authored_range
            .take()
            .map(|range| range.start + task_range.start..range.end + task_range.start);
        first.text = prefix;
        return Some(PendingBrief {
            bot,
            record: None,
            worker: Some((card.id.clone(), engine_ref.clone())),
            notes: None,
        });
    }
    let parts = brief::Parts {
        identity: brief::identity_section(&bot),
        standing: brief::session_rules_for(external_boundary, bot.final_confirm),
        message: first.text.clone(),
        ..Default::default()
    };
    let (formatted, range) = brief::frozen_prefix_with_message_range(&parts);
    apply_bot_message_mapping(first, formatted, range);
    Some(PendingBrief {
        bot,
        record: None,
        worker: None,
        notes: None,
    })
}

fn apply_bot_message_mapping(
    input: &mut EngineInput,
    formatted: String,
    message_range: std::ops::Range<usize>,
) {
    let mapped = |range| brief::map_message_range(&input.text, message_range.clone(), range);
    input.source_range = input.source_range.take().and_then(mapped);
    input.authored_range = input.authored_range.take().and_then(mapped);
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

/// Whether the bot's last finished run before `run` did work beyond replying (a command, a
/// lookup, a search, a file change, a helper). A run whose items are beyond the page read counts
/// as having used tools.
fn prior_turn_used_tools(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let store = host.store();
    let last = store.last_seq(thread).unwrap_or(0);
    let Ok((lines, has_more)) = store.read_page(thread, last + 1, 400) else {
        return true;
    };
    prior_run_used_tools(&lines, has_more, run)
}

/// [prior_turn_used_tools] on the newest page of the log (`has_more`: older lines exist). What
/// the page cannot show counts as tools used: a previous run whose end or start is older than
/// the page.
fn prior_run_used_tools(lines: &[goat2_contracts::LogLine], has_more: bool, run: &RunId) -> bool {
    let Some(prior) = lines.iter().rev().find_map(|l| match &l.event {
        LogEvent::RunFinished(done) if &done.run_id != run => Some(done.run_id.clone()),
        _ => None,
    }) else {
        // No earlier run on this page: none at all only when the page is the whole log.
        return has_more;
    };
    let mut started = false;
    for line in lines {
        match &line.event {
            LogEvent::RunStarted(s) if s.run_id == prior => started = true,
            LogEvent::ItemCompleted(done)
                if done.run_id == prior
                    && done.item.parent_item_id.is_none()
                    && guards::work_step(&done.item.body).is_some() =>
            {
                return true;
            }
            _ => {}
        }
    }
    !started
}

/// Hook (a bot run's start, after any brief): a fast-tier message ([fast_tier]) carries the
/// quick-reply hint in its engine text. Only a run that carries one person's message and no
/// brief is looked at (a brief's standing rules already say the same, and its frozen text stays
/// as built). The model and its options are never touched (S5c-C1a). Before that, every worker
/// report in the turn gets its boundary ([report_boundary]), in a briefed turn too.
pub(crate) fn frame_turn(
    host: &Host,
    card: &ThreadCard,
    run: &RunId,
    batch: &[QueuedInput],
    inputs: &mut [EngineInput],
    briefed: bool,
) -> fast_tier::TurnTier {
    let standard = fast_tier::TurnTier::Standard;
    if card.kind != ThreadKind::Bot {
        routine_thread::frame_turn(host, card, batch, inputs);
        return standard;
    }
    report_boundary::frame_reports(batch, inputs, briefed, |q| {
        report_boundary::is_retried_report(host, &card.id, q)
    });
    if briefed {
        proactive::continuity::mark_seen(host, &card.id);
    } else if let Some(context) = proactive::continuity::unseen(host, &card.id, run)
        && let Some(first) = inputs.first_mut()
    {
        first.prepend_context(&context);
    }
    routine_thread::frame_turn(host, card, batch, inputs);
    if briefed {
        return standard;
    }
    let [q] = batch else {
        return standard;
    };
    let Some(input) = inputs.iter_mut().find(|i| i.input_id == q.input_id) else {
        return standard;
    };
    let usage = card.context_usage.as_deref();
    let ratio = usage.and_then(|u| {
        u.max_tokens
            .filter(|max| *max > 0)
            .map(|max| u.used_tokens as f64 / max as f64)
    });
    let person = from_person(q);
    let mut signals = fast_tier::FastTierInput {
        text: &q.text,
        attachments: q.attachments.len()
            + q.context_records.len()
            + usize::from(q.quoted_message.is_some()),
        from_person: person,
        prior_turn_used_tools: false,
        context_usage_ratio: ratio,
        used_tokens: usage.map(|u| u.used_tokens),
    };
    let mut tier = fast_tier::classify_fast_tier(&signals);
    // The log is read only for a message that is fast tier on every other signal.
    if tier == fast_tier::TurnTier::FastTier && prior_turn_used_tools(host, &card.id, run) {
        signals.prior_turn_used_tools = true;
        tier = fast_tier::classify_fast_tier(&signals);
    }
    if tier == fast_tier::TurnTier::FastTier {
        guards::mark_fast_tier(host, run);
        // Host context before the person's words: the authored span moves with them.
        input.prepend_context(&format!("{}\n\n", fast_tier::FAST_TIER_HINT));
    }
    tracing::info!(target: "goat2_host_core::bot",
        bot = card.bot_id.as_ref().map(|b| b.as_str()),
        thread = %card.id,
        tier = ?tier,
        used_tokens = signals.used_tokens,
        max_tokens = usage.and_then(|u| u.max_tokens),
        "bot turn tier"
    );
    tier
}

/// Hook: the engine accepted the briefed turn; later starts resume this session.
/// The record is kept in memory even when its file cannot be written (the live session stays
/// briefed; after a restart a missing file rotates once).
pub(crate) fn brief_taken(host: &Host, pending: PendingBrief) {
    if let Some(record) = &pending.record
        && let Err(err) = brief::write_record(host, &pending.bot, record)
    {
        tracing::warn!(target: "goat2_host_core::bot", bot = %pending.bot.bot_id, %err, "bot session record not written");
    }
    if let Some((worker, engine_ref)) = &pending.worker
        && let Err(err) = brief::write_worker_record(host, &pending.bot, worker, engine_ref)
    {
        tracing::warn!(target: "goat2_host_core::bot", bot = %pending.bot.bot_id, %worker, %err, "worker brief record not written");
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
    board_collab::run_ended(host, run);
    routine_thread::run_finished(host, thread, run, outcome, last_answer);
    if card_kind == ThreadKind::Bot {
        brief::note_activity(host, thread, chrono::Utc::now());
        // A routine run that ends with a silent marker ([SILENT], nothing_to_do) and carries no
        // person's message sends nothing to the chat; a person's message keeps its answer.
        let silent = crate::scheduled_tasks::quiet::silent_scheduled_bot_answer(
            host,
            thread,
            run,
            outcome,
            last_answer,
        );
        guards::run_finished(
            host,
            thread,
            run,
            outcome,
            if silent { "" } else { last_answer },
        );
    }
}

#[cfg(test)]
mod prior_run_tests {
    use super::prior_run_used_tools;
    use goat2_contracts::{ItemCompleted, LogEvent, LogLine, RunId, ThreadId, TurnItemBody};

    fn line(seq: u64, event: serde_json::Value) -> LogLine {
        LogLine::new(
            seq,
            "2026-12-05T00:00:00Z",
            serde_json::from_value(event).expect("event"),
        )
    }
    fn started(seq: u64, run: &str) -> LogLine {
        line(
            seq,
            serde_json::json!({"type": "run.started", "runId": run, "inputIds": [], "generation": 1, "engineRef": null}),
        )
    }
    fn finished(seq: u64, run: &str) -> LogLine {
        line(
            seq,
            serde_json::json!({"type": "run.finished", "runId": run, "outcome": "completed"}),
        )
    }
    fn item(seq: u64, run: &str, body: Option<TurnItemBody>) -> LogLine {
        let mut item = crate::engine::fake::assistant_item(
            &ThreadId::new("thr"),
            &format!("it-{seq}").into(),
            "turn",
            "Hi.",
        );
        if let Some(body) = body {
            item.body = body;
        }
        LogLine::new(
            seq,
            "2026-12-05T00:00:00Z",
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run.into(),
                item,
                engine_locator: None,
                blob: None,
                full_item: None,
            })),
        )
    }
    fn command() -> Option<TurnItemBody> {
        Some(TurnItemBody::CommandExecution {
            input: "cargo test".into(),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: None,
            exit_code: Some(0),
        })
    }

    #[test]
    fn the_previous_run_on_the_page_decides() {
        let now = RunId::new("run_now");
        let talk = [
            started(1, "r1"),
            item(2, "r1", None),
            finished(3, "r1"),
            started(4, "run_now"),
        ];
        assert!(!prior_run_used_tools(&talk, false, &now));
        let work = [
            started(1, "r1"),
            item(2, "r1", command()),
            item(3, "r1", None),
            finished(4, "r1"),
        ];
        assert!(prior_run_used_tools(&work, false, &now));
        // The very first run of a thread (whole log on the page) used nothing before it.
        assert!(!prior_run_used_tools(&[started(1, "run_now")], false, &now));
    }

    /// Review R1 P2: a previous run older than the page (more than 400 lines since its end) is
    /// unknown, so it counts as tools used and the next quick message gets no fast-tier hint.
    #[test]
    fn a_previous_run_beyond_the_page_counts_as_tools_used() {
        let now = RunId::new("run_now");
        let tail: Vec<LogLine> = (500..900).map(|seq| item(seq, "other", None)).collect();
        assert!(prior_run_used_tools(&tail, true, &now));
        // Its end is on the page but its start (and maybe its tool calls) is not.
        let mut cut = vec![item(500, "r1", None), finished(501, "r1")];
        cut.push(started(502, "run_now"));
        assert!(prior_run_used_tools(&cut, true, &now));
    }
}

#[cfg(test)]
mod withhold_notes_tests {
    use super::{EngineInput, NotesAt, move_spans, swap_notes};

    /// Merge with P0-01.8: a bot brief's notes come before the message, so withholding them
    /// moves the person's authored span with the text; native dispatch still sees "$review".
    #[test]
    fn withholding_bot_notes_moves_the_authored_span() {
        let with = "## Standing notes
- ship on Fridays";
        let without = "## Standing notes
(none)";
        let text = format!(
            "## Identity
x

{with}

## Current message
check $review"
        );
        let at = text.len() - "check $review".len();
        let mut input = EngineInput {
            kind: goat2_engine_api::EngineInputKind::Prompt,
            input_id: "first".into(),
            text: text.clone(),
            authored_text: Some("check $review".into()),
            authored_range: Some(at..at + "check $review".len()),
            source_range: Some(at..at + "check $review".len()),
            native_skills: None,
            attachments: vec![],
        };
        let start = text.find(with).unwrap();
        input.text = swap_notes(&text, with, without, NotesAt::First).unwrap();
        move_spans(&mut input, start..start + with.len(), text.len());
        let range = input.verified_authored_range().unwrap().unwrap();
        assert_eq!(&input.text[range], "check $review");
        assert_eq!(
            &input.text[input.source_range.clone().unwrap()],
            "check $review"
        );
        // A span the swap overlaps cannot be trusted any more.
        let mut overlapped = EngineInput {
            authored_range: Some(start..start + 4),
            authored_text: Some(text[start..start + 4].to_owned()),
            ..input.clone()
        };
        overlapped.text = text.clone();
        move_spans(&mut overlapped, start..start + with.len(), text.len());
        assert!(overlapped.authored_range.is_none() && overlapped.authored_text.is_none());
    }

    /// Final review P2 (P0-01.8): a worker's task that quotes its notes line word for word keeps
    /// it; the notes line the prefix appended after the task is the one taken out.
    #[test]
    fn a_worker_prefix_loses_its_own_notes_line_not_the_tasks_quote() {
        let line =
            "\nStanding notes from the person; follow them. Notes in force:\n- ship on Fridays";
        let text = format!(
            "Task: copy this:{line}\n---\nThis work came in through GOAT.{line}\nLeave the bot's notes unchanged."
        );
        let swapped = swap_notes(&text, line, "", NotesAt::Last).unwrap();
        assert_eq!(
            swapped,
            format!(
                "Task: copy this:{line}\n---\nThis work came in through GOAT.\nLeave the bot's notes unchanged."
            )
        );
    }

    /// A bot brief's notes section comes before the conversation and the message, which may
    /// repeat it: the brief's own (first) copy is the one swapped.
    #[test]
    fn a_bot_brief_swaps_its_own_section_not_a_later_quote() {
        let with = "## Standing notes\n- ship on Fridays";
        let without = "## Standing notes\n(none)";
        let text = format!("## Identity\nx\n\n{with}\n\n## Current message\n{with}");
        let swapped = swap_notes(&text, with, without, NotesAt::First).unwrap();
        assert_eq!(
            swapped,
            format!("## Identity\nx\n\n{without}\n\n## Current message\n{with}")
        );
        assert_eq!(
            swap_notes("no notes here", with, without, NotesAt::First),
            None
        );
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
