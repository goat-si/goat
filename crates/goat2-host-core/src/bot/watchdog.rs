//! Watchdog over a bot's delegated work (Wave 3 S3b), on top of [super::work_ledger].
//!
//! [scan] is pure: given the ledger and the time it reports, once each,
//! - **Stalled**: a running worker with no progress for `stall_ms` (default 20 min, GOAT 1
//!   `STALLED_AFTER_MS`) and no open ask (waiting on a person is not a stall). Progress resets it.
//!   A started run's stall is told to the person, not the bot (GOAT 1 `channelWorkerStall.ts:6-43`
//!   @ 916b5ccc1b2): one `user.notified` notice per quiet stretch on the bot's thread, keyed
//!   `stall:<threadId>:<runId>:<lastActivityAt>`, with Stop and Wait ([stall_wait]) beside it.
//! - **SilentDeath**: a worker whose run ended without its result reaching the bot, after
//!   `silent_grace_ms` (default 2 min; the report is written right after the run ends).
//! - **OrphanedAsk**: a worker's question or approval open for `ask_orphan_ms` (default 30 min).
//! - **RunawayFanout**: the bot's fan-out pause tripped ([super::work_ledger]).
//! - **RemoteSilent**: work a bot sent to another machine whose peer sent no report for
//!   `remote_silence_ms` (default 4 h): its lane is freed and the bot is told.
//!
//! Each alert sets a flag stored with the ledger, so neither a later scan nor a restart repeats
//! it. On the host ([start], on by default: [crate::core::HostOptions::bot_watchdog], turned off
//! with `GOAT2_BOT_WATCHDOG=0` (or false, off, no), the same switch that sends a bot's
//! `task.create` / `thread.start` through [super::work_ledger::admit_child_start] and, on
//! another machine, [super::work_ledger::admit_remote_start]) a supervisor follows the cards
//! stream: a
//! worker a bot started (direct child or `thread.launch` lineage) is tracked from its first run,
//! every card change of a running worker is progress, its open asks come from its fold, the end
//! of its run frees its lane, and a run the person stopped blocks the work for 24 hours. Alerts
//! and promotions go through a persisted outbox: Stalled, SilentDeath, RunawayFanout and promoted
//! work wake the bot's own thread with a system message; an OrphanedAsk the bot was asked first
//! is escalated to the person (inbox, [super::routing::escalate]). Remote work has no card here:
//! the peer's reports settle it ([super::work_ledger::remote_reported]).
//!
//! GOAT 1 has no such watchdog for channel work; the nearest is its provider stall watch
//! (`ProviderRetryStallWatch.ts` @ 916b5ccc1b2, GOAT 2 `ThreadCard::provider_wait`), which
//! watches one model call, not a bot's workers.

use std::time::Duration;

use goat2_contracts::{
    BotId, InputSource, LatestRunOutcome, LogEvent, NotificationSource, NotifyKind, RunId,
    ThreadCard, ThreadId, ThreadKind, UserNotified, WorkStall,
};
use serde::{Deserialize, Serialize};

use super::work_ledger::{self, Observed, Promotion, WorkLedger, WorkState};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// The switch: on unless set to "0", "false", "off" or "no" (any case) ([switch_on]).
pub const SWITCH_ENV: &str = "GOAT2_BOT_WATCHDOG";
/// How often the supervisor scans.
pub const TICK: Duration = Duration::from_secs(30);
/// Delivered notice ids remembered for dedupe.
pub const SENT_MAX: usize = 500;
/// First retry delay of a notice that failed; it doubles per failure up to [RETRY_MAX_MS]. A
/// notice is never dropped for failing: its alert flag is already set, so it would be lost.
pub const RETRY_FIRST_MS: i64 = 30_000;
pub const RETRY_MAX_MS: i64 = 30 * 60_000;

/// One watchdog finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WatchdogAlert {
    Stalled {
        bot_id: BotId,
        work_key: String,
        seq: u64,
        thread_id: Option<ThreadId>,
        last_progress_at_ms: i64,
        /// The worker's run (absent on alerts queued before it was kept, and on work whose
        /// worker never started a run).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    SilentDeath {
        bot_id: BotId,
        work_key: String,
        thread_id: ThreadId,
        ended_at_ms: i64,
    },
    OrphanedAsk {
        bot_id: BotId,
        work_key: String,
        thread_id: ThreadId,
        /// The inbox item ([super::decisions::item_id]).
        item_id: String,
        opened_at_ms: i64,
    },
    RunawayFanout {
        bot_id: BotId,
        requested: u32,
        window_ms: i64,
        paused_until_ms: i64,
    },
    /// Remote work whose peer sent nothing for `remote_silence_ms`: its lane was freed.
    RemoteSilent {
        bot_id: BotId,
        work_key: String,
        seq: u64,
        /// The machine it was sent to.
        host: String,
        /// Its worker there, when the peer named it.
        thread_id: Option<ThreadId>,
        /// Whether a launch frame ever left for it (false: a lane granted, never used).
        sent: bool,
        last_heard_at_ms: i64,
        /// Its peer had reported it waiting on a person: freed after `remote_wait_ms`, and it may
        /// well still be waiting there.
        #[serde(default)]
        waiting_on_person: bool,
    },
}

impl WatchdogAlert {
    pub fn bot_id(&self) -> &BotId {
        match self {
            Self::Stalled { bot_id, .. }
            | Self::SilentDeath { bot_id, .. }
            | Self::OrphanedAsk { bot_id, .. }
            | Self::RunawayFanout { bot_id, .. }
            | Self::RemoteSilent { bot_id, .. } => bot_id,
        }
    }

    /// Stable id of this alert (the wake's clientRequestId).
    pub fn id(&self) -> String {
        match self {
            // GOAT 1 stallDelivery causeKey (channelWorkerStall.ts:25): one per quiet stretch.
            Self::Stalled {
                thread_id: Some(thread_id),
                run_id: Some(run_id),
                last_progress_at_ms,
                ..
            } => format!(
                "stall:{thread_id}:{run_id}:{}",
                activity_text(*last_progress_at_ms)
            ),
            Self::Stalled {
                seq,
                last_progress_at_ms,
                ..
            } => format!("bot-watchdog:stalled:{seq}:{last_progress_at_ms}"),
            // One per run end: a thread that runs again and dies again is reported again.
            Self::SilentDeath {
                thread_id,
                ended_at_ms,
                ..
            } => format!("bot-watchdog:silent:{thread_id}:{ended_at_ms}"),
            Self::OrphanedAsk { item_id, .. } => format!("bot-watchdog:orphaned:{item_id}"),
            Self::RunawayFanout {
                bot_id,
                paused_until_ms,
                ..
            } => format!("bot-watchdog:fanout:{bot_id}:{paused_until_ms}"),
            Self::RemoteSilent { seq, .. } => format!("bot-watchdog:remote-silent:{seq}"),
        }
    }
}

