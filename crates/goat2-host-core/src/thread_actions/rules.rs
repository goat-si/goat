//! Settlement and snooze rules, ported from GOAT v1 at `916b5ccc1b2` (rows in docs/PROVENANCE.md).
//!
//! Everything here reads card fields only, so the auto-settle sweep never
//! open a thread's log (PRD part5/thread-actions.md section 6).

use goat2_contracts::{
    InputId, InputSource, QueuedInput, RequestId, RequestKind, RequestOpened, ThreadCard,
    ThreadKind, ThreadStatus,
};

/// v1 `DAY_MS` (ThreadSettlementService.ts:62).
pub const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// v1 `DEFAULT_SIDEBAR_AUTO_SETTLE_AFTER_DAYS` (settingsAppearance.ts:37).
pub const DEFAULT_AUTO_SETTLE_AFTER_DAYS: i64 = 7;

/// Milliseconds since the epoch of an RFC 3339 timestamp; `None` when it does not parse.
pub fn parse_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// RFC 3339 UTC with milliseconds, the form every host timestamp uses.
pub fn format_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Wall clock in milliseconds.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Times v1 reads from thread fields, from the card's C5-2c fields (`needsYouAt`,
/// `latestRunCompletedAt`, `lastSnoozeWakeAt`, `lastActivityAt`). `None` is "unknown" (a card
/// cached before those fields), and each rule below says what an unknown value does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CardTimes {
    /// v1 `pendingRuntimeRequest.createdAt`.
    pub needs_you_at: Option<i64>,
    /// v1 `latestRunCompletedAt`.
    pub last_run_finished_at: Option<i64>,
    /// v1 `lastSnoozeWakeAt`.
    pub last_snooze_wake_at: Option<i64>,
    /// Latest of v1 `latestUserMessageAt`, `latestRunRequestedAt`, `latestRunStartedAt`,
    /// `latestRunCompletedAt`.
    pub last_activity_at: Option<i64>,
}

impl CardTimes {
    /// The card's own times (C5-2c fields). A card cached before those fields existed has them
    /// absent until its next input, run or request: each rule says what an unknown value does.
    pub fn of(card: &ThreadCard) -> Self {
        let ms = |value: &Option<String>| value.as_deref().and_then(parse_ms);
        Self {
            needs_you_at: ms(&card.needs_you_at),
            last_run_finished_at: ms(&card.latest_run_completed_at),
            last_snooze_wake_at: ms(&card.last_snooze_wake_at),
            last_activity_at: ms(&card.last_activity_at),
        }
    }
}

/// v1 `isSnoozed` (ThreadSettlementService.ts:181-213), the same answer as the client's
/// `effectiveSnoozed` (client-runtime state/threadSettled.ts:89-165) so agents and the sidebar agree.
///
/// A snooze ends early when the thread raises its hand after it was snoozed: any open request
/// that is not a question (approval, sign-in, decision, resend), a question asked after the
/// snooze, or a failure after the snooze. The stored snooze stays; once the hand is down the
/// thread is snoozed again until `snoozedUntil`. No guests before Part 8, so v1's
/// `pendingGuestMessageCount` wake has no input here.
pub fn is_snoozed(card: &ThreadCard, times: &CardTimes, now_ms: i64) -> bool {
    let Some(until) = card.snoozed_until.as_deref().and_then(parse_ms) else {
        return false;
    };
    if until <= now_ms {
        return false;
    }
    let snoozed_at = card.snoozed_at.as_deref().and_then(parse_ms);
    if let Some(needs) = &card.needs_you {
        let woke = match needs.kind {
            // Snoozing an open question means "ask me later": only a newer question wakes it.
            // Missing timestamps keep the request visible (threadSettled.ts:98-99).
            // `needsYouAt` is the *oldest* open ask, so with more than one open the newest
            // question's time is unknown: kept visible too (a question asked after the snooze
            // must never stay hidden behind an older one).
            RequestKind::Question => match (snoozed_at, times.needs_you_at) {
                (Some(at), Some(opened)) if card.open_asks <= 1 => opened > at,
                _ => true,
            },
            _ => true,
        };
        if woke {
            return false;
        }
    }
    // v1 :208-211: a failure wakes only when it finished after the snooze; an unknown finish
    // time does not wake (v1 `completedAtMs === null`).
    let woke_on_error = card.status == ThreadStatus::Failed
        && match snoozed_at {
            None => true,
            Some(at) => times.last_run_finished_at.is_some_and(|done| done > at),
        };
    !woke_on_error
}

