//! Runs of a worker that ended to wait on purpose (bug report 2026-12-18,
//! bot-host-noreply-harden): what the launcher's log says of one run ([ReportSeen]) and when such
//! a run is no silent death yet ([waiting_until], [WorkEntry::waiting_until_ms]).
//!
//! A launched worker that ends a completed run while work it handed on is still in flight gets
//! no completion wake for that run: `completion_gate` (goat2-host-core) holds it until the
//! worker goes idle and then sends only the newest run's. The evidence is always the run's own:
//! children in flight at its `run.finished` line (its log), the worker's own `progress` /
//! `needs_input` report of that run, or, for a run whose end is judged as it happens (the
//! worker's newest run end, idle now), what is in flight now. A later run of the worker
//! supersedes such a run ([crate::bot::work_ledger::WorkLedger::waiting]).
//!
//! [WorkEntry::waiting_until_ms]: crate::bot::work_ledger::WorkEntry::waiting_until_ms

use super::*;

/// What [report_seen] found on the launcher's log for one run of a worker.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ReportSeen {
    /// The run's result reached the bot.
    pub(super) reported: bool,
    /// The newest launcher seq searched.
    pub(super) scanned: u64,
    /// When the newest `progress` / `needs_input` report of the run was written
    /// ([reports::is_waiting_report]), among the lines searched.
    pub(super) waiting_report_at_ms: Option<i64>,
}

/// Whether `worker` has work it handed on in flight now, the things that hold its completion
/// wake back (`completion_gate::thread_busy` in goat2-host-core): a child it started that has
/// not reported, an active goal, or a thread it launched that is still at work.
pub(super) fn hands_on_work(host: &Host, worker: &ThreadId) -> bool {
    if host
        .store()
        .fold(worker)
        .is_some_and(|f| !f.running_child_ids.is_empty())
    {
        return true;
    }
    if host.store().card(worker).is_some_and(|c| {
        c.goal
            .as_ref()
            .is_some_and(|g| g.status == goat2_contracts::ProviderGoalStatus::Active)
    }) {
        return true;
    }
    let at_work = |card: &ThreadCard| {
        card.active_run_id.is_some()
            || host
                .runtime_of(&card.id)
                .is_some_and(|rt| rt.active_run.is_some())
            || matches!(
                card.status,
                goat2_contracts::ThreadStatus::Queued
                    | goat2_contracts::ThreadStatus::Running
                    | goat2_contracts::ThreadStatus::NeedsYou
            )
    };
    host.store().cards().iter().any(|card| {
        card.parent.is_none()
            && &card.id != worker
            && card.launched_by.is_some()
            && super::super::routing::parent_thread_id(host, card).as_ref() == Some(worker)
            && at_work(card)
    })
}

/// Until when a run of `thread` that ended unreported is no silent death: None for an
/// ordinary run end, and for any run that did not complete (a failed or stopped run wakes its
/// launcher at once). `handed_on`: children were in flight at its end (from the log). `now`:
/// its end is judged as it happens, so what is in flight now counts. In flight: the silent-death
/// grace from `now_ms` (moved on by [extend_waiting] while it lasts); a `progress` /
/// `needs_input` report at `report_at`: the stall window from it.
pub(super) fn waiting_until(
    host: &Host,
    thread: &ThreadId,
    completed: bool,
    handed_on: bool,
    now: bool,
    report_at: Option<i64>,
    now_ms: i64,
) -> Option<i64> {
    if !completed {
        return None;
    }
    let (grace, stall) = work_ledger::with(host, |l| (l.config.silent_grace_ms, l.config.stall_ms));
    let busy = handed_on || (now && hands_on_work(host, thread));
    busy.then_some(now_ms + grace)
        .max(report_at.map(|at| at + stall))
}

/// A tick: a run already marked waiting whose worker is idle and still has work in flight keeps
/// waiting (the silent-death grace from `now_ms`). An unmarked run is never marked here: what is
/// in flight now says nothing of an older run's end. Returns whether the ledger changed.
pub(super) fn extend_waiting(host: &Host, seq: u64, thread: &ThreadId, now_ms: i64) -> bool {
    let marked = work_ledger::with(host, |l| {
        l.entries
            .iter()
            .any(|e| e.seq == seq && e.waiting_until_ms.is_some())
            && !l.has_live(thread)
    });
    if !marked || !hands_on_work(host, thread) {
        return false;
    }
    work_ledger::with(host, |l| {
        let until = now_ms + l.config.silent_grace_ms;
        l.extend_waiting(seq, until)
    })
}
