//! Which launcher or parent log lines are a worker's result for one run (split from watchdog.rs).

use super::*;

pub(super) fn rfc3339_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// The run a running card shows ([work_ledger::RunWatch]).
pub(super) fn run_of(card: &ThreadCard) -> Option<work_ledger::RunWatch> {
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
/// <status>` ([goat2_host_core::mcp::remote_dispatch::frame_remote_report_block]); the summary below it
/// is quoted, so it cannot start a header line. An `origin.report` names no run: it is tied to
/// `run` only by its time, so it counts only when the run's start is exact
/// ([work_ledger::RunWatch::start_exact]) and it was written (`at_ms`) before the worker's next
/// run started ([work_ledger::RunWatch::until_ms]); otherwise only the run-id wake does.
pub fn is_final_report(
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

/// Whether a launcher input is the worker's own `origin.report` with status `progress` or
/// `needs_input` for `run` (tied to it by time, as [is_final_report]): no result, but the worker
/// said it goes on waiting, so the run's end is no silent death yet
/// ([work_ledger::WorkEntry::waiting_until_ms]).
pub(super) fn is_waiting_report(
    a: &goat2_contracts::InputAccepted,
    run: Option<&work_ledger::RunWatch>,
    at_ms: Option<i64>,
) -> bool {
    if a.client_request_id.starts_with("local-complete:") {
        return false;
    }
    // A local report names the run that wrote it (`local-report:<corr>:run:<runId>:key:..` /
    // `..:seq:..`, origin_report.rs); an older one without it is tied to `run` by time.
    let named_run = a
        .client_request_id
        .strip_prefix("local-report:")
        .and_then(|rest| rest.split_once(":run:"))
        .and_then(|(_, tail)| tail.split_once(':'))
        .map(|(run_id, _)| run_id);
    let of_run = match (named_run, run) {
        (Some(named), Some(r)) => named == r.run_id,
        (Some(_), None) => true,
        (None, _) => run.is_none_or(|r| {
            r.start_exact
                && r.until_ms
                    .is_none_or(|until| at_ms.is_some_and(|at| at < until))
        }),
    };
    of_run
        && a.text.lines().any(|line| {
            line.starts_with("Report")
                && (line.contains("]: progress") || line.contains("]: needs_input"))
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
