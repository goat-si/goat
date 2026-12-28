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

use goat2_contracts::{
    BotId, InputSource, LatestRunOutcome, LogEvent, NotificationSource, NotifyKind, RunId,
    ThreadCard, ThreadId, ThreadKind, UserNotified, WorkStall,
};

use super::work_ledger::{self, Observed, WorkState};
use crate::bot::HostBots as _;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// The pure scan and outbox live in goat2-host-ports; their items keep this path.
pub use goat2_host_ports::bot::watchdog::*;

mod catch_up;
pub(super) mod dismiss;
mod reports;
mod rows;
mod waiting;

#[cfg(any(test, feature = "test-support"))]
pub use catch_up::FAIL_LOG_READS;
use catch_up::catch_up;
#[cfg(any(test, feature = "test-support"))]
pub use catch_up::{RunEnd, fill_starts};
pub(crate) use dismiss::terminal_preparation;
pub use dismiss::{removed, work_dismissed};
pub(crate) use reports::is_child_report_of;
pub use reports::is_final_report;
use reports::{is_waiting_report, rfc3339_ms, run_of};
use rows::has_open_usage_limit;
pub(crate) use rows::publish_rows;
pub use rows::work_rows;
use waiting::{ReportSeen, extend_waiting, run_ends_held, waiting_until};

// --- On the host -----------------------------------------------------------------------------

/// Whether this host serves bot work rows (`host_status.botWorkLedger`, `list_bot_work`, rows on
/// cards answers): only while the watchdog runs. Switched off, a ledger saved by an earlier run is
/// never read for them (S5 review R2 P1).
pub(crate) fn serves_rows(host: &Host) -> bool {
    super::work_ledger::admission_on(host)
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

/// Whether the bot has the worker's result for `run`. A registered child (`parent`): the
/// `child.reported` line of exactly this run on the parent's log ([is_child_report_of]); being
/// off the parent's unreported list says nothing about which run reported. A launched thread
/// has no child registration: its result is a final report ([is_final_report]) from it on the
/// launcher's log, written at or after its run started. The log is read newest first, back to
/// the run's start and never below `checked` (lines an earlier call already searched); with no
/// start time known every line of the worker is searched. Returns whether it was seen and the
/// newest launcher seq searched, and the newest `progress` / `needs_input` report of the run
/// among the lines searched.
fn report_seen(
    host: &Host,
    parent: &ThreadId,
    card: &ThreadCard,
    run: Option<&work_ledger::RunWatch>,
    checked: u64,
) -> ReportSeen {
    let registered = card.parent.is_some();
    let since = run.and_then(|r| r.started_at_ms);
    let mut waiting_report_at_ms: Option<i64> = None;
    let seen = |reported: bool, scanned: u64, waiting: Option<i64>| ReportSeen {
        reported,
        scanned,
        waiting_report_at_ms: waiting,
    };
    let Some(newest) = host.store().last_seq(parent) else {
        return seen(false, checked, None);
    };
    let mut before = newest + 1;
    loop {
        let (lines, older) = match host.store().read_page(parent, before, REPORT_PAGE) {
            Ok(page) => page,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::watchdog", %parent, %err, "launcher log unreadable; worker report not seen");
                return seen(false, checked, None);
            }
        };
        let Some(first) = lines.first() else {
            return seen(false, newest, waiting_report_at_ms);
        };
        before = first.seq;
        for line in lines.iter().rev() {
            if line.seq <= checked
                || since.is_some_and(|s| rfc3339_ms(&line.at).is_some_and(|at| at < s))
            {
                return seen(false, newest, waiting_report_at_ms);
            }
            let at = rfc3339_ms(&line.at);
            let found = match &line.event {
                LogEvent::ChildReported(r) if registered => {
                    r.child_thread_id == card.id && is_child_report_of(r, run, at)
                }
                LogEvent::InputAccepted(a) if !registered => {
                    let from_worker = matches!(&a.from, InputSource::Child { thread_id } if thread_id == &card.id);
                    if from_worker
                        && waiting_report_at_ms.is_none()
                        && is_waiting_report(a, run, at)
                    {
                        // Newest first: the first one met is the newest.
                        waiting_report_at_ms = at;
                    }
                    from_worker && is_final_report(a, run, at)
                }
                _ => false,
            };
            if found {
                return seen(true, newest, waiting_report_at_ms);
            }
        }
        if !older {
            return seen(false, newest, waiting_report_at_ms);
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
        tracing::warn!(target: "goat2_host_core::bot::watchdog", thread = %card.id, "bot watchdog: worker's asks not read");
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
    // Archived, or its preparation failed for good: the work leaves the ledger (#5893).
    if dismiss::dismiss_card(host, card, now_ms) {
        persist(host, true);
        return false;
    }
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
    } else if tracked == Some((WorkState::Running, true)) && !goes_on(host, thread) {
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
                if let Some(key) = key {
                    l.stop_by_person(&bot, &key, Some(thread), now_ms);
                }
            });
        } else {
            let (run, checked) = work_ledger::with(host, |l| {
                l.entry_for_thread(thread)
                    .map(|e| (e.run.clone(), e.report_checked_seq))
                    .unwrap_or_default()
            });
            let seen = report_seen(host, &parent, card, run.as_ref(), checked);
            work_ledger::with(host, |l| {
                l.set_report_checked(thread, seen.scanned);
                l.ended(thread, seen.reported, now_ms);
            });
            if !seen.reported {
                // Judged at the run end, as it happens: did it end to wait (waiting.rs)?
                let completed = card.latest_run_outcome == Some(LatestRunOutcome::Completed);
                let until = waiting_until(
                    host,
                    thread,
                    completed,
                    false,
                    true,
                    seen.waiting_report_at_ms,
                    now_ms,
                );
                if let Some(until) = until {
                    let run_id = run.as_ref().map(|r| r.run_id.as_str());
                    work_ledger::with(host, |l| l.waiting(thread, run_id, until));
                }
            }
        }
    }
    if structural || queued {
        persist(host, true);
    } else if progressed {
        persist(host, false);
    }
    queued
}