/// Report what is due at `now_ms`, each once. Silent deaths leave the ledger once reported;
/// remote work silent for `remote_silence_ms` leaves it at once and its lane goes to the next
/// queued piece (that promotion is queued for delivery here).
pub fn scan(l: &mut WorkLedger, now_ms: i64) -> Vec<WatchdogAlert> {
    let cfg = l.config;
    let mut out = Vec::new();
    let mut silent_remote: Vec<u64> = Vec::new();
    for e in &mut l.entries {
        match e.state {
            // No card here to show progress, asks or a run end: only the peer's reports do.
            WorkState::Running if e.remote.is_some() => {
                // A worker waiting on a person is not silent: the longer waiting bound applies.
                let waiting = e.remote.as_ref().is_some_and(|r| r.waiting_on_person);
                let bound = if waiting {
                    cfg.remote_wait_ms
                } else {
                    cfg.remote_silence_ms
                };
                if now_ms - e.last_progress_at_ms >= bound {
                    silent_remote.push(e.seq);
                    out.push(WatchdogAlert::RemoteSilent {
                        bot_id: e.bot_id.clone(),
                        work_key: e.work_key.clone(),
                        seq: e.seq,
                        host: e
                            .remote
                            .as_ref()
                            .map(|r| r.host.clone())
                            .unwrap_or_default(),
                        thread_id: e.thread_id.clone(),
                        sent: e
                            .remote
                            .as_ref()
                            .is_some_and(|r| !r.correlations.is_empty())
                            || e.thread_id.is_some(),
                        last_heard_at_ms: e.last_progress_at_ms,
                        waiting_on_person: waiting,
                    });
                }
            }
            WorkState::Running => {
                for (item_id, ask) in &mut e.asks {
                    if !ask.alerted && now_ms - ask.opened_at_ms >= cfg.ask_orphan_ms {
                        ask.alerted = true;
                        if let Some(thread_id) = &e.thread_id {
                            out.push(WatchdogAlert::OrphanedAsk {
                                bot_id: e.bot_id.clone(),
                                work_key: e.work_key.clone(),
                                thread_id: thread_id.clone(),
                                item_id: item_id.clone(),
                                opened_at_ms: ask.opened_at_ms,
                            });
                        }
                    }
                }
                if e.asks.is_empty()
                    && !e.asks_unread
                    && !e.waiting_usage_limit
                    && !e.stall_alerted
                    && now_ms - e.last_progress_at_ms >= cfg.stall_ms
                {
                    e.stall_alerted = true;
                    out.push(WatchdogAlert::Stalled {
                        bot_id: e.bot_id.clone(),
                        work_key: e.work_key.clone(),
                        seq: e.seq,
                        thread_id: e.thread_id.clone(),
                        last_progress_at_ms: e.last_progress_at_ms,
                        run_id: e.run.as_ref().map(|r| r.run_id.clone()),
                    });
                }
            }
            WorkState::Ended => {
                let due = e
                    .ended_at_ms
                    .is_some_and(|at| now_ms - at >= cfg.silent_grace_ms);
                if due && !e.silent_alerted {
                    e.silent_alerted = true;
                    if let Some(thread_id) = &e.thread_id {
                        out.push(WatchdogAlert::SilentDeath {
                            bot_id: e.bot_id.clone(),
                            work_key: e.work_key.clone(),
                            thread_id: thread_id.clone(),
                            ended_at_ms: e.ended_at_ms.unwrap_or(now_ms),
                        });
                    }
                }
            }
            WorkState::Queued => {}
        }
    }
    l.entries
        .retain(|e| !(e.state == WorkState::Ended && e.silent_alerted));
    for seq in silent_remote {
        let Some(i) = l.entries.iter().position(|e| e.seq == seq) else {
            continue;
        };
        let bot = l.entries.remove(i).bot_id;
        if let Some(p) = l.promote(&bot, now_ms) {
            enqueue_promotion(l, p, now_ms);
        }
    }
    for (bot_id, f) in &mut l.fanout {
        match f.paused_until_ms {
            Some(until) if until <= now_ms => *f = Default::default(),
            Some(until) if !f.alerted => {
                f.alerted = true;
                out.push(WatchdogAlert::RunawayFanout {
                    bot_id: bot_id.clone(),
                    requested: f.tripped_at_count,
                    window_ms: cfg.fanout_window_ms,
                    paused_until_ms: until,
                });
            }
            _ => {}
        }
        f.recent.retain(|at| now_ms - at < cfg.fanout_window_ms);
    }
    l.fanout
        .retain(|_, f| f.paused_until_ms.is_some() || !f.recent.is_empty());
    out
}

/// Something the host tells a bot (or the person) about its work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Notice {
    Alert {
        alert: WatchdogAlert,
    },
    Promoted {
        promotion: Promotion,
    },
    /// A new worker repeats work the person stopped (advisory: the bot decides).
    StoppedAgain {
        bot_id: BotId,
        work_key: String,
        thread_id: ThreadId,
        until_ms: i64,
    },
    /// A new worker repeats work another worker is running (advisory).
    JoinedNote {
        bot_id: BotId,
        work_key: String,
        thread_id: ThreadId,
        existing_thread_id: ThreadId,
    },
}

/// A notice waiting for delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outgoing {
    pub id: String,
    pub notice: Notice,
    #[serde(default)]
    pub attempts: u32,
    /// Not tried again before this time (after a failure).
    #[serde(default)]
    pub next_attempt_at_ms: i64,
}

/// When a notice that failed `attempts` times is tried next.
pub fn retry_at(now_ms: i64, attempts: u32) -> i64 {
    let doubled = RETRY_FIRST_MS.saturating_mul(1_i64 << attempts.saturating_sub(1).min(16));
    now_ms + doubled.min(RETRY_MAX_MS)
}

/// Queue a notice unless one with the same id is queued or was delivered.
pub fn enqueue(l: &mut WorkLedger, id: String, notice: Notice) -> bool {
    if l.outbox.iter().any(|o| o.id == id) || l.sent.iter().any(|s| s == &id) {
        return false;
    }
    l.outbox.push(Outgoing {
        id,
        notice,
        attempts: 0,
        next_attempt_at_ms: 0,
    });
    true
}

pub fn enqueue_promotion(l: &mut WorkLedger, promotion: Promotion, now_ms: i64) {
    let id = format!("bot-work:promoted:{}:{now_ms}", promotion.seq);
    enqueue(l, id, Notice::Promoted { promotion });
}

fn mark_sent(l: &mut WorkLedger, id: String) {
    l.outbox.retain(|o| o.id != id);
    l.sent.push(id);
    let over = l.sent.len().saturating_sub(SENT_MAX);
    l.sent.drain(..over);
}

pub(crate) fn clock_text(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| ms.to_string())
}

/// `lastActivityAt` of a stall (RFC 3339 with milliseconds, like GOAT 1's ISO times).
fn activity_text(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| ms.to_string())
}

/// GOAT 1 `stallNotice` (`channelWorkerStall.ts:12-17`), adapted: GOAT 2 shows Stop and Wait
/// next to it instead of asking the person to say "stop".
pub fn stall_text(title: &str, stall_ms: i64) -> String {
    format!(
        "{} has made no progress for {} minutes. It may be stuck: stop it, or keep waiting.",
        json(title),
        stall_ms / 60_000
    )
}

fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The system message a notice wakes the bot with (None: the notice is not for the bot).
pub fn bot_text(notice: &Notice) -> Option<String> {
    let text = match notice {
        Notice::Alert { alert } => match alert {
            // A started run's stall is the person's (deliver writes the notice).
            WatchdogAlert::Stalled {
                thread_id: Some(_),
                run_id: Some(_),
                ..
            } => return None,
            WatchdogAlert::Stalled {
                work_key,
                thread_id,
                last_progress_at_ms,
                ..
            } => format!(
                "[GOAT watchdog: STALLED] Your worker for {} ({}) has made no progress since {}. Check it with thread.status or thread.read; stop it and retry, or tell the person if it is stuck.",
                json(work_key),
                thread_id.as_ref().map_or("not started", |t| t.as_str()),
                clock_text(*last_progress_at_ms)
            ),
            WatchdogAlert::SilentDeath {
                work_key,
                thread_id,
                ended_at_ms,
                ..
            } => format!(
                "[GOAT watchdog: SILENT_DEATH] Your worker for {} ({thread_id}) stopped at {} without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.",
                json(work_key),
                clock_text(*ended_at_ms)
            ),
            WatchdogAlert::RunawayFanout {
                requested,
                window_ms,
                paused_until_ms,
                ..
            } => format!(
                "[GOAT watchdog: RUNAWAY_FANOUT] You asked for {requested} pieces of work within {} minutes. Automatic delegation is paused until {}. Finish or stop running work first, or ask the person.",
                window_ms / 60_000,
                clock_text(*paused_until_ms)
            ),
            WatchdogAlert::OrphanedAsk { .. } => return None,
            WatchdogAlert::RemoteSilent {
                work_key,
                host,
                thread_id,
                sent: true,
                last_heard_at_ms,
                waiting_on_person: true,
                ..
            } => format!(
                "[GOAT watchdog: REMOTE_SILENT] Your work {} on {} ({}) reported it was waiting on a person and sent nothing more since {}, so its lane was freed. It may still be waiting there: check it with thread.status (host {}) before starting the same work again, then stop it or tell the person.",
                json(work_key),
                json(host),
                thread_id
                    .as_ref()
                    .map_or("start unconfirmed", |t| t.as_str()),
                clock_text(*last_heard_at_ms),
                json(host)
            ),
            WatchdogAlert::RemoteSilent {
                work_key,
                host,
                thread_id,
                sent: true,
                last_heard_at_ms,
                ..
            } => format!(
                "[GOAT watchdog: REMOTE_SILENT] Your work {} on {} ({}) sent no report since {}, so its lane was freed. It may still run there: check it with thread.status (host {}), then retry it, stop it or tell the person.",
                json(work_key),
                json(host),
                thread_id
                    .as_ref()
                    .map_or("start unconfirmed", |t| t.as_str()),
                clock_text(*last_heard_at_ms),
                json(host)
            ),
            WatchdogAlert::RemoteSilent {
                work_key,
                host,
                last_heard_at_ms,
                ..
            } => format!(
                "[GOAT watchdog: REMOTE_SILENT] The work {} for {} got a lane at {} but was never started, so its lane was freed. Call task.create again if it is still needed.",
                json(work_key),
                json(host),
                clock_text(*last_heard_at_ms)
            ),
        },
        Notice::Promoted { promotion } => {
            let on = promotion
                .target_machine
                .as_deref()
                .map(|m| format!(", host {}", json(m)))
                .unwrap_or_default();
            let mut text = format!(
                "[GOAT work queue] A lane is free: start the queued work {} now with task.create, title {}{on}.\nTask: {}",
                json(&promotion.work_key),
                json(&promotion.work_key),
                promotion.task
            );
            for note in &promotion.notes {
                text.push_str("\nJoined note: ");
                text.push_str(note);
            }
            text
        }
        Notice::StoppedAgain {
            work_key,
            thread_id,
            until_ms,
            ..
        } => format!(
            "[GOAT work ledger: STOPPED_AGAIN] The person stopped the work {} less than a day ago; it stays stopped until {} unless the person resumes it. Your new worker {thread_id} repeats it: stop it unless the person asked for it again.",
            json(work_key),
            clock_text(*until_ms)
        ),
        Notice::JoinedNote {
            work_key,
            thread_id,
            existing_thread_id,
            ..
        } => format!(
            "[GOAT work ledger: JOINED_NOTE] Worker {existing_thread_id} already runs the work {}. Your new worker {thread_id} duplicates it: send what it adds to {existing_thread_id} with thread.send and stop the duplicate.",
            json(work_key)
        ),
    };
    Some(text)
}

