//! Pure rules of a thread's usage-limit request (`RequestKind::UsageLimit`): its ids, the retry
//! inputs that replay a limited run, which open request counts, and when a request whose reset is
//! unknown is looked at again (goat-si/goat#5084). The host actor applies them
//! (goat2-host-core `core/actor/usage_limit.rs`).

use goat2_contracts::{
    InputId, LogEvent, LogLine, NotificationSource, NotifyKind, ProviderUsageWindow, RequestId,
    RequestKind, RequestOpened, RequestOutcome, RequestResolved, RunId, RunOutcome, ThreadCard,
    UserNotified,
};

use crate::thread_rules::{format_ms, parse_ms};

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

/// Returns `true` when a rate-limit failure is transient backoff (per-minute 429 or HTTP 529
/// overload) rather than durable account quota exhaustion, so it must NOT open a quota snooze or
/// auto-resume request.
pub fn is_transient_rate_limit(
    message: &str,
    code: Option<&str>,
    resolved_reset: Option<&str>,
    now_ms: i64,
) -> bool {
    let retry_after_ms = resolved_reset
        .and_then(parse_ms)
        .and_then(|until_ms| u64::try_from(until_ms.saturating_sub(now_ms)).ok());
    let failure = goat2_contracts::ProviderFailure {
        class: goat2_contracts::ProviderFailureClass::UsageLimit,
        code: code.map(str::to_owned),
        message: message.to_owned(),
        reset_at: resolved_reset.map(|r| Some(r.to_owned())),
        retryable: Some(true),
        log: None,
    };
    matches!(
        goat2_host_kit::harness::usage_policy::classify_rate_limit_failure(
            &failure,
            None,
            retry_after_ms,
        ),
        goat2_host_kit::harness::usage_policy::UsageLimitClassification::TransientBackoff
    )
}

/// Evaluates whether `snooze_limited_threads` should snooze `card` for this usage-limit notice.
/// Returns `Some((snoozed_until, snoozed_at))` only for true account quota exhaustion (never for
/// transient per-minute 429 or HTTP 529 overload) when no manual/longer/blocking guard applies.
#[allow(clippy::too_many_arguments)] // reason: pure policy check extracted from actor to keep host-core under line budget
pub fn compute_usage_limit_snooze(
    snooze_enabled: bool,
    message: &str,
    code: Option<&str>,
    resolved_reset: Option<&str>,
    now_ms: i64,
    card: &ThreadCard,
    fold: &goat2_contracts::Fold,
    owned_snooze_active: bool,
    last_attempted_until: Option<&str>,
) -> Option<(String, String)> {
    if !snooze_enabled {
        return None;
    }
    let until = resolved_reset?;
    let until_ms = parse_ms(until)?;
    let retry_after_ms = u64::try_from(until_ms.saturating_sub(now_ms)).ok();
    if !goat2_host_kit::harness::usage_policy::should_snooze_for_usage_limit(
        message,
        code,
        None,
        retry_after_ms,
        Some(until),
    ) {
        return None;
    }
    if until_ms <= now_ms || card.archived_at.is_some() {
        return None;
    }
    let existing_snooze_ms = card.snoozed_until.as_deref().and_then(parse_ms);
    let active_manual_snooze =
        !owned_snooze_active && existing_snooze_ms.is_some_and(|ms| ms > now_ms);
    let already_snoozed_longer = existing_snooze_ms.is_some_and(|ms| ms >= until_ms);
    let blocking_open = fold
        .open_requests
        .iter()
        .any(|r| !matches!(r.kind, RequestKind::Question | RequestKind::UsageLimit));
    let already_attempted = last_attempted_until == Some(until);
    if blocking_open || active_manual_snooze || already_snoozed_longer || already_attempted {
        return None;
    }
    Some((until.to_owned(), format_ms(now_ms)))
}

/// Returns `true` when the durable thread log shows `origin_run_id` executed a workflow step
/// (e.g. a subagent item carrying a workflow snapshot), so blanket auto-resume stays exempt even
/// while the thread is idle or after a host restart.
pub fn run_has_durable_workflow_step(lines: &[LogLine], origin_run_id: &RunId) -> bool {
    lines.iter().any(|line| match &line.event {
        LogEvent::ItemCompleted(ev) => {
            &ev.run_id == origin_run_id
                && matches!(
                    ev.item.body,
                    goat2_contracts::TurnItemBody::Subagent {
                        workflow: Some(_),
                        ..
                    }
                )
        }
        _ => false,
    })
}

/// Builds `RequestResolved(Withdrawn)` events for every open `RequestKind::UsageLimit` request
/// in `fold`, plus a snooze-clear `ThreadChanged` when `owned_snooze` still matches `card`.
pub fn build_withdraw_usage_limit_events(
    fold: Option<&goat2_contracts::Fold>,
    card: Option<&ThreadCard>,
    owned_snooze: Option<(String, String)>,
    why: &str,
) -> Vec<LogEvent> {
    let mut events = Vec::new();
    if let Some(fold) = fold {
        for r in &fold.open_requests {
            if r.kind == RequestKind::UsageLimit {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: r.request_id.clone(),
                    outcome: RequestOutcome::Withdrawn,
                    option_id: None,
                    text: Some(why.to_owned()),
                    answers: None,
                }));
            }
        }
    }
    if let Some((owned_until, owned_at)) = owned_snooze
        && let Some(card) = card
        && card.snoozed_until.as_deref() == Some(owned_until.as_str())
        && card.snoozed_at.as_deref() == Some(owned_at.as_str())
    {
        events.push(LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                snoozed_until: Some(None),
                snoozed_at: Some(None),
                ..Default::default()
            },
        )));
    }
    events
}

