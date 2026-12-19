//! Runs of a worker that ended to wait on purpose (bug report 2026-12-18,
//! bot-host-noreply-harden): what the launcher's log says of one run ([ReportSeen]) and when such
//! a run is no silent death yet ([waiting_until], [WorkEntry::waiting_until_ms]).
//!
//! A launched worker that ends a completed run while work it handed on is still in flight gets
//! no completion wake for that run: `completion_gate` (goat2-host-core) holds it until the
//! worker goes idle and then sends only the newest run's. The evidence is always the run's own:
//! the gate's judgment of its `run.finished` line ([run_ends_held]), the
//! worker's own `progress` / `needs_input` report of that run, or, for a run end judged as it
//! happens without a log line, what is in flight now. A later run of the worker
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

/// Whether `worker` has work in flight now, the things that hold its completion wake back
/// (`completion_gate::thread_busy`, goat2-host-core): a child it started that has not reported, a
/// launch or dispatch of its own owing a result (also on another machine), an active goal, or
/// input it is going on with.
pub(super) fn hands_on_work(host: &Host, worker: &ThreadId) -> bool {
    goat2_host_core::mcp::remote_dispatch::completion_gate::thread_busy(host, worker)
}

/// For each completed run end of `thread` at log position `seqs[i]`: whether the completion gate
/// holds it back (its `gate_run_end` judgment, goat2-host-core): the thread had work in flight
/// then (`completion_gate::busy_in_lines`: a child unreported, an active goal, or input it went
/// straight on with; or a launch or dispatch of its own still owing a result at that point, also
/// on another machine), or, when that run end is the end of the log, has now ([hands_on_work]).
/// Such a run end never gets a completion wake of its own. The log is read once, and only when a
/// run end lies before its end; a log that cannot be read says nothing was in flight then.
pub(super) fn run_ends_held(host: &Host, thread: &ThreadId, seqs: &[u64]) -> Vec<bool> {
    use goat2_host_core::mcp::remote_dispatch::completion_gate::busy_in_lines;
    let last = host.store().last_seq(thread).unwrap_or(0);
    let lines = seqs
        .iter()
        .any(|seq| *seq < last)
        .then(|| host.store().read_after(thread, 0).ok())
        .flatten();
    seqs.iter()
        .map(|&seq| {
            if last <= seq {
                return hands_on_work(host, thread);
            }
            lines
                .as_deref()
                .is_some_and(|lines| busy_in_lines(lines, seq))
                || (lines.is_some()
                    && host
                        .mesh_state()
                        .remote_dispatch()
                        .awaits_results(host, thread, Some(seq)))
        })
        .collect()
}

/// Until when a run of `thread` that ended unreported is no silent death: None for an
/// ordinary run end, and for any run that did not complete (a failed or stopped run wakes its
/// launcher at once). `handed_on`: the gate held its end back (`run_ends_held`). `now`:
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