fn notice_bot(notice: &Notice) -> &BotId {
    match notice {
        Notice::Alert { alert } => alert.bot_id(),
        Notice::Promoted { promotion } => &promotion.bot_id,
        Notice::StoppedAgain { bot_id, .. } | Notice::JoinedNote { bot_id, .. } => bot_id,
    }
}

// --- On the host -----------------------------------------------------------------------------

/// Whether the switch is on in this process's environment ([switch_on]).
pub fn enabled() -> bool {
    switch_on(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// The switch's value read: on when unset (default on since Wave 6), off only for an explicit
/// "0", "false", "off" or "no" (any case, surrounding spaces ignored), the kill switch.
pub fn switch_on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    })
}

/// Whether this host serves bot work rows (`host_status.botWorkLedger`, `list_bot_work`, rows on
/// cards answers): only while the watchdog runs. Switched off, a ledger saved by an earlier run is
/// never read for them (S5 review R2 P1).
pub(crate) fn serves_rows(host: &Host) -> bool {
    super::work_ledger::admission_on(host)
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The bot that started this worker and the thread it reports to.
pub(crate) fn worker_bot(host: &Host, card: &ThreadCard) -> Option<(BotId, ThreadId)> {
    if card.kind == ThreadKind::Bot || super::registry::is_bot_thread(host, &card.id) {
        return None;
    }
    let parent = super::routing::parent_thread_id(host, card)?;
    // Only the bot's session thread for now: work a bot starts from one of its conversations
    // (Slack) does not go through the ledger's admission yet, so it is not watched (open item
    // after review R2 of lane goat2_p7_host_events S2).
    let bot = super::registry::bot_of_thread(host, &parent)?;
    bot.archived_at.is_none().then_some((bot.bot_id, parent))
}

/// Launcher log lines read per page when looking for a launched worker's report.
const REPORT_PAGE: usize = 200;

fn rfc3339_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// The run a running card shows ([work_ledger::RunWatch]).
fn run_of(card: &ThreadCard) -> Option<work_ledger::RunWatch> {
    let run_id = card.active_run_id.as_ref()?.to_string();
    let started_at_ms = card
        .active_run_started_at
        .as_ref()
        .and_then(|t| serde_json::to_value(t).ok())
        .and_then(|v| v.as_str().and_then(rfc3339_ms));
    Some(work_ledger::RunWatch {
        run_id,
        start_exact: started_at_ms.is_some(),
        started_at_ms,
        until_ms: None,
    })
}

/// Whether a launcher input is the worker's final report for `run`: the completion watcher's
/// wake for exactly this run (`local-complete:<correlation>:<runId>`), or the worker's own
/// `origin.report` with a terminal status (`completed` or `failed`; progress and needs_input
/// are not results). The report header is `Report[ n] from thread "<id>" on "<host>" ["<corr>"]:
/// <status>` ([crate::mcp::remote_dispatch::frame_remote_report_block]); the summary below it
/// is quoted, so it cannot start a header line. An `origin.report` names no run: it is tied to
/// `run` only by its time, so it counts only when the run's start is exact
/// ([work_ledger::RunWatch::start_exact]) and it was written (`at_ms`) before the worker's next
/// run started ([work_ledger::RunWatch::until_ms]); otherwise only the run-id wake does.
pub(crate) fn is_final_report(
    a: &goat2_contracts::InputAccepted,
    run: Option<&work_ledger::RunWatch>,
    at_ms: Option<i64>,
) -> bool {
    if let Some(rest) = a.client_request_id.strip_prefix("local-complete:") {
        return run.is_some_and(|r| rest.ends_with(&format!(":{}", r.run_id)));
    }
    run.is_none_or(|r| {
        r.start_exact
            && r.until_ms
                .is_none_or(|until| at_ms.is_some_and(|at| at < until))
    }) && a.text.lines().any(|line| {
        line.starts_with("Report") && (line.contains("]: completed") || line.contains("]: failed"))
    })
}

/// Whether a registered child's `child.reported` line is the result of `run`: the line names
/// this run (`childRunId`; the host writes one per run end, [crate::core::actor]). A line that
/// names no run (a restart's or a not-started settlement) is tied to `run` by its time only,
/// under the same rule as an `origin.report` ([is_final_report]). With no run known, every
/// line of the child counts.
pub(crate) fn is_child_report_of(
    r: &goat2_contracts::ChildReported,
    run: Option<&work_ledger::RunWatch>,
    at_ms: Option<i64>,
) -> bool {
    let Some(run) = run else {
        return true;
    };
    match &r.child_run_id {
        Some(id) => id.as_str() == run.run_id,
        None => {
            run.start_exact
                && run
                    .until_ms
                    .is_none_or(|until| at_ms.is_some_and(|at| at < until))
        }
    }
}

/// Whether the bot has the worker's result for `run`. A registered child (`parent`): the
/// `child.reported` line of exactly this run on the parent's log ([is_child_report_of]); being
/// off the parent's unreported list says nothing about which run reported. A launched thread
/// has no child registration: its result is a final report ([is_final_report]) from it on the
/// launcher's log, written at or after its run started. The log is read newest first, back to
/// the run's start and never below `checked` (lines an earlier call already searched); with no
/// start time known every line of the worker is searched. Returns whether it was seen and the
/// newest launcher seq searched.
fn report_seen(
    host: &Host,
    parent: &ThreadId,
    card: &ThreadCard,
    run: Option<&work_ledger::RunWatch>,
    checked: u64,
) -> (bool, u64) {
    let registered = card.parent.is_some();
    let since = run.and_then(|r| r.started_at_ms);
    let Some(newest) = host.store().last_seq(parent) else {
        return (false, checked);
    };
    let mut before = newest + 1;
    loop {
        let (lines, older) = match host.store().read_page(parent, before, REPORT_PAGE) {
            Ok(page) => page,
            Err(err) => {
                tracing::warn!(%parent, %err, "launcher log unreadable; worker report not seen");
                return (false, checked);
            }
        };
        let Some(first) = lines.first() else {
            return (false, newest);
        };
        before = first.seq;
        for line in lines.iter().rev() {
            if line.seq <= checked
                || since.is_some_and(|s| rfc3339_ms(&line.at).is_some_and(|at| at < s))
            {
                return (false, newest);
            }
            let at = rfc3339_ms(&line.at);
            let found = match &line.event {
                LogEvent::ChildReported(r) if registered => {
                    r.child_thread_id == card.id && is_child_report_of(r, run, at)
                }
                LogEvent::InputAccepted(a) if !registered => {
                    matches!(&a.from, InputSource::Child { thread_id } if thread_id == &card.id)
                        && is_final_report(a, run, at)
                }
                _ => false,
            };
            if found {
                return (true, newest);
            }
        }
        if !older {
            return (false, newest);
        }
    }
}

/// Open asks of the worker, as inbox item ids.
/// The worker's open asks, or None when its fold could not be read: the asks the ledger holds
/// then stay as they are (a read failure is never taken as the person's answer).
fn open_asks(host: &Host, card: &ThreadCard) -> Option<Vec<String>> {
    if card.open_asks == 0 {
        return Some(Vec::new());
    }
    let Some(f) = host.store().fold(&card.id) else {
        tracing::warn!(thread = %card.id, "bot watchdog: worker's asks not read");
        return None;
    };
    Some(
        f.open_requests
            .iter()
            .map(|r| super::decisions::item_id(&card.id, r))
            .collect(),
    )
}

/// Apply one card of a bot's worker to the ledger. Returns whether a notice was queued.
///
/// A card can stand for more than one change: the cards forwarder coalesces a thread's cards
/// when it falls behind, so a whole run may arrive as one idle card, or a new run's card may
/// hide the end of the one before, or one idle card may hide a stopped run and a whole run
/// after it. So a worker the ledger does not track, a tracked one whose run changed, and a
/// tracked running one whose card went idle are caught up from the log first ([catch_up]);
/// the card alone decides only when the log shows no run end at all.
pub fn observe(host: &Host, card: &ThreadCard, now_ms: i64) -> bool {
    let queued = observe_checked(host, card, now_ms).0;
    if worker_bot(host, card).is_some() {
        publish_rows(host);
    }
    queued
}

/// [observe], also answering whether its catch-up could read the log (false: nothing about
/// this card was decided; the retry does it).
fn observe_checked(host: &Host, card: &ThreadCard, now_ms: i64) -> (bool, bool) {
    if worker_bot(host, card).is_none() {
        return (false, true);
    }
    // Work on another machine is settled by its peer's reports, never by a card seen here.
    if work_ledger::with(host, |l| l.remote_host_of(&card.id).is_some()) {
        return (false, true);
    }
    let (entry, cursor_at) = work_ledger::with(host, |l| {
        let entry = l.entry_for_thread(&card.id).map(|e| {
            let run = e.run.as_ref().map(|r| r.run_id.clone());
            let since = e
                .run
                .as_ref()
                .and_then(|r| r.started_at_ms)
                .unwrap_or(e.last_progress_at_ms);
            (run, since, e.state)
        });
        (entry, l.card_cursor_at_ms)
    });
    let since = match (&entry, &card.active_run_id) {
        (None, _) => cursor_at,
        (Some((Some(run), since, _)), Some(now_run)) if run != &now_run.to_string() => Some(*since),
        // A tracked worker's idle card, whether its run was still running or already ended
        // and waiting for its report: runs may have come and gone behind it.
        (Some((_, since, WorkState::Running | WorkState::Ended)), None) => Some(*since),
        _ => None,
    };
    let mut queued = false;
    if let Some(since) = since {
        let Some(caught_up) = catch_up(host, card, since, now_ms) else {
            work_ledger::with(host, |l| l.catch_up_retry = true);
            // Not decided from the card alone: the entry stays as it is (its run, its state)
            // and the retry (reconcile) replays the log from the same point.
            return (false, false);
        };
        queued = caught_up;
    }
    (observe_seen(host, card, now_ms) || queued, true)
}

/// [observe] without the catch-up (the caller did it).
fn observe_seen(host: &Host, card: &ThreadCard, now_ms: i64) -> bool {
    let Some((bot, parent)) = worker_bot(host, card) else {
        return false;
    };
    let thread = &card.id;
    // A tracked worker's state and whether its entry saw a run: a worker the ledger admitted
    // and bound before its first run ([work_ledger::LaneHold]) shows idle cards that end
    // nothing until it runs (a run it finished unseen is caught up from its log).
    let tracked = work_ledger::with(host, |l| {
        l.entry_for_thread(thread)
            .map(|e| (e.state, e.run.is_some()))
    });
    let mut structural = false;
    let mut progressed = false;
    let mut queued = false;
    let waiting_limit = has_open_usage_limit(host, card);
    if card.active_run_id.is_some() {
        let machine = card.machine.as_ref().map(|m| m.node_id.clone());
        let asks = open_asks(host, card);
        work_ledger::with(host, |l| {
            match l.observe_worker(&bot, &card.title, thread, machine, now_ms) {
                Observed::Known => {
                    // Only a newer card version is progress (a card served again after a lag
                    // or a restart is not).
                    if l.note_card(thread, card.card_seq) {
                        progressed = l.progress(thread, now_ms);
                    }
                }
                Observed::Bound => {
                    structural = true;
                    l.note_card(thread, card.card_seq);
                }
                Observed::New { duplicate_of, .. } => {
                    structural = true;
                    l.note_card(thread, card.card_seq);
                    if let Some(existing_thread_id) = duplicate_of {
                        let notice = Notice::JoinedNote {
                            bot_id: bot.clone(),
                            work_key: work_ledger::normalize_work_key(&card.title),
                            thread_id: thread.clone(),
                            existing_thread_id,
                        };
                        queued |= enqueue(l, format!("bot-work:joined:{thread}"), notice);
                    }
                }
                Observed::StoppedAgain { until_ms } => {
                    // Tracked like any new worker (stall, asks, end, silent death); the bot is
                    // told, it decides whether to stop it.
                    structural = true;
                    l.note_card(thread, card.card_seq);
                    let notice = Notice::StoppedAgain {
                        bot_id: bot.clone(),
                        work_key: work_ledger::normalize_work_key(&card.title),
                        thread_id: thread.clone(),
                        until_ms,
                    };
                    queued |= enqueue(l, format!("bot-work:stopped-again:{thread}"), notice);
                }
            }
            structural |= match &asks {
                Some(asks) => l.sync_asks(thread, asks, now_ms),
                None => l.asks_unread(thread),
            };
            structural |= l.set_waiting_usage_limit(thread, waiting_limit, now_ms);
        });
        if let Some(run) = run_of(card) {
            // The run a launched worker's report must belong to (from the card, so a report
            // written before this card was processed still counts).
            let start = run.started_at_ms;
            structural |= work_ledger::with(host, |l| {
                if let Some(start) = start {
                    l.bound_older_runs(thread, start);
                }
                l.set_run(thread, run)
            });
        }
    } else if waiting_limit && card.latest_run_outcome != Some(LatestRunOutcome::StoppedByPerson) {
        // An idle worker holding an open `RequestKind::UsageLimit` is paused waiting for quota
        // reset: keep its lane occupied as `WorkState::Running` (`WaitingReset`) across run
        // failure and restart instead of settling it as ended.
        let machine = card.machine.as_ref().map(|m| m.node_id.clone());
        work_ledger::with(host, |l| {
            if tracked.is_none() {
                let _ = l.observe_worker(&bot, &card.title, thread, machine, now_ms);
                structural = true;
            }
            l.note_card(thread, card.card_seq);
            structural |= l.set_waiting_usage_limit(thread, true, now_ms);
        });
    } else if tracked == Some((WorkState::Running, true)) {
        structural = true;
        work_ledger::with(host, |l| {
            let run = l.entry_for_thread(thread).and_then(|e| e.run.clone());
            if let Some(run) = run {
                l.remember_run_end(thread, &run.run_id);
            }
        });
        if card.latest_run_outcome == Some(LatestRunOutcome::StoppedByPerson) {
            work_ledger::with(host, |l| {
                let key = l.entry_for_thread(thread).map(|e| e.work_key.clone());
                let promoted = key
                    .map(|k| l.stop_by_person(&bot, &k, Some(thread), now_ms))
                    .unwrap_or_default();
                for p in promoted {
                    enqueue_promotion(l, p, now_ms);
                    queued = true;
                }
            });
        } else {
            let (run, checked) = work_ledger::with(host, |l| {
                l.entry_for_thread(thread)
                    .map(|e| (e.run.clone(), e.report_checked_seq))
                    .unwrap_or_default()
            });
            let (reported, scanned) = report_seen(host, &parent, card, run.as_ref(), checked);
            work_ledger::with(host, |l| {
                l.set_report_checked(thread, scanned);
                if let Some(p) = l.ended(thread, reported, now_ms) {
                    enqueue_promotion(l, p, now_ms);
                    queued = true;
                }
            });
        }
    }
    if structural || queued {
        persist(host, true);
    } else if progressed {
        persist(host, false);
    }
    queued
}

/// A thread was deleted.
pub fn removed(host: &Host, thread: &ThreadId, now_ms: i64) {
    let changed = work_ledger::with(host, |l| {
        if l.entry_for_thread(thread).is_none() {
            return false;
        }
        if let Some(p) = l.removed(thread, now_ms) {
            enqueue_promotion(l, p, now_ms);
        }
        true
    });
    if changed {
        persist(host, true);
    }
    publish_rows(host);
}

/// Write the ledger after a decision; a progress-only change waits for the next tick.
fn persist(host: &Host, now: bool) {
    if now {
        if let Err(err) = work_ledger::save(host) {
            tracing::warn!(%err, "bot work ledger not written");
            host.inner
                .bot
                .state()
                .work
                .lock()
                .expect("work ledger")
                .dirty = true;
        }
    } else {
        host.inner
            .bot
            .state()
            .work
            .lock()
            .expect("work ledger")
            .dirty = true;
    }
}

/// How far before the supervisor's last look a missed run end may lie and still be caught up
/// (a card can be published a little after its `run.finished` line).
pub const CATCH_UP_SLACK_MS: i64 = 10 * 60_000;

/// The supervisor saw cards up to `card_seq` (written with the next tick). Held back while a
/// catch-up failed ([WorkLedger::catch_up_retry]): the next tick reconciles from the old cursor.
pub fn seen(host: &Host, card_seq: u64, now_ms: i64) {
    let moved = work_ledger::with(host, |l| {
        !l.catch_up_retry && l.advance_cursor(card_seq, now_ms)
    });
    if moved {
        persist(host, false);
    }
}

/// One finished run of a worker, from its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunEnd {
    pub(crate) run_id: String,
    pub(crate) at_ms: i64,
    pub(crate) started_at_ms: Option<i64>,
    pub(crate) by_person: bool,
    /// `started_at_ms` is the run's own `run.started` (false: inferred, [fill_starts]).
    pub(crate) start_exact: bool,
    /// True when this run opened a `RequestKind::UsageLimit` request (`usage_limit:<gen>:<run_id>`).
    pub(crate) usage_limited: bool,
}