/// Builds the visible `"Auto-resume stopped"` thread notice emitted when the 3-crash breaker trips.
pub fn auto_resume_stopped_notice_event(
    notice: &goat2_host_kit::auto_resume_breaker::AutoResumeStoppedNotice,
) -> LogEvent {
    LogEvent::UserNotified(UserNotified {
        run_id: None,
        kind: NotifyKind::Notice,
        text: notice.message.clone(),
        source: Some(NotificationSource::Fallback),
        stall: None,
        work: None,
        webhook: None,
    })
}

/// Scans `lines` for inputs of `origin_run_id` and partitions out any retry inputs not yet
/// re-admitted into the log. Returns `(all_retry_ids, missing_inputs)`.
pub fn collect_pending_retry_inputs(
    lines: &[LogLine],
    origin_run_id: &RunId,
) -> (Vec<InputId>, Vec<goat2_contracts::InputAccepted>) {
    let input_ids: Vec<InputId> = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::RunStarted(started) if &started.run_id == origin_run_id => {
                Some(started.input_ids.clone())
            }
            _ => None,
        })
        .unwrap_or_default();
    let resent_clients: std::collections::HashSet<&str> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(accepted) => Some(accepted.client_request_id.as_str()),
            _ => None,
        })
        .collect();
    let resent_ids: std::collections::HashSet<&InputId> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(accepted) => Some(&accepted.input_id),
            _ => None,
        })
        .collect();
    let inputs: Vec<goat2_contracts::InputAccepted> = input_ids
        .iter()
        .filter_map(|id| {
            lines.iter().find_map(|line| match &line.event {
                LogEvent::InputAccepted(accepted) if &accepted.input_id == id => {
                    Some(accepted.clone())
                }
                _ => None,
            })
        })
        .collect();
    let retry_ids = inputs
        .iter()
        .map(|a| retry_input_id(origin_run_id, &a.input_id))
        .collect();
    let pending = inputs
        .into_iter()
        .filter(|accepted| {
            let rid = retry_input_id(origin_run_id, &accepted.input_id);
            !resent_ids.contains(&rid) && !resent_clients.contains(rid.as_str())
        })
        .collect();
    (retry_ids, pending)
}

/// Builds the `RequestOpened` / `RequestResolved` events for an incoming usage-limit signal
/// in prefix-crash-safe order (new request before old withdrawals).
#[allow(clippy::too_many_arguments)] // reason: pure log-event builder extracted from actor to preserve host-core line budget
pub fn build_usage_limit_open_events(
    open_requests: &[RequestOpened],
    run_id: Option<&RunId>,
    summary: String,
    resolved_reset: Option<&str>,
    now_ms: i64,
    recheck_base_ms: i64,
    recheck_streak: &mut u32,
    make_id: impl Fn(Option<&RunId>, u32) -> RequestId,
) -> Vec<LogEvent> {
    let existing: Vec<&RequestOpened> = open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::UsageLimit)
        .collect();
    let mut events = Vec::new();
    if existing.is_empty() {
        let request_id = make_id(run_id, 1);
        let opened = match resolved_reset {
            Some(reset) => {
                usage_limit_request_opened(request_id, summary, Some(reset.to_owned()), None)
            }
            None => {
                let recheck = usage_limit_recheck_ms(recheck_base_ms, *recheck_streak);
                *recheck_streak = recheck_streak.saturating_add(1);
                usage_limit_request_opened(
                    request_id,
                    summary,
                    Some(format_ms(now_ms.saturating_add(recheck))),
                    Some(USAGE_LIMIT_RESET_UNKNOWN_CONTEXT.to_owned()),
                )
            }
        };
        events.push(LogEvent::RequestOpened(opened));
    } else if let Some(next_reset) = resolved_reset {
        let already_matches = existing.iter().any(|r| {
            r.expires_at.as_deref() == Some(next_reset)
                && r.context.is_none()
                && parse_usage_limit_run_id(&r.request_id).as_ref() == run_id
        });
        if !already_matches {
            let next_gen = existing
                .iter()
                .filter_map(|r| parse_usage_limit_request_id(&r.request_id).map(|(g, _)| g))
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let new_id = make_id(run_id, next_gen);
            events.push(LogEvent::RequestOpened(usage_limit_request_opened(
                new_id,
                summary,
                Some(next_reset.to_owned()),
                None,
            )));
            for old in &existing {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: old.request_id.clone(),
                    outcome: RequestOutcome::Withdrawn,
                    option_id: None,
                    text: Some("usage limit reset time updated".to_owned()),
                    answers: None,
                }));
            }
        }
    }
    events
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