/// v1 `isAutoSettlementCandidate` (ThreadSettlementService.ts:162-179) over card fields.
pub fn is_auto_settlement_candidate(card: &ThreadCard, times: &CardTimes, now_ms: i64) -> bool {
    if card.archived_at.is_some() || card.settled_override.is_some() {
        return false;
    }
    if card.pinned_at.is_some() || card.auto_settle_disabled_at.is_some() {
        return false;
    }
    // v1 pendingRuntimeRequest.
    if card.needs_you.is_some() || card.open_asks > 0 {
        return false;
    }
    // v1 activityRunStatus and threadHasQueuedTurnStart: a run going, starting or queued. A
    // status this build does not know is treated as busy.
    if !matches!(card.status, ThreadStatus::Idle | ThreadStatus::Failed) {
        return false;
    }
    // v1 backgroundWorkHoldsCompletion: children still running hold the thread open.
    if card.children.running > 0 {
        return false;
    }
    // GOAT 2: a bot's thread is its home, one per bot, forever; it is never settled.
    if card.kind == ThreadKind::Bot {
        return false;
    }
    !is_snoozed(card, times, now_ms)
}

/// v1 `resolveAutoSettlementAt` (ThreadSettlementService.ts:215-271): when the thread settles by
/// inactivity, or `None`. `after_ms` is v1 `autoSettleAfterDays * DAY_MS` (`None` = off).
/// Pull request settlement (`autoSettleOnMerge`, `autoSettleKeepPullRequests`) waits for the
/// Part 3 forge link: no card carries a pull request yet.
///
/// Activity: v1 takes the latest user message or run time, else `createdAt`: the card's
/// `lastActivityAt`. When it is unknown (a card cached before C5-2c) the host uses `updatedAt`,
/// which is never earlier, so such a thread settles no sooner than in v1.
pub fn resolve_auto_settlement_at(
    card: &ThreadCard,
    times: &CardTimes,
    now_ms: i64,
    after_ms: Option<i64>,
) -> Option<i64> {
    if !is_auto_settlement_candidate(card, times, now_ms) {
        return None;
    }
    let after_ms = after_ms?;
    let activity = times
        .last_activity_at
        .or_else(|| parse_ms(&card.updated_at))?;
    let timer_wake = card
        .snoozed_until
        .as_deref()
        .and_then(parse_ms)
        .filter(|until| *until <= now_ms);
    let inactivity = [Some(activity), times.last_snooze_wake_at, timer_wake]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(activity);
    (inactivity < now_ms - after_ms).then_some(inactivity)
}

/// What settling needs first, v1 `settlementAdmission` (goat/ThreadSettlementAdmission.ts:3-37).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    /// Open questions, cancelled before settling (v1 Orchestrator.ts:2815-2827).
    pub cancel_requests: Vec<RequestId>,
    /// Queued automatic inputs (a child's result, an engine continuation), cancelled before
    /// settling (v1 Orchestrator.ts:2828-2840, `automaticQueuedRuns`: notifications and delegated
    /// completions; a parent's `thread.send` is an explicit message, as a person's is).
    pub cancel_inputs: Vec<InputId>,
    /// Why the thread cannot settle now, worded as v1.
    pub blocker: Option<&'static str>,
}

/// Whether a queued input is an automatic wake (v1 `notification` / `delegatedCompletion`): a
/// child's result, or an engine continuation the actor recorded (`continuations`).
pub fn is_automatic(input: &QueuedInput, continuations: &[InputId]) -> bool {
    matches!(input.source, InputSource::Child { .. }) || continuations.contains(&input.input_id)
}

/// v1 `settlementAdmission`. `running`: a run is going, starting or waiting for a slot (v1
/// `preparing | starting | running | waiting`). `pending`: inputs still queued;
/// `continuations`: which of them are engine continuations; `engine_requests`: open requests
/// the engine raised (its runless session requests).
pub fn settlement_admission(
    open_requests: &[RequestOpened],
    running: bool,
    pending: &[QueuedInput],
    continuations: &[InputId],
    engine_requests: &[RequestId],
) -> Admission {
    // Only an agent's own question (MCP request.ask) can be withdrawn; an approval, a sign-in,
    // a decision, and any request the engine itself has open need their answer first (v1
    // ThreadSettlementAdmission.ts:14-16: only a `user_input` answered by message is withdrawn;
    // owner parity decision 2026-11-29: settling while the engine has an open approval or
    // question is refused).
    let blocking = open_requests.iter().any(|r| {
        r.kind != RequestKind::Question
            || r.item_id.is_some()
            || r.run_id.is_some()
            || engine_requests.contains(&r.request_id)
    });
    let queued = pending.iter().any(|q| !is_automatic(q, continuations));
    let blocker = if blocking {
        Some("is waiting on an approval or question. Answer it before settling.")
    } else if running {
        Some("is still running. Stop it before settling.")
    } else if queued {
        Some("has a queued message. Send it or remove it from the queue before settling.")
    } else {
        None
    };
    Admission {
        cancel_requests: open_requests.iter().map(|r| r.request_id.clone()).collect(),
        cancel_inputs: pending
            .iter()
            .filter(|q| is_automatic(q, continuations))
            .map(|q| q.input_id.clone())
            .collect(),
        blocker,
    }
}