/// Every run of `thread` that finished at or after `since_ms`, oldest first, each with its
/// `run.started` time: the log is read newest first, page by page, until it is past
/// `since_ms` and every run end found has its start (or the log begins). Err when a page
/// cannot be read.
fn run_ends_since(host: &Host, thread: &ThreadId, since_ms: i64) -> Result<Vec<RunEnd>, String> {
    #[cfg(test)]
    if FAIL_LOG_READS.lock().expect("fail reads").contains(thread) {
        return Err("injected read failure".to_owned());
    }
    let Some(last) = host.store().last_seq(thread) else {
        return Ok(Vec::new());
    };
    let mut before = last + 1;
    let mut ends: Vec<RunEnd> = Vec::new();
    let mut starts: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut usage_limited_runs: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    loop {
        let (lines, older) = host
            .store()
            .read_page(thread, before, REPORT_PAGE)
            .map_err(|e| e.to_string())?;
        let Some(first) = lines.first() else {
            break;
        };
        before = first.seq;
        let mut past_window = false;
        for line in lines.iter().rev() {
            let at = rfc3339_ms(&line.at);
            match &line.event {
                LogEvent::RunFinished(f) => match at {
                    Some(at) if at >= since_ms => ends.push(RunEnd {
                        run_id: f.run_id.to_string(),
                        at_ms: at,
                        started_at_ms: None,
                        by_person: f.stopped_by == Some(goat2_contracts::StoppedBy::Person),
                        start_exact: false,
                        usage_limited: false,
                    }),
                    _ => past_window = true,
                },
                LogEvent::RunStarted(s) => {
                    if let Some(at) = at {
                        starts.insert(s.run_id.to_string(), at);
                    }
                }
                LogEvent::RequestOpened(r)
                    if r.kind == goat2_contracts::RequestKind::UsageLimit =>
                {
                    if let Some(run_id) =
                        crate::core::actor::usage_limit::parse_usage_limit_run_id(&r.request_id)
                    {
                        usage_limited_runs.insert(run_id.to_string());
                    }
                }
                _ => {}
            }
            if at.is_some_and(|a| a < since_ms) {
                past_window = true;
            }
        }
        let all_started = ends.iter().all(|e| starts.contains_key(&e.run_id));
        if !older || (past_window && all_started) {
            break;
        }
    }
    ends.reverse();
    for end in &mut ends {
        end.usage_limited = usage_limited_runs.contains(&end.run_id);
    }
    fill_starts(&mut ends, &starts, since_ms);
    Ok(ends)
}

