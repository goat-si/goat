//! Catching up on run ends the supervisor missed (a lagged or reset cards stream, a restart):
//! each worker's log is read back to the last look ([super::reconcile]).

use super::*;

/// One finished run of a worker, from its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd {
    pub run_id: String,
    pub at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub by_person: bool,
    /// `started_at_ms` is the run's own `run.started` (false: inferred, [fill_starts]).
    pub start_exact: bool,
    /// True when this run opened a `RequestKind::UsageLimit` request (`usage_limit:<gen>:<run_id>`).
    pub usage_limited: bool,
    /// The run completed (not failed, stopped or interrupted).
    pub completed: bool,
    /// Children the worker started were in flight at this run's end (its log: started before
    /// the `run.finished` line and not reported before it), so it ended to wait for them.
    pub handed_on: bool,
}

/// Whether a child of the worker was in flight at log position `end_seq`: `events` are the
/// worker's `child.started` (true) and `child.reported` (false) lines read, by seq; `running` the
/// children unreported now. A child with no line before `end_seq` was in flight then when its
/// first line after it is a report, or, with none, when it is unreported now.
fn children_in_flight_at(
    events: &[(u64, ThreadId, bool)],
    running: &[ThreadId],
    end_seq: u64,
) -> bool {
    let ids: std::collections::HashSet<&ThreadId> =
        events.iter().map(|e| &e.1).chain(running.iter()).collect();
    ids.into_iter().any(|child| {
        let mine = || events.iter().filter(move |e| &e.1 == child);
        match mine().filter(|e| e.0 < end_seq).last() {
            Some(&(_, _, started)) => started,
            None => match mine().find(|e| e.0 > end_seq) {
                Some(&(_, _, started)) => !started,
                None => running.contains(child),
            },
        }
    })
}

/// Every run of `thread` that finished at or after `since_ms`, oldest first, each with its
/// `run.started` time: the log is read newest first, page by page, until it is past
/// `since_ms` and every run end found has its start (or the log begins). Err when a page
/// cannot be read.
fn run_ends_since(host: &Host, thread: &ThreadId, since_ms: i64) -> Result<Vec<RunEnd>, String> {
    #[cfg(any(test, feature = "test-support"))]
    if FAIL_LOG_READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(thread)
    {
        return Err("injected read failure".to_owned());
    }
    let Some(last) = host.store().last_seq(thread) else {
        return Ok(Vec::new());
    };
    let mut before = last + 1;
    let mut ends: Vec<RunEnd> = Vec::new();
    // The `run.finished` seq of each end in `ends`, and the worker's child lines read.
    let mut end_seqs: Vec<u64> = Vec::new();
    let mut child_lines: Vec<(u64, ThreadId, bool)> = Vec::new();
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
                    Some(at) if at >= since_ms => {
                        end_seqs.push(line.seq);
                        ends.push(RunEnd {
                            run_id: f.run_id.to_string(),
                            at_ms: at,
                            started_at_ms: None,
                            by_person: f.stopped_by == Some(goat2_contracts::StoppedBy::Person),
                            start_exact: false,
                            usage_limited: false,
                            completed: f.outcome == goat2_contracts::RunOutcome::Completed,
                            handed_on: false,
                        });
                    }
                    _ => past_window = true,
                },
                LogEvent::ChildStarted(c) => {
                    child_lines.push((line.seq, c.child_thread_id.clone(), true));
                }
                LogEvent::ChildReported(c) => {
                    child_lines.push((line.seq, c.child_thread_id.clone(), false));
                }
                LogEvent::RunStarted(s) => {
                    if let Some(at) = at {
                        starts.insert(s.run_id.to_string(), at);
                    }
                }
                LogEvent::RequestOpened(r)
                    if r.kind == goat2_contracts::RequestKind::UsageLimit =>
                {
                    if let Some(run_id) =
                        goat2_host_ports::core::usage_limit::parse_usage_limit_run_id(&r.request_id)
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
    if !child_lines.is_empty()
        || host
            .store()
            .fold(thread)
            .is_some_and(|f| !f.running_child_ids.is_empty())
    {
        child_lines.sort_by_key(|e| e.0);
        let running = host
            .store()
            .fold(thread)
            .map(|f| f.running_child_ids)
            .unwrap_or_default();
        for (end, seq) in ends.iter_mut().zip(&end_seqs) {
            end.handed_on = children_in_flight_at(&child_lines, &running, *seq);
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
pub fn fill_starts(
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
#[cfg(any(test, feature = "test-support"))]
pub static FAIL_LOG_READS: std::sync::LazyLock<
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
pub(super) fn catch_up(host: &Host, card: &ThreadCard, since_ms: i64, now_ms: i64) -> Option<bool> {
    let Some((bot, parent)) = worker_bot(host, card) else {
        return Some(false);
    };
    let ends = match run_ends_since(host, &card.id, since_ms - CATCH_UP_SLACK_MS) {
        Ok(ends) => ends,
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::watchdog::catch_up", thread = %card.id, %err, "worker log unreadable; catch-up retried");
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
    let idle = card.active_run_id.is_none();
    // Each run that ended without the person stopping it: did its own result reach the bot?
    // And, when it did not, did it end to wait (waiting.rs), and did the worker go on since?
    struct Judged {
        watch: work_ledger::RunWatch,
        reported: bool,
        scanned: u64,
        usage_limited: bool,
        waiting_until: Option<i64>,
        went_on: bool,
    }
    let judged: Vec<Judged> = fresh
        .iter()
        .filter(|(e, _)| !e.by_person && Some(&e.run_id) != active.as_ref())
        .map(|(e, until_ms)| {
            let watch = work_ledger::RunWatch {
                run_id: e.run_id.clone(),
                started_at_ms: e.started_at_ms,
                start_exact: e.start_exact,
                until_ms: *until_ms,
            };
            let seen = report_seen(host, &parent, card, Some(&watch), 0);
            let latest = Some(&e.run_id) == latest_id.as_ref();
            let went_on = !latest || active.is_some();
            let waiting_until = waiting_until(
                host,
                &card.id,
                e.completed,
                e.handed_on,
                latest && idle,
                seen.waiting_report_at_ms,
                now_ms,
            );
            Judged {
                watch,
                reported: seen.reported,
                scanned: seen.scanned,
                usage_limited: e.usage_limited,
                waiting_until,
                went_on,
            }
        })
        .collect();
    let waiting_limit = has_open_usage_limit(host, card);
    let mut queued = false;
    work_ledger::with(host, |l| {
        for (e, _) in &fresh {
            l.remember_run_end(&card.id, &e.run_id);
            // Each later run bounds the earlier ones still waiting for their reports.
            if let Some(start) = e.started_at_ms {
                l.bound_older_runs(&card.id, start);
                // ...and supersedes the earlier ones that ended to wait (waiting.rs).
                l.supersede_waiting(&card.id, start);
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
        for Judged {
            watch,
            reported,
            scanned,
            usage_limited,
            waiting_until,
            went_on,
        } in judged
        {
            let latest = Some(&watch.run_id) == latest_id.as_ref();
            let run_id = watch.run_id.clone();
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
                if waiting_until.is_some() && went_on {
                    // It ended to wait and the worker went on: its result is a later run's.
                    continue;
                }
                l.record_ended(&bot, &card.title, &card.id, watch, now_ms, scanned);
            }
            if !reported && let Some(until) = waiting_until {
                l.waiting(&card.id, Some(&run_id), until);
            }
        }
    });
    persist(host, true);
    Some(queued)
}
