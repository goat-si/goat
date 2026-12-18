//! Runs of a worker that ended to wait on purpose (bug report 2026-12-18,
//! bot-host-noreply-harden): what the launcher's log says of one run ([ReportSeen]) and the marks
//! that keep such a run from being reported as a silent death while it waits ([note_waiting]).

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

/// The ledger's stall window: how long a worker that said it goes on waiting
/// (`progress` / `needs_input`) is given before its silent end is reported.
pub(super) fn stall_ms(host: &Host) -> i64 {
    work_ledger::with(host, |l| l.config.stall_ms)
}

/// Whether `worker` ended a run to wait for work it handed on that is still in flight, the
/// same things that hold its completion wake back (`completion_gate::thread_busy` in
/// goat2-host-core): a child it started that has not reported, an active goal, or a thread it
/// launched that is still at work. Its result comes from a later run, so its run end is no
/// silent death (bug report 2026-12-18: SILENT_DEATH woke the bot for every run of a worker that
/// waited on its own children).
fn hands_on_work(host: &Host, worker: &ThreadId) -> bool {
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
        host.runtime_of(&card.id)
            .is_some_and(|rt| rt.active_run.is_some())
            || card.active_run_id.is_some()
            || matches!(
                card.status,
                goat2_contracts::ThreadStatus::Queued
                    | goat2_contracts::ThreadStatus::Running
                    | goat2_contracts::ThreadStatus::NeedsYou
            )
    };
    host.store().cards().iter().any(|card| {
        &card.id != worker
            && card.parent.is_none()
            && super::routing::parent_thread_id(host, card).as_ref() == Some(worker)
            && at_work(card)
    })
}

/// Mark the worker's ended run `run_id` (every ended run when None) as waiting on purpose
/// ([work_ledger::WorkEntry::waiting_until_ms]): while it hands work on, for the silent-death
/// grace from now; after a `progress` / `needs_input` report, for the stall window from it.
/// Returns whether the ledger changed.
pub(super) fn note_waiting(
    host: &Host,
    thread: &ThreadId,
    run_id: Option<&str>,
    waiting_report_at_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    let busy = hands_on_work(host, thread);
    let stall = stall_ms(host);
    work_ledger::with(host, |l| {
        let mut changed = false;
        if busy {
            changed |= l.waiting(thread, run_id, now_ms + l.config.silent_grace_ms);
        }
        if let Some(at) = waiting_report_at_ms {
            changed |= l.waiting(thread, run_id, at + stall);
        }
        changed
    })
}