/// Give each run end (oldest first) its `run.started` time. A run whose start is gone (a
/// compacted log) is bounded by the end of the run before it, or by the window's start: a
/// report written after that counts for it, so it is still judged.
pub(crate) fn fill_starts(
    ends: &mut [RunEnd],
    starts: &std::collections::HashMap<String, i64>,
    since_ms: i64,
) {
    for i in 0..ends.len() {
        let exact = starts.get(&ends[i].run_id).copied();
        let start = exact.unwrap_or_else(|| {
            i.checked_sub(1)
                .map_or(since_ms, |before| ends[before].at_ms)
        });
        ends[i].started_at_ms = Some(start);
        ends[i].start_exact = exact.is_some();
    }
}

/// Tests: threads whose log reads fail ([run_ends_since]).
#[cfg(test)]
pub(crate) static FAIL_LOG_READS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<ThreadId>>,
> = std::sync::LazyLock::new(Default::default);

/// Runs of a worker the supervisor did not see end (the cards stream lagged, was reset, or
/// coalesced a whole run into one card): every person stop among them still blocks the work
/// (it ends the worker's live entry only when no later run of the worker followed it), and
/// every other run among them is checked for its own report (silent death), its window
/// closed by the start of the run after it, or of the run the card shows now. A newer run,
/// reported or running, never hides an older one. A tracked worker that is idle now ends its
/// live entry with its latest run; any other unreported run gets its own ended entry
/// ([WorkLedger::record_ended]). The run the card still shows as active is judged when it ends.
/// Run ends already handled are skipped ([WorkLedger::ended_runs]). Only runs that ended at or
/// after `since_ms - CATCH_UP_SLACK_MS` count. Returns whether a notice was queued, or None when
/// the log could not be read (the caller keeps its cursor and tries again).
fn catch_up(host: &Host, card: &ThreadCard, since_ms: i64, now_ms: i64) -> Option<bool> {
    let Some((bot, parent)) = worker_bot(host, card) else {
        return Some(false);
    };
    let ends = match run_ends_since(host, &card.id, since_ms - CATCH_UP_SLACK_MS) {
        Ok(ends) => ends,
        Err(err) => {
            tracing::warn!(thread = %card.id, %err, "worker log unreadable; catch-up retried");
            return None;
        }
    };
    let active = card.active_run_id.as_ref().map(ToString::to_string);
    // The run the card shows started after the last run end found (unless the log already
    // shows it ended: the card is older than the log).
    let active_start = run_of(card)
        .and_then(|r| r.started_at_ms)
        .filter(|_| !ends.iter().any(|e| Some(&e.run_id) == active.as_ref()));
    let latest_id = ends.last().map(|e| e.run_id.clone());
    let windows: Vec<Option<i64>> = (0..ends.len())
        .map(|i| {
            ends.get(i + 1)
                .map_or(active_start, |next| next.started_at_ms)
        })
        .collect();
    let fresh: Vec<(RunEnd, Option<i64>)> = work_ledger::with(host, |l| {
        ends.into_iter()
            .zip(windows)
            .filter(|(e, _)| !l.run_end_seen(&card.id, &e.run_id))
            .collect()
    });
    if fresh.is_empty() {
        return Some(false);
    }
    // Each run that ended without the person stopping it: did its own result reach the bot?
    let judged: Vec<(work_ledger::RunWatch, bool, u64, bool)> = fresh
        .iter()
        .filter(|(e, _)| !e.by_person && Some(&e.run_id) != active.as_ref())
        .map(|(e, until_ms)| {
            let watch = work_ledger::RunWatch {
                run_id: e.run_id.clone(),
                started_at_ms: e.started_at_ms,
                start_exact: e.start_exact,
                until_ms: *until_ms,
            };
            let (reported, scanned) = report_seen(host, &parent, card, Some(&watch), 0);
            (watch, reported, scanned, e.usage_limited)
        })
        .collect();
    let idle = card.active_run_id.is_none();
    let waiting_limit = has_open_usage_limit(host, card);
    let mut queued = false;
    work_ledger::with(host, |l| {
        for (e, _) in &fresh {
            l.remember_run_end(&card.id, &e.run_id);
            // Each later run bounds the earlier ones still waiting for their reports.
            if let Some(start) = e.started_at_ms {
                l.bound_older_runs(&card.id, start);
            }
            // The worker went on after the person's stop (a later run ended, or one runs now):
            // the stop blocks the work and the bot is told, but the lane stays the worker's;
            // its later run decides it.
            let went_on = Some(&e.run_id) != latest_id.as_ref()
                || active.as_ref().is_some_and(|a| a != &e.run_id);
            if e.by_person && went_on {
                let until_ms = l.block(&bot, &card.title, e.at_ms);
                let notice = Notice::StoppedAgain {
                    bot_id: bot.clone(),
                    work_key: work_ledger::normalize_work_key(&card.title),
                    thread_id: card.id.clone(),
                    until_ms,
                };
                let id = format!("bot-work:stopped-again:{}:{}", card.id, e.run_id);
                queued |= enqueue(l, id, notice);
            } else if e.by_person {
                for p in l.stop_by_person(&bot, &card.title, Some(&card.id), e.at_ms) {
                    enqueue_promotion(l, p, now_ms);
                    queued = true;
                }
            }
        }
        for (watch, reported, scanned, usage_limited) in judged {
            let latest = Some(&watch.run_id) == latest_id.as_ref();
            if latest && idle && waiting_limit {
                // Worker failed on a usage limit and is still waiting for reset: hold its lane
                // in `WorkState::Running` (`WaitingReset`) instead of settling as ended.
                if l.has_live(&card.id) {
                    l.set_run(&card.id, watch);
                    l.set_report_checked(&card.id, scanned);
                    l.set_waiting_usage_limit(&card.id, true, now_ms);
                }
            } else if latest && idle && l.has_live(&card.id) {
                // A tracked worker, idle now: its latest run's end decides its live entry (lane
                // freed, done or waiting for its report).
                l.set_run(&card.id, watch);
                l.set_report_checked(&card.id, scanned);
                if let Some(p) = l.ended(&card.id, reported, now_ms) {
                    enqueue_promotion(l, p, now_ms);
                    queued = true;
                }
            } else if !reported && !usage_limited {
                l.record_ended(&bot, &card.title, &card.id, watch, now_ms, scanned);
            }
        }
    });
    persist(host, true);
    Some(queued)
}

