//! Watchdog over a bot's delegated work (Wave 3 S3b), on top of [super::work_ledger]: the pure
//! part. [scan] reads the ledger and the time and reports each alert once; [Notice] and
//! [Outgoing] are the persisted outbox the host delivers; [bot_text] words a notice for the bot.
//! The supervisor that follows the cards and delivers the outbox is goat2-host-core's
//! `bot::watchdog`, which re-exports every item here at its old path.
//! [expire_unstarted] gives up work that never got a worker (NEVER_STARTED).

use std::time::Duration;

use goat2_contracts::{BotId, ThreadId};
use serde::{Deserialize, Serialize};

use super::work_ledger::{Promotion, WorkEntry, WorkLedger, WorkState};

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

/// The task and joined notes of work that left the ledger without a worker ([expire_unstarted]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnstartedWork {
    pub task: String,
    #[serde(default)]
    pub notes: Vec<String>,
}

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
        /// Set when the work never got a worker and left the ledger ([expire_unstarted]): what it
        /// was, so the bot can ask for it again. A field and no alert kind of its own, because a
        /// version without it must still read the ledger file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unstarted: Option<UnstartedWork>,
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
            // Not the id of the "no progress" alert the same quiet stretch may have had before.
            Self::Stalled {
                seq,
                last_progress_at_ms,
                unstarted: Some(_),
                ..
            } => format!("bot-watchdog:unstarted:{seq}:{last_progress_at_ms}"),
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

/// Released pieces ([release_queued]) whose notice the bot has not got yet, by entry seq.
fn unannounced(l: &WorkLedger) -> Vec<u64> {
    (l.outbox.iter())
        .filter_map(|o| match &o.notice {
            Notice::Promoted { promotion } => Some(promotion.seq),
            _ => None,
        })
        .collect()
}

/// Work on this machine that got no worker within `stall_ms` leaves the ledger, and a notice gives
/// the bot its task back: released work the bot never started, and a start whose call died before
/// it made the worker ([WorkLedger::request] presumes it lost from then on too). Work that
/// `may_start` yet stays (the host knows which calls still run and what the bot has not read), and
/// so does released work the bot was not told about.
pub fn expire_unstarted(
    l: &mut WorkLedger,
    now_ms: i64,
    may_start: impl Fn(&WorkEntry) -> bool,
) -> Vec<WatchdogAlert> {
    let unannounced = unannounced(l);
    let stall_ms = l.config.stall_ms;
    let mut out = Vec::new();
    l.entries.retain(|e| {
        if e.state != WorkState::Running
            || e.thread_id.is_some()
            || e.remote.is_some()
            || now_ms - e.last_progress_at_ms < stall_ms
            || (e.request_id.is_none() && unannounced.contains(&e.seq))
            || may_start(e)
        {
            return true;
        }
        out.push(WatchdogAlert::Stalled {
            bot_id: e.bot_id.clone(),
            work_key: e.work_key.clone(),
            seq: e.seq,
            thread_id: None,
            last_progress_at_ms: e.last_progress_at_ms,
            run_id: None,
            unstarted: Some(UnstartedWork {
                task: e.task.clone(),
                notes: e.notes.clone(),
            }),
        });
        false
    });
    for alert in &out {
        let alert = alert.clone();
        enqueue(l, alert.id(), Notice::Alert { alert });
    }
    out
}

