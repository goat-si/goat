//! Pure rules of a thread's usage-limit request (`RequestKind::UsageLimit`): its ids, the retry
//! inputs that replay a limited run, which open request counts, and when a request whose reset is
//! unknown is looked at again (goat-si/goat#5084). The host actor applies them
//! (goat2-host-core `core/actor/usage_limit.rs`).

use goat2_contracts::{
    InputId, LogEvent, LogLine, ProviderUsageWindow, RequestId, RequestKind, RequestOpened,
    RequestOutcome, RequestResolved, RunId, RunOutcome,
};

use crate::thread_rules::parse_ms;

pub const USAGE_LIMIT_REQ_PREFIX: &str = "usage_limit:";
pub use goat2_contracts::account_move::RETRY_INPUT_PREFIX;
pub const DEFAULT_USAGE_LIMIT_SUMMARY: &str = "Usage limit reached.";
/// `RequestOpened.context` of a usage limit whose reset the provider did not name: its
/// `expires_at` is GOAT's next look, never a reset time (no snooze, no `resumeAt`). Durable in
/// the log, so the distinction survives a restart (goat-si/goat#5084).
pub const USAGE_LIMIT_RESET_UNKNOWN_CONTEXT: &str =
    "The provider did not say when this limit resets; GOAT checks again at the time shown.";
/// How many times the first recheck the longest wait before looking again at a usage limit with an
/// unknown reset is (with the default first look of five minutes: one hour).
const USAGE_LIMIT_RECHECK_MAX_STEPS: i64 = 12;

/// The wait before the `streak`-th consecutive look at a usage limit with an unknown reset: the
/// first look (`HostOptions::usage_limit_recheck`, `base_ms`) doubled per further run that hits
/// one with no completed run between, at most [USAGE_LIMIT_RECHECK_MAX_STEPS] times the first.
/// The streak lives in memory: a restart starts again from the first look.
pub fn usage_limit_recheck_ms(base_ms: i64, streak: u32) -> i64 {
    let base_ms = base_ms.max(1);
    base_ms
        .saturating_mul(1_i64 << streak.min(10))
        .min(base_ms.saturating_mul(USAGE_LIMIT_RECHECK_MAX_STEPS))
}

/// True when `req`'s reset is unknown: GOAT's own next look (the marker context), or no expiry at
/// all (a request an older build wrote).
pub fn usage_limit_reset_unknown(req: &RequestOpened) -> bool {
    req.expires_at.is_none() || req.context.as_deref() == Some(USAGE_LIMIT_RESET_UNKNOWN_CONTEXT)
}

/// When auto-resume may look at `req`: its expiry, or for a request an older build wrote without
/// one, the first recheck (`base_ms`) after it opened (at once when that time is unknown). None
/// when its expiry does not parse.
pub fn usage_limit_due_ms(req: &RequestOpened, base_ms: i64) -> Option<i64> {
    match req.expires_at.as_deref() {
        Some(at) => parse_ms(at),
        None => Some(
            req.opened_at
                .as_deref()
                .and_then(parse_ms)
                .map_or(0, |at| at.saturating_add(base_ms)),
        ),
    }
}

/// Parse `(generation, origin_run_id)` from a run-scoped `usage_limit:<gen>:<run_id>` id.
/// Session-level (`usage_limit:session:...`) and unrelated ids return `None`.
pub fn parse_usage_limit_request_id(request_id: &RequestId) -> Option<(u32, RunId)> {
    let rest = request_id.as_str().strip_prefix(USAGE_LIMIT_REQ_PREFIX)?;
    let (gen_str, run_str) = rest.split_once(':')?;
    let generation: u32 = gen_str.parse().ok()?;
    (!run_str.is_empty()).then(|| (generation, RunId::new(run_str)))
}

/// Originating run id encoded in a `RequestKind::UsageLimit` request id, if any.
pub fn parse_usage_limit_run_id(request_id: &RequestId) -> Option<RunId> {
    parse_usage_limit_request_id(request_id).map(|(_, run_id)| run_id)
}