/// Bring the ledger in line with every card (host start, a lagged or reset cards stream, or a
/// catch-up to retry): tracked and running workers are observed (a card version already seen
/// is not progress) and every worker card that changed since the supervisor's last look is
/// caught up ([catch_up]). The cursor moves only when every catch-up could read its log. On
/// the very first start there is no last look: the cursor is set and history is left alone.
pub fn reconcile(host: &Host, now_ms: i64) {
    let head = host.store().card_head();
    let cards = host.store().cards();
    let (cursor, cursor_at) = work_ledger::with(host, |l| (l.card_cursor, l.card_cursor_at_ms));
    let tracked: Vec<ThreadId> = work_ledger::with(host, |l| {
        l.entries
            .iter()
            // A remote worker has no card here; its absence is not a deletion.
            .filter(|e| e.state == WorkState::Running && e.remote.is_none())
            .filter_map(|e| e.thread_id.clone())
            .collect()
    });
    for thread in tracked {
        if !cards.iter().any(|c| c.id == thread) {
            removed(host, &thread, now_ms);
        }
    }
    // A card that changed since the last look goes the live way (catch-up first, and nothing
    // decided when its log cannot be read); an unchanged one is only observed.
    let mut complete = true;
    for card in &cards {
        let changed = cursor.is_some_and(|c| card.card_seq > c) && cursor_at.is_some();
        if changed {
            complete &= observe_checked(host, card, now_ms).1;
        } else if card.active_run_id.is_some() || tracked_thread(host, &card.id) {
            observe_seen(host, card, now_ms);
        }
    }
    let max_seq = cards.iter().map(|c| c.card_seq).max().unwrap_or(0);
    work_ledger::with(host, |l| {
        l.catch_up_retry = !complete;
        if complete {
            l.advance_cursor(head.max(max_seq), now_ms);
        }
    });
    persist(host, true);
}

fn tracked_thread(host: &Host, thread: &ThreadId) -> bool {
    work_ledger::with(host, |l| l.entry_for_thread(thread).is_some())
}

/// One watchdog round at `now_ms`: settle reports that arrived, scan, queue the alerts and
/// write the ledger. Delivery is [flush].
pub fn tick(host: &Host, now_ms: i64) -> Vec<WatchdogAlert> {
    if work_ledger::with(host, |l| l.catch_up_retry) {
        reconcile(host, now_ms);
    }
    type Pending = (u64, ThreadId, Option<work_ledger::RunWatch>, u64);
    let ended: Vec<Pending> = work_ledger::with(host, |l| {
        l.entries
            .iter()
            .filter(|e| e.state == WorkState::Ended)
            .filter_map(|e| {
                e.thread_id
                    .clone()
                    .map(|t| (e.seq, t, e.run.clone(), e.report_checked_seq))
            })
            .collect()
    });
    // Each ended run is settled by its own report (a later run's report does not settle it).
    for (seq, thread, run, checked) in ended {
        let Some(card) = host.store().card(&thread) else {
            continue;
        };
        let Some((_, parent)) = worker_bot(host, &card) else {
            continue;
        };
        let (reported, scanned) = report_seen(host, &parent, &card, run.as_ref(), checked);
        work_ledger::with(host, |l| l.settle_ended(seq, reported, scanned));
    }
    release_unstarted(host, now_ms);
    let alerts = work_ledger::with(host, |l| {
        let alerts = scan(l, now_ms);
        for alert in &alerts {
            enqueue(
                l,
                alert.id(),
                Notice::Alert {
                    alert: alert.clone(),
                },
            );
        }
        l.prune(now_ms);
        alerts
    });
    let dirty = host
        .inner
        .bot
        .state()
        .work
        .lock()
        .expect("work ledger")
        .dirty;
    persist(host, dirty || !alerts.is_empty());
    publish_rows(host);
    alerts
}

/// A worker the ledger admitted and bound before its first input ([work_ledger::LaneHold]) keeps
/// its lane while any start of it is under way in this process (and a start dropped mid-send
/// keeps it until the worker's queue drained). One that is past the stall window, not starting,
/// with no input accepted and no run, can get its task from nowhere any more (a start from
/// before a restart died with its process): the lane is freed
/// ([work_ledger::release_if_never_started]).
fn release_unstarted(host: &Host, now_ms: i64) {
    let candidates: Vec<ThreadId> = work_ledger::with(host, |l| {
        let stall_ms = l.config.stall_ms;
        l.entries
            .iter()
            .filter(|e| {
                e.state == WorkState::Running
                    && e.remote.is_none()
                    && e.run.is_none()
                    && e.request_id.is_some()
                    && now_ms - e.started_at_ms.unwrap_or(e.requested_at_ms) >= stall_ms
            })
            .filter_map(|e| e.thread_id.clone())
            .collect()
    });
    for thread in candidates {
        let freed = work_ledger::release_if_never_started(host, &thread, now_ms, || {
            host.store()
                .card(&thread)
                .is_some_and(|c| c.active_run_id.is_none())
                && host
                    .store()
                    .fold(&thread)
                    .is_some_and(|f| f.counters.inputs == 0)
        });
        if freed {
            tracing::info!(%thread, "bot worker never got its task; its lane is freed");
        }
    }
}

/// Deliver the queued notices that are due at `now_ms`. A notice whose bot is gone or archived
/// is dropped; one that fails stays queued (and on disk) and is tried again at [retry_at].
pub async fn flush(host: &Host, now_ms: i64) {
    flush_with(host, now_ms, |o| async move { deliver(host, &o).await }).await;
}