/// Report what is due at `now_ms`, each once. Silent deaths leave the ledger once reported;
/// remote work silent for `remote_silence_ms` leaves it at once.
pub fn scan(l: &mut WorkLedger, now_ms: i64) -> Vec<WatchdogAlert> {
    let cfg = l.config;
    let mut out = Vec::new();
    let mut silent_remote: Vec<u64> = Vec::new();
    let unannounced = unannounced(l);
    // A run that ended to wait on purpose is superseded once its worker went on: a run of it is
    // live, or a run that started after this one ended and is watched in its place. Run order
    // is by start time (entry seqs are allocation order, which a catch-up does not keep).
    let went_on = |e: &super::work_ledger::WorkEntry| {
        let Some(thread) = &e.thread_id else {
            return false;
        };
        let started = e.run.as_ref().and_then(|r| r.started_at_ms);
        l.entries.iter().any(|o| {
            o.seq != e.seq
                && o.thread_id.as_ref() == Some(thread)
                && match o.state {
                    WorkState::Queued | WorkState::Running => o.remote.is_none(),
                    WorkState::Ended => started.is_some_and(|s| {
                        o.run
                            .as_ref()
                            .and_then(|r| r.started_at_ms)
                            .is_some_and(|os| os > s)
                    }),
                }
        })
    };
    let superseded: Vec<u64> = l
        .entries
        .iter()
        .filter(|e| e.state == WorkState::Ended && e.waiting_until_ms.is_some() && went_on(e))
        .map(|e| e.seq)
        .collect();
    for e in &mut l.entries {
        // The bot cannot start such a piece before its notice, which carries the stored task: its
        // clocks start with the delivery, so it is neither expired nor called stalled before.
        if e.state == WorkState::Running
            && e.thread_id.is_none()
            && e.request_id.is_none()
            && unannounced.contains(&e.seq)
        {
            e.last_progress_at_ms = now_ms;
        }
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
                        unstarted: None,
                    });
                }
            }
            WorkState::Ended => {
                let waited = e.waiting_until_ms;
                if superseded.contains(&e.seq) {
                    continue;
                }
                let due = e
                    .ended_at_ms
                    .is_some_and(|at| now_ms - at >= cfg.silent_grace_ms)
                    && waited.is_none_or(|until| now_ms >= until);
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
    l.entries.retain(|e| {
        !(e.state == WorkState::Ended && (e.silent_alerted || superseded.contains(&e.seq)))
    });
    l.entries.retain(|e| !silent_remote.contains(&e.seq));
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

/// Start every piece of work an earlier version left queued behind its limit on a bot's lanes,
/// oldest first. Each becomes running work no call has claimed yet, so the bot's next request
/// for its key starts it, once ([WorkLedger::request]), and a notice tells the bot to make that
/// request. The notice's id comes from the entry alone: a release repeated after a crash wakes
/// the bot with the same clientRequestId. Work of a bot that is not `live` stays queued, because
/// its notice would be dropped or its Hub transfer is not finished. Returns whether anything was released.
pub fn release_queued(l: &mut WorkLedger, now_ms: i64, live: impl Fn(&BotId) -> bool) -> bool {
    let mut released: Vec<(String, Promotion)> = Vec::new();
    for e in &mut l.entries {
        if e.state != WorkState::Queued || !live(&e.bot_id) {
            continue;
        }
        e.state = WorkState::Running;
        e.started_at_ms = Some(now_ms);
        e.last_progress_at_ms = now_ms;
        e.request_id = None;
        let promotion = Promotion {
            seq: e.seq,
            bot_id: e.bot_id.clone(),
            work_key: e.work_key.clone(),
            task: e.task.clone(),
            notes: e.notes.clone(),
            target_machine: e.target_machine.clone(),
        };
        let id = format!("bot-work:promoted:{}:{}", e.seq, e.requested_at_ms);
        released.push((id, promotion));
    }
    released.sort_by_key(|(_, p)| p.seq);
    let any = !released.is_empty();
    for (id, promotion) in released {
        enqueue(l, id, Notice::Promoted { promotion });
    }
    any
}

/// Whether the released piece `p` still holds its lane: not started yet, or running. A call the bot
/// makes for it then starts it or joins its worker. Once it ended, a late notice would start the
/// work again.
pub fn still_running(l: &WorkLedger, p: &Promotion) -> bool {
    l.entries
        .iter()
        .any(|e| e.seq == p.seq && e.bot_id == p.bot_id && e.state == WorkState::Running)
}

/// Whether a notice that asks the bot to start work is out of date: the released piece ended, or
/// the work given up ([expire_unstarted]) was started again.
pub fn start_is_moot(l: &WorkLedger, notice: &Notice) -> bool {
    match notice {
        Notice::Promoted { promotion } => !still_running(l, promotion),
        Notice::Alert {
            alert:
                WatchdogAlert::Stalled {
                    bot_id,
                    work_key,
                    unstarted: Some(_),
                    ..
                },
        } => l.entries.iter().any(|e| {
            &e.bot_id == bot_id && &e.work_key == work_key && e.state == WorkState::Running
        }),
        _ => false,
    }
}

pub fn mark_sent(l: &mut WorkLedger, id: String) {
    l.outbox.retain(|o| o.id != id);
    l.sent.push(id);
    let over = l.sent.len().saturating_sub(SENT_MAX);
    l.sent.drain(..over);
}

pub fn clock_text(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| ms.to_string())
}

/// `lastActivityAt` of a stall (RFC 3339 with milliseconds, like GOAT 1's ISO times).
pub fn activity_text(ms: i64) -> String {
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

fn notes_text(notes: &[String]) -> String {
    notes
        .iter()
        .map(|note| format!("\nJoined note: {note}"))
        .collect()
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
                last_progress_at_ms,
                unstarted: Some(work),
                ..
            } => format!(
                "[GOAT watchdog: NEVER_STARTED] The work {} has had no worker since {}, so GOAT no longer tracks it as running. If it is still needed and you have not started it since, call task.create with title {}.\nTask: {}{}",
                json(work_key),
                clock_text(*last_progress_at_ms),
                json(work_key),
                work.task,
                notes_text(&work.notes)
            ),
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
                "[GOAT watchdog: REMOTE_SILENT] Your work {} on {} ({}) reported it was waiting on a person and sent nothing more since {}, so GOAT no longer tracks it as running. It may still be waiting there: check it with thread.status (host {}) before starting the same work again, then stop it or tell the person.",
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
                "[GOAT watchdog: REMOTE_SILENT] Your work {} on {} ({}) sent no report since {}, so GOAT no longer tracks it as running. It may still run there: check it with thread.status (host {}), then retry it, stop it or tell the person.",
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
                "[GOAT watchdog: REMOTE_SILENT] The work {} for {} was cleared to start at {} but never started, so GOAT dropped it. Call task.create again if it is still needed.",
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
            format!(
                "[GOAT work queue] This work was waiting and can start now: start {} with task.create, title {}{on}.\nTask: {}{}",
                json(&promotion.work_key),
                json(&promotion.work_key),
                promotion.task,
                notes_text(&promotion.notes)
            )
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

pub fn notice_bot(notice: &Notice) -> &BotId {
    match notice {
        Notice::Alert { alert } => alert.bot_id(),
        Notice::Promoted { promotion } => &promotion.bot_id,
        Notice::StoppedAgain { bot_id, .. } | Notice::JoinedNote { bot_id, .. } => bot_id,
    }
}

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

pub fn now_ms() -> i64 {
    goat2_host_kit::primitives::now_ms_i64()
}