/// Latest run only, provided its recorded finish is failed.
pub fn latest_failed_run(lines: &[LogLine]) -> Option<RunId> {
    let run = lines.iter().rev().find_map(|line| match &line.event {
        LogEvent::RunStarted(run) => Some(&run.run_id),
        _ => None,
    })?;
    lines
        .iter()
        .rev()
        .find_map(|line| match &line.event {
            LogEvent::RunFinished(done) if &done.run_id == run => Some(done),
            _ => None,
        })
        .filter(|done| done.outcome == RunOutcome::Failed)
        .map(|_| run.clone())
}

/// Whether the log records a run-scoped usage limit for this run, even if it was closed.
pub fn recorded_usage_limit_for(lines: &[LogLine], run: &RunId) -> bool {
    lines.iter().any(|line| {
        matches!(&line.event,
        LogEvent::RequestOpened(request) if request.kind == RequestKind::UsageLimit
            && parse_usage_limit_run_id(&request.request_id).as_ref() == Some(run))
    })
}

/// Persist a run-scoped hold before replaying a session or already-closed limit. The new
/// request precedes withdrawals so every log prefix still has a recovery trigger.
pub fn retry_guard_events(
    lines: &[LogLine],
    open: &[RequestOpened],
    run: &RunId,
) -> Option<Vec<LogEvent>> {
    if open.iter().any(|r| {
        r.kind == RequestKind::UsageLimit
            && parse_usage_limit_run_id(&r.request_id).as_ref() == Some(run)
    }) {
        return Some(vec![]);
    }
    let generation = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::RequestOpened(r) => {
                parse_usage_limit_request_id(&r.request_id).map(|(g, _)| g)
            }
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .checked_add(1)?;
    let previous = active_usage_limit_request(open).or_else(|| {
        lines.iter().rev().find_map(|line| match &line.event {
            LogEvent::RequestOpened(r)
                if r.kind == RequestKind::UsageLimit
                    && parse_usage_limit_run_id(&r.request_id).as_ref() == Some(run) =>
            {
                Some(r)
            }
            _ => None,
        })
    });
    let summary = previous.map_or_else(
        || DEFAULT_USAGE_LIMIT_SUMMARY.to_owned(),
        |r| r.summary.clone(),
    );
    let expiry = previous.and_then(|r| r.expires_at.clone());
    let context = if active_usage_limit_request(open).is_some() {
        previous.and_then(|r| r.context.clone())
    } else {
        Some(USAGE_LIMIT_RESET_UNKNOWN_CONTEXT.to_owned())
    };
    let mut events = vec![LogEvent::RequestOpened(usage_limit_request_opened(
        RequestId::new(format!("{USAGE_LIMIT_REQ_PREFIX}{generation}:{run}")),
        summary,
        expiry,
        context,
    ))];
    events.extend(
        open.iter()
            .filter(|r| r.kind == RequestKind::UsageLimit)
            .map(|r| {
                LogEvent::RequestResolved(RequestResolved {
                    request_id: r.request_id.clone(),
                    outcome: RequestOutcome::Withdrawn,
                    option_id: None,
                    text: Some("retry admission moved to originating run".to_owned()),
                    answers: None,
                })
            }),
    );
    Some(events)
}

/// Deterministic retry input id persisted on `QueuedInput.input_id` (survives checkpoints and
/// compaction) so partial-admission holds and single-run replay grouping remain durable.
/// Strips any prior `retry:<prev_run>:` prefix so consecutive usage-limit retries stay bounded.
pub fn retry_input_id(origin_run_id: &RunId, original_input_id: &InputId) -> InputId {
    let mut leaf = original_input_id.as_str();
    while let Some(rest) = leaf.strip_prefix(RETRY_INPUT_PREFIX) {
        let Some((prev_run, next)) = rest.split_once(':') else {
            break;
        };
        if prev_run.is_empty() || next.is_empty() {
            break;
        }
        leaf = next;
    }
    InputId::new(format!("{RETRY_INPUT_PREFIX}{origin_run_id}:{leaf}"))
}

/// Originating run id of a `retry:<origin_run_id>:<orig_input_id>` queued input, if any.
pub fn retry_origin_run_of_input(input_id: &InputId) -> Option<&str> {
    let rest = input_id.as_str().strip_prefix(RETRY_INPUT_PREFIX)?;
    let (run_str, orig_str) = rest.split_once(':')?;
    (!run_str.is_empty() && !orig_str.is_empty()).then_some(run_str)
}