/// Whether the worker's turn ended only because it moved to another account, where its work goes on.
fn goes_on(host: &Host, thread: &ThreadId) -> bool {
    use goat2_contracts::account_move::{is_continue_input, waits_to_continue};
    host.store().fold(thread).is_some_and(|fold| {
        waits_to_continue(&fold) || fold.active_run_input_ids.iter().any(is_continue_input)
    })
}

/// Write the ledger after a decision; a progress-only change waits for the next tick.
fn persist(host: &Host, now: bool) {
    if now {
        if let Err(err) = work_ledger::save(host) {
            tracing::warn!(target: "goat2_host_core::bot::watchdog", %err, "bot work ledger not written");
            host.bot_services()
                .work
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .dirty = true;
            host.bot_services().work_wake.notify_one();
        }
    } else {
        host.bot_services()
            .work
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .dirty = true;
        host.bot_services().work_wake.notify_one();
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

/// Bring the ledger in line with every card (host start, a lagged or reset cards stream, or a
/// catch-up to retry): tracked and running workers are observed (a card version already seen
/// is not progress) and every worker card that changed since the supervisor's last look is
/// caught up ([catch_up]). The cursor moves only when every catch-up could read its log. On
/// the very first start there is no last look: the cursor is set and history is left alone.
/// Work an earlier version left queued is released here, so it starts right after an update.
pub fn reconcile(host: &Host, now_ms: i64) {
    let bots = releasable_bots(host);
    work_ledger::with(host, |l| release_queued(l, now_ms, |b| bots.contains(b)));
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

/// The bots whose queued work may start now ([release_queued]): a notice can reach them
/// ([deliver]: registered, not archived) and no unfinished Hub transfer installs them, which
/// compares the ledger with what it wrote when it is resumed. Empty without queued work.
fn releasable_bots(host: &Host) -> std::collections::BTreeSet<BotId> {
    if !work_ledger::with(host, |l| {
        l.entries.iter().any(|e| e.state == WorkState::Queued)
    }) {
        return Default::default();
    }
    let installing = super::auto_hub::archive::unfinished_bots(host);
    host.bots_snapshot()
        .into_iter()
        .filter(|b| b.archived_at.is_none() && !installing.contains(&b.bot_id))
        .map(|b| b.bot_id)
        .collect()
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
    type Pending = (u64, ThreadId, Option<work_ledger::RunWatch>, u64, bool);
    let ended: Vec<Pending> = work_ledger::with(host, |l| {
        l.entries
            .iter()
            .filter(|e| e.state == WorkState::Ended)
            .filter_map(|e| {
                e.thread_id.clone().map(|t| {
                    let marked = e.waiting_until_ms.is_some();
                    (e.seq, t, e.run.clone(), e.report_checked_seq, marked)
                })
            })
            .collect()
    });
    // Each ended run is settled by its own report (a later run's report does not settle it).
    // One that ended to wait keeps waiting while its work is in flight (waiting.rs).
    for (seq, thread, run, checked, marked) in ended {
        let Some(card) = host.store().card(&thread) else {
            continue;
        };
        let Some((_, parent)) = worker_bot(host, &card) else {
            continue;
        };
        let seen = report_seen(host, &parent, &card, run.as_ref(), checked);
        work_ledger::with(host, |l| l.settle_ended(seq, seen.reported, seen.scanned));
        if seen.reported {
            continue;
        }
        // Only a run that ended to wait (judged at its end) keeps waiting; nothing found later
        // marks a run (a later report may be another run's, and the run may have failed).
        if marked && extend_waiting(host, seq, &thread, now_ms) {
            host.bot_services()
                .work
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .dirty = true;
        }
    }
    release_unstarted(host, now_ms);
    let bots = releasable_bots(host);
    let (alerts, released) = work_ledger::with(host, |l| {
        // Queued work can still come in from a Hub transfer written by an earlier version.
        let released = release_queued(l, now_ms, |b| bots.contains(b));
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
        (alerts, released)
    });
    let dirty = host
        .bot_services()
        .work
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .dirty;
    persist(host, dirty || released || !alerts.is_empty());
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
            tracing::info!(target: "goat2_host_core::bot::watchdog", %thread, "bot worker never got its task; its lane is freed");
        }
    }
}

/// Deliver the queued notices that are due at `now_ms`. A notice whose bot is gone or archived
/// is dropped; one that fails stays queued (and on disk) and is tried again at [retry_at].
pub async fn flush(host: &Host, now_ms: i64) {
    flush_with(host, now_ms, |o| async move { deliver(host, &o).await }).await;
}

/// [flush] through `send` (tests make delivery fail).
pub async fn flush_with<F, Fut>(host: &Host, now_ms: i64, mut send: F)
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
                tracing::warn!(target: "goat2_host_core::bot::watchdog", %id, attempts = q.attempts, %err, "bot work notice not delivered; will retry");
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
    if let Notice::Promoted { promotion } = &o.notice
        && !work_ledger::with(host, |l| unclaimed(l, promotion))
    {
        return Ok(());
    }
    let Some(text) = super::silent_recap::enrich_notice(host, &o.notice, bot_text(&o.notice))
    else {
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
        quoted_message: None,
        trigger: None,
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
                work: None,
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
pub fn stall_can_stop(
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

/// Follow the cards stream and scan every [TICK] while the work ledger holds work
/// ([work_ledger::has_work]); with none the tick is not armed (Perf-R8: an idle host never runs
/// it), and a ledger change ([work_ledger::with]) arms it again.
pub fn start_supervisor(host: &Host) {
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
    let mut rx = host.cards_tx().subscribe();
    let task = tokio::spawn(async move {
        blocking(&h, |h| reconcile(h, now_ms())).await;
        flush(&h, now_ms()).await;
        let mut tick_at: Option<tokio::time::Instant> = None;
        loop {
            // A short lock on the ledger the first reconcile above already loaded.
            let armed = work_ledger::has_work(&h);
            tick_at = armed.then(|| tick_at.unwrap_or_else(|| tokio::time::Instant::now() + TICK));
            let state = &h.bot_services();
            state
                .watchdog_armed
                .store(armed, std::sync::atomic::Ordering::Relaxed);
            state
                .watchdog_looks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
                    Ok(update @ (CardUpdate::Refreshed(_) | CardUpdate::RefreshedMany(_))) => {
                        blocking(&h, move |h| {
                            if update.cards().iter().any(|card| worker_bot(h, card).is_some()) {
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
                () = sleep_until_armed(tick_at), if tick_at.is_some() => {
                    tick_at = None;
                    h.bot_services()
                        .watchdog_ticks
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    blocking(&h, |h| tick(h, now_ms())).await;
                    flush(&h, now_ms()).await;
                }
                () = h.bot_services().work_wake.notified() => {}
            }
        }
    });
    host.track(&task);
}

/// Sleeps until an armed deadline; an unarmed one never fires (its select arm is also disabled).
async fn sleep_until_armed(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Ticks the supervisor ran since the host started (tests).
#[doc(hidden)]
pub fn ticks(host: &Host) -> u64 {
    host.bot_services()
        .watchdog_ticks
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// `(times the supervisor checked for work, whether its tick was armed at the last check)`
/// (tests).
#[doc(hidden)]
pub fn armed(host: &Host) -> (u64, bool) {
    let state = host.bot_services();
    (
        state
            .watchdog_looks
            .load(std::sync::atomic::Ordering::Relaxed),
        state
            .watchdog_armed
            .load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Hook (host shutdown): progress clocks reach the disk.
pub(crate) fn shutdown(host: &Host) {
    let dirty = host
        .bot_services()
        .work
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .dirty;
    if dirty && let Err(err) = work_ledger::save(host) {
        tracing::warn!(target: "goat2_host_core::bot::watchdog", %err, "bot work ledger not written at shutdown");
    }
}