/// [flush] through `send` (tests make delivery fail).
pub(crate) async fn flush_with<F, Fut>(host: &Host, now_ms: i64, mut send: F)
where
    F: FnMut(Outgoing) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let pending: Vec<Outgoing> = work_ledger::with(host, |l| {
        l.outbox
            .iter()
            .filter(|o| o.next_attempt_at_ms <= now_ms)
            .cloned()
            .collect()
    });
    if pending.is_empty() {
        return;
    }
    for o in pending {
        let id = o.id.clone();
        let result = send(o).await;
        work_ledger::with(host, |l| match result {
            Ok(()) => mark_sent(l, id),
            Err(err) => {
                let Some(q) = l.outbox.iter_mut().find(|q| q.id == id) else {
                    return;
                };
                q.attempts = q.attempts.saturating_add(1);
                q.next_attempt_at_ms = retry_at(now_ms, q.attempts);
                tracing::warn!(%id, attempts = q.attempts, %err, "bot work notice not delivered; will retry");
            }
        });
    }
    persist(host, true);
}

async fn deliver(host: &Host, o: &Outgoing) -> Result<(), String> {
    if let Notice::Alert {
        alert:
            WatchdogAlert::Stalled {
                bot_id,
                work_key,
                thread_id: Some(thread_id),
                run_id: Some(run_id),
                last_progress_at_ms,
                ..
            },
    } = &o.notice
    {
        return notify_stall(
            host,
            bot_id,
            work_key,
            thread_id,
            run_id,
            *last_progress_at_ms,
        );
    }
    if let Notice::Alert {
        alert: WatchdogAlert::OrphanedAsk {
            item_id, thread_id, ..
        },
    } = &o.notice
    {
        // Asked of the bot first and still unanswered: it goes to the person now. An item
        // without a route (or already escalated, or routed to another parent now) is the
        // person's already; any other failure (the route file not written) is retried.
        if let Some(route) = super::routing::route(host, item_id)
            && route.escalation.is_none()
        {
            let reason = format!(
                "No answer from the bot within the watchdog's limit; worker {thread_id} still waits."
            );
            match super::routing::escalate(host, item_id, &route.parent, "GOAT watchdog", &reason) {
                Ok(_) | Err("not_allowed") => {}
                Err(err) => return Err(format!("escalation of {item_id} failed: {err}")),
            }
        }
        return Ok(());
    }
    let Some(text) = bot_text(&o.notice) else {
        return Ok(());
    };
    let Some(bot) = host.bot(notice_bot(&o.notice)) else {
        return Ok(());
    };
    if bot.archived_at.is_some() {
        return Ok(());
    }
    let input = NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: o.id.clone(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
    };
    crate::core::commands::ask(host, &bot.session_thread_id, |tx| Msg::Input(input, tx))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Bot-thread lines searched for a stall notice already written (a retried delivery).
const STALL_DEDUPE_LINES: usize = 400;

/// GOAT 1 `stallDelivery` (`channelWorkerStall.ts:20-43`): the person is told on the origin
/// surface, here the bot's thread, as a `user.notified` notice (not an inbox item, not a wake of
/// the bot). Nothing is written when the bot is gone or archived, or when the ledger no longer
/// has this quiet stretch (the run ended or was replaced, or it made progress); a notice already
/// on the thread is not written again.
fn notify_stall(
    host: &Host,
    bot_id: &BotId,
    work_key: &str,
    thread_id: &ThreadId,
    run_id: &str,
    last_progress_at_ms: i64,
) -> Result<(), String> {
    let Some(bot) = host.bot(bot_id) else {
        return Ok(());
    };
    if bot.archived_at.is_some() {
        return Ok(());
    }
    let worker = host.store().card(thread_id);
    // The work's origin: the thread that started the worker (the bot's thread or one of its
    // conversations, e.g. Slack, whose user.notified lines go back to the person there).
    let origin = worker
        .as_ref()
        .and_then(|c| worker_bot(host, c))
        .map(|(_, parent)| parent)
        .unwrap_or_else(|| bot.session_thread_id.clone());
    let stall = WorkStall {
        thread_id: thread_id.clone(),
        run_id: RunId::new(run_id),
        last_activity_at: activity_text(last_progress_at_ms),
    };
    if let Some(last) = host.store().last_seq(&origin) {
        let (lines, _) = host
            .store()
            .read_page(&origin, last + 1, STALL_DEDUPE_LINES)
            .map_err(|e| e.to_string())?;
        let written = lines.iter().any(
            |l| matches!(&l.event, LogEvent::UserNotified(n) if n.stall.as_ref() == Some(&stall)),
        );
        if written {
            return Ok(());
        }
    }
    let title = worker
        .as_ref()
        .map(|c| c.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| work_key.to_owned());
    // Decided and written under the ledger lock, so the observer cannot record progress, an ask
    // or the run's end in between; a worker card newer than the one the ledger saw means activity
    // not observed yet, and the stretch is left to the observer.
    work_ledger::with(host, |l| {
        let unseen = worker.as_ref().map_or(0, |c| c.card_seq);
        let quiet = l.entry_for_thread(thread_id).is_some_and(|e| {
            e.state == WorkState::Running
                && e.stall_alerted
                && e.asks.is_empty()
                && e.last_progress_at_ms == last_progress_at_ms
                && e.last_card_seq >= unseen
                && e.run.as_ref().is_some_and(|r| r.run_id == run_id)
        });
        if !quiet {
            return Ok(());
        }
        host.append(
            &origin,
            vec![LogEvent::UserNotified(UserNotified {
                run_id: None,
                kind: NotifyKind::Notice,
                text: stall_text(&title, l.config.stall_ms),
                source: Some(NotificationSource::Watchdog),
                stall: Some(stall),
            })],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    })
}

/// `work_stall_wait`: the person waits on the stalled run `run_id` of worker `thread`. Its row
/// leaves "no progress" and that quiet stretch is not reported again (progress starts a new
/// one). False when no tracked worker is on that run.
pub fn stall_wait(host: &Host, thread: &ThreadId, run_id: &RunId, last_activity_at: &str) -> bool {
    let found = work_ledger::with(host, |l| {
        let current = l
            .entry_for_thread(thread)
            .map(|e| activity_text(e.last_progress_at_ms));
        if current.as_deref() != Some(last_activity_at) {
            return false;
        }
        l.stall_wait(thread, run_id.as_str())
    });
    if found {
        persist(host, true);
        publish_rows(host);
    }
    found
}

/// Whether the notice still names an unacknowledged stalled run and quiet stretch.
pub(crate) fn stall_can_stop(
    host: &Host,
    thread: &ThreadId,
    run_id: &RunId,
    last_activity_at: &str,
) -> bool {
    if !work_ledger::admission_on(host) {
        return false;
    }
    work_ledger::with(host, |l| {
        l.entry_for_thread(thread).is_some_and(|e| {
            e.state == WorkState::Running
                && e.stall_alerted
                && !e.stall_waited
                && e.run.as_ref().is_some_and(|r| r.run_id == run_id.as_str())
                && activity_text(e.last_progress_at_ms) == last_activity_at
        })
    })
}

/// Hook (host start): the supervisor, when the switch is on
/// ([crate::core::HostOptions::bot_watchdog]).
pub(crate) fn start(host: &Host) {
    if host.options().bot_watchdog {
        start_supervisor(host);
    }
}

/// Follow the cards stream and scan every [TICK].
pub(crate) fn start_supervisor(host: &Host) {
    use tokio::sync::broadcast::error::RecvError;

    use crate::api::CardUpdate;

    /// The supervisor's store reads (folds, log pages) and ledger writes run off the runtime.
    async fn blocking<T: Send + 'static>(
        host: &Host,
        f: impl FnOnce(&Host) -> T + Send + 'static,
    ) -> Option<T> {
        let host = host.clone();
        tokio::task::spawn_blocking(move || f(&host)).await.ok()
    }

    let h = host.clone();
    let mut rx = host.inner.cards_tx.subscribe();
    let task = tokio::spawn(async move {
        blocking(&h, |h| reconcile(h, now_ms())).await;
        flush(&h, now_ms()).await;
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        loop {
            tokio::select! {
                update = rx.recv() => match update {
                    Ok(CardUpdate::Changed(card)) => {
                        let queued = blocking(&h, move |h| {
                            let now = now_ms();
                            let queued = observe(h, &card, now);
                            seen(h, card.card_seq, now);
                            queued
                        })
                        .await;
                        if queued == Some(true) {
                            flush(&h, now_ms()).await;
                        }
                    }
                    Ok(CardUpdate::Removed { thread_id, card_seq }) => {
                        blocking(&h, move |h| {
                            let now = now_ms();
                            removed(h, &thread_id, now);
                            seen(h, card_seq, now);
                        })
                        .await;
                    }
                    // A worker's in-memory overlay changed (its run's provider wait): the same
                    // cardSeq, so nothing for the ledger, but its row may change (waiting_reset).
                    Ok(CardUpdate::Refreshed(card)) => {
                        blocking(&h, move |h| {
                            if worker_bot(h, &card).is_some() {
                                publish_rows(h);
                            }
                        })
                        .await;
                    }
                    // The broadcast dropped cards, or the store's forwarder lost its place
                    // across a reset: look at every card again.
                    Err(RecvError::Lagged(_)) | Ok(CardUpdate::Reset(_)) => {
                        blocking(&h, |h| reconcile(h, now_ms())).await;
                    }
                    Ok(_) => {}
                    Err(RecvError::Closed) => break,
                },
                _ = every.tick() => {
                    blocking(&h, |h| tick(h, now_ms())).await;
                    flush(&h, now_ms()).await;
                }
            }
        }
    });
    host.track(&task);
}

/// Hook (host shutdown): progress clocks reach the disk.
pub(crate) fn shutdown(host: &Host) {
    let dirty = host
        .inner
        .bot
        .state()
        .work
        .lock()
        .expect("work ledger")
        .dirty;
    if dirty && let Err(err) = work_ledger::save(host) {
        tracing::warn!(%err, "bot work ledger not written at shutdown");
    }
}

/// The bot's work rows (`list_bot_work`, `bot_work_changed`), oldest first: each ledger entry
/// of the bot with its state read from the ledger and its worker's card (PRD part7/multi-bot
/// "screens"). `no_progress` comes from the watchdog's stall (and leaves on Wait); `waiting_reset`
/// from an open usage-limit request or from the run waiting on a provider usage-limit retry (the
/// in-memory `providerWait`, with `resumeAt` when the provider named its reset time);
/// `waiting_for_you` from any other open request or ask.
pub fn work_rows(host: &Host, bot_id: &BotId) -> Vec<goat2_contracts::BotWorkRow> {
    use goat2_contracts::{BotWorkRow, BotWorkState, RequestKind};
    let entries: Vec<work_ledger::WorkEntry> = work_ledger::with(host, |l| {
        l.entries
            .iter()
            .filter(|e| &e.bot_id == bot_id)
            .cloned()
            .collect()
    });
    let here = crate::api::WsHost::this_machine(host).map(|m| m.name);
    entries
        .into_iter()
        .map(|e| {
            let card = e.thread_id.as_ref().and_then(|t| host.store().card(t));
            let (state, since_ms, since_text, resume_at) = match e.state {
                WorkState::Queued => (BotWorkState::Queued, e.requested_at_ms, None, None),
                WorkState::Ended => (
                    BotWorkState::Done,
                    e.ended_at_ms.unwrap_or(e.last_progress_at_ms),
                    None,
                    None,
                ),
                WorkState::Running if e.stall_alerted && !e.stall_waited => {
                    (BotWorkState::NoProgress, e.last_progress_at_ms, None, None)
                }
                WorkState::Running => {
                    let needs = card.as_ref().and_then(|c| c.needs_you.as_ref());
                    let started = e.started_at_ms.unwrap_or(e.requested_at_ms);
                    match needs {
                        Some(n) if n.kind == RequestKind::UsageLimit => {
                            let wait = e.thread_id.as_ref().and_then(|t| usage_limit_wait(host, t));
                            let req_info = e
                                .thread_id
                                .as_ref()
                                .and_then(|t| usage_limit_request_info(host, t));
                            let since = wait
                                .as_ref()
                                .map(|w| w.since.0.clone())
                                .or_else(|| {
                                    req_info.as_ref().and_then(|(opened, _)| opened.clone())
                                })
                                .or_else(|| card.as_ref().and_then(|c| c.needs_you_at.clone()));
                            let resume_at = wait
                                .and_then(|w| w.failure)
                                .and_then(|f| f.reset_at.flatten())
                                .or_else(|| req_info.and_then(|(_, expires)| expires));
                            (BotWorkState::WaitingReset, started, since, resume_at)
                        }
                        Some(_) => (
                            BotWorkState::WaitingForYou,
                            started,
                            card.as_ref().and_then(|c| c.needs_you_at.clone()),
                            None,
                        ),
                        None if !e.asks.is_empty() => {
                            let opened = e.asks.values().map(|a| a.opened_at_ms).min();
                            (
                                BotWorkState::WaitingForYou,
                                opened.unwrap_or(started),
                                None,
                                None,
                            )
                        }
                        None => {
                            match e.thread_id.as_ref().and_then(|t| usage_limit_wait(host, t)) {
                                Some(wait) => (
                                    BotWorkState::WaitingReset,
                                    started,
                                    Some(wait.since.0),
                                    wait.failure.and_then(|f| f.reset_at.flatten()),
                                ),
                                None if e.waiting_usage_limit => {
                                    let req_info = e
                                        .thread_id
                                        .as_ref()
                                        .and_then(|t| usage_limit_request_info(host, t));
                                    (
                                        BotWorkState::WaitingReset,
                                        started,
                                        req_info.as_ref().and_then(|(opened, _)| opened.clone()),
                                        req_info.and_then(|(_, expires)| expires),
                                    )
                                }
                                None => (BotWorkState::Working, started, None, None),
                            }
                        }
                    }
                }
            };
            BotWorkRow {
                work_key: e.work_key.clone(),
                thread_id: e.thread_id.clone(),
                title: card
                    .as_ref()
                    .map(|c| c.title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| e.work_key.clone()),
                state,
                since: since_text.unwrap_or_else(|| activity_text(since_ms)),
                machine: card
                    .as_ref()
                    .and_then(|c| c.machine.as_ref().map(|m| m.name.clone()))
                    .or_else(|| e.target_machine.clone())
                    .or_else(|| here.clone()),
                resume_at,
                deliverables: None,
            }
        })
        .collect()
}

/// True when `card` holds an open `RequestKind::UsageLimit` request (either as its newest
/// `needs_you` or underneath another open request in its fold).
fn has_open_usage_limit(host: &Host, card: &ThreadCard) -> bool {
    let Some(needs) = card.needs_you.as_ref() else {
        return false;
    };
    if needs.kind == goat2_contracts::RequestKind::UsageLimit {
        return true;
    }
    host.store().fold(&card.id).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|r| r.kind == goat2_contracts::RequestKind::UsageLimit)
    })
}