/// True when `input_id` is a retry admission belonging to `origin_run_id`.
pub fn is_retry_input_for(input_id: &InputId, origin_run_id: &RunId) -> bool {
    retry_origin_run_of_input(input_id) == Some(origin_run_id.as_str())
}

/// True when `fold` has an open run-scoped `RequestKind::UsageLimit` request AND at least one
/// pending input belonging to that retry admission: holds `maybe_start()` until every input of the
/// retried run is durably admitted and the usage-limit request is withdrawn.
pub fn usage_limit_retry_pending_in(fold: &goat2_contracts::Fold) -> bool {
    let pending = goat2_host_kit::stranded_queue::pending_in(fold);
    if pending.is_empty() {
        return false;
    }
    fold.open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::UsageLimit)
        .filter_map(|r| parse_usage_limit_run_id(&r.request_id))
        .any(|origin_run_id| {
            pending
                .iter()
                .any(|q| is_retry_input_for(&q.input_id, &origin_run_id))
        })
}

/// Pick the authoritative open `RequestKind::UsageLimit` request (highest generation, or newest).
pub fn active_usage_limit_request(open_requests: &[RequestOpened]) -> Option<&RequestOpened> {
    open_requests
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == RequestKind::UsageLimit)
        .max_by_key(|(idx, r)| {
            let has_expiry = r.expires_at.is_some();
            let generation = parse_usage_limit_request_id(&r.request_id).map_or(0, |(g, _)| g);
            (has_expiry, generation, *idx)
        })
        .map(|(_, r)| r)
}

pub fn usage_limit_summary(message: &str) -> String {
    let trimmed = message.trim();
    let text = if trimmed.is_empty() {
        DEFAULT_USAGE_LIMIT_SUMMARY
    } else {
        trimmed
    };
    goat2_contracts::text::clamp_chars(text, goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS)
}

pub fn usage_limit_request_opened(
    request_id: RequestId,
    summary: String,
    expires_at: Option<String>,
    context: Option<String>,
) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id,
        run_id: None,
        item_id: None,
        kind: RequestKind::UsageLimit,
        summary,
        context,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

/// When every exhausted window of a usage snapshot has reset (GOAT 1 codexUsageLimitResetAt,
/// codexUsageLimits.ts:231-244): the latest reset among them, if after `now_ms`. An exhausted window
/// without a readable reset leaves the reset unknown, so a resume never fires at one window's reset
/// while another is still spent.
pub fn exhausted_windows_reset_ms(windows: &[ProviderUsageWindow], now_ms: i64) -> Option<i64> {
    let mut latest: Option<i64> = None;
    for w in windows
        .iter()
        .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
    {
        let ms = parse_ms(w.resets_at.as_deref()?)?;
        latest = Some(latest.map_or(ms, |best| best.max(ms)));
    }
    latest.filter(|ms| *ms > now_ms)
}

#[cfg(test)]
mod retry_log_tests {
    use super::*;
    use goat2_contracts::{RunFinished, RunStarted};

    fn line(event: LogEvent) -> LogLine {
        LogLine {
            v: 1,
            seq: 1,
            at: "2026-01-01T00:00:00Z".into(),
            event,
        }
    }
    fn start(run: &str) -> LogLine {
        line(LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        }))
    }
    fn finish(run: &str, outcome: RunOutcome) -> LogLine {
        line(LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(run),
            outcome,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }))
    }
    #[test]
    fn latest_failed_run_and_recorded_limit_use_log_evidence() {
        let r1 = RunId::new("r1");
        let mut lines = vec![
            start("r1"),
            line(LogEvent::RequestOpened(usage_limit_request_opened(
                RequestId::new("usage_limit:1:r1"),
                "limit".into(),
                None,
                None,
            ))),
            finish("r1", RunOutcome::Failed),
        ];
        assert_eq!(latest_failed_run(&lines), Some(r1.clone()));
        assert!(recorded_usage_limit_for(&lines, &r1));
        assert!(!recorded_usage_limit_for(&lines, &RunId::new("r2")));
        lines.push(start("r2"));
        assert_eq!(latest_failed_run(&lines), None);
        lines.push(finish("r2", RunOutcome::Completed));
        assert_eq!(latest_failed_run(&lines), None);
    }
}
