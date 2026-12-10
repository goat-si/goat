//! Pure rules of a thread's usage-limit request (`RequestKind::UsageLimit`): its ids, the retry
//! inputs that replay a limited run, which open request counts, and when a request whose reset is
//! unknown is looked at again (goat-si/goat#5084). The host actor applies them
//! (goat2-host-core `core/actor/usage_limit.rs`).

use goat2_contracts::{InputId, ProviderUsageWindow, RequestId, RequestKind, RequestOpened, RunId};

use crate::thread_rules::parse_ms;

pub const USAGE_LIMIT_REQ_PREFIX: &str = "usage_limit:";
pub const RETRY_INPUT_PREFIX: &str = "retry:";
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