/// `(opened_at, expires_at)` of the active `RequestKind::UsageLimit` request on `thread`, if any.
fn usage_limit_request_info(
    host: &Host,
    thread: &ThreadId,
) -> Option<(Option<String>, Option<String>)> {
    let fold = host.store().fold(thread)?;
    let req = crate::core::actor::usage_limit::active_usage_limit_request(&fold.open_requests)?;
    Some((req.opened_at.clone(), req.expires_at.clone()))
}

/// The worker's run waits on a provider usage limit the engine is retrying (or the host gave up
/// on): the in-memory [goat2_contracts::ProviderWait] served on its card as `providerWait`.
fn usage_limit_wait(host: &Host, thread: &ThreadId) -> Option<goat2_contracts::ProviderWait> {
    use goat2_contracts::{ProviderFailureClass, ProviderWaitState};
    host.runtime_of(thread)?.provider_wait.filter(|wait| {
        matches!(
            wait.state,
            ProviderWaitState::Retrying | ProviderWaitState::Exhausted
        ) && wait
            .failure
            .as_ref()
            .is_some_and(|f| f.class == ProviderFailureClass::UsageLimit)
    })
}

/// Send `bot_work_changed` for every bot whose rows differ from the ones last sent (a bot whose
/// work left the ledger gets its empty list once).
pub(crate) fn publish_rows(host: &Host) {
    let mut bots: std::collections::BTreeSet<BotId> = work_ledger::with(host, |l| {
        l.entries.iter().map(|e| e.bot_id.clone()).collect()
    });
    let mut sent = host
        .inner
        .bot
        .state()
        .work_rows_sent
        .lock()
        .expect("work rows");
    bots.extend(sent.keys().cloned());
    for bot in bots {
        let rows = work_rows(host, &bot);
        if sent.get(&bot) == Some(&rows) {
            continue;
        }
        if rows.is_empty() {
            sent.remove(&bot);
        } else {
            sent.insert(bot.clone(), rows.clone());
        }
        let _ = host
            .inner
            .cards_tx
            .send(crate::api::CardUpdate::BotWorkChanged {
                bot_id: bot,
                rows: std::sync::Arc::new(rows),
            });
    }
}
