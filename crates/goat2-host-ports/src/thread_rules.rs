//! Settlement and snooze rules, ported from GOAT v1 at `916b5ccc1b2` (rows in docs/PROVENANCE.md); moved out of goat2-host-core (re-exported there as `thread_actions::rules`).
//!
//! Everything here reads card fields only, so the auto-settle sweep never
//! open a thread's log (PRD part5/thread-actions.md section 6).

use goat2_contracts::{
    InputAccepted, InputId, InputSource, LogEvent, LogLine, PullRequestState, QueuedInput,
    RequestId, RequestKind, RequestOpened, ThreadCard, ThreadCardPullRequest, ThreadKind,
    ThreadStatus,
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
    goat2_host_kit::primitives::now_ms_i64()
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
            // A standalone usage limit keeps its snooze until reset; any real ask or resend
            // alongside it still wakes the thread.
            RequestKind::UsageLimit => card.open_asks > 0 || card.open_resends.unwrap_or(0) > 0,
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

/// Auto-settlement policy inputs read from `HostSettings` + `HostOptions`
/// (v1 `ThreadSettlementService.ts:215-271` @ `064e2b2814d`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoSettlePolicy {
    /// Inactivity window in milliseconds (`None` = inactivity auto-settlement disabled).
    pub after_ms: Option<i64>,
    /// Settle idle threads once all non-post-terminal linked PRs are merged (default `true`).
    pub on_merge: bool,
    /// Skip inactivity auto-settlement on threads that have linked pull requests (default `false`).
    pub keep_pull_requests: bool,
}

impl Default for AutoSettlePolicy {
    fn default() -> Self {
        Self {
            after_ms: Some(DEFAULT_AUTO_SETTLE_AFTER_DAYS * DAY_MS),
            on_merge: true,
            keep_pull_requests: false,
        }
    }
}

/// Terminal timestamp in ms for a merged/closed card PR, or `None` if open / unknown
/// (v1 `linkTerminalAtMs`, `ThreadSettlementService.ts:84-89` @ `064e2b2814d`).
fn link_terminal_at_ms(link: &ThreadCardPullRequest) -> Option<i64> {
    let raw = match &link.state {
        PullRequestState::Merged => link.merged_at.as_deref(),
        PullRequestState::Closed => link.closed_at.as_deref(),
        PullRequestState::Open | PullRequestState::Unknown(_) => None,
    };
    raw.and_then(parse_ms)
}

/// Exclude non-open PR links attached *after* merge/close: they record completed work rather than
/// outcomes this thread awaits (v1 `settlementPullRequestLinks`, `ThreadSettlementService.ts:92-100`).
fn settlement_pull_request_links(links: &[ThreadCardPullRequest]) -> Vec<&ThreadCardPullRequest> {
    links
        .iter()
        .filter(|link| {
            if link.state == PullRequestState::Open {
                return true;
            }
            let Some(linked_at_ms) = link.linked_at.as_deref().and_then(parse_ms) else {
                return true;
            };
            link_terminal_at_ms(link).is_some_and(|terminal_ms| terminal_ms >= linked_at_ms)
        })
        .collect()
}

/// True when a terminal linked PR settles the thread (v1 `pullRequestSettles`,
/// `ThreadSettlementService.ts:144-160` @ `064e2b2814d`).
fn pull_request_settles(
    card: &ThreadCard,
    times: &CardTimes,
    pr: &ThreadCardPullRequest,
    on_merge: bool,
) -> bool {
    match pr.state {
        PullRequestState::Closed => {}
        PullRequestState::Merged if on_merge => {}
        _ => return false,
    }
    let Some(terminal_ms) = link_terminal_at_ms(pr) else {
        return false;
    };
    let user_anchor_ms = [
        card.created_at.as_ref().and_then(|t| parse_ms(&t.0)),
        card.latest_user_message_at
            .as_ref()
            .and_then(|t| parse_ms(&t.0)),
    ]
    .into_iter()
    .flatten()
    .max()
    .or(times.last_activity_at);
    let Some(user_anchor_ms) = user_anchor_ms else {
        return false;
    };
    terminal_ms >= user_anchor_ms
}

/// v1 `isAutoSettlementCandidate` (ThreadSettlementService.ts:162-179) over card fields, taking
/// an authoritative `has_active_watch` flag so watches beyond the 32-item wire cap still block.
pub fn is_auto_settlement_candidate_with_watches(
    card: &ThreadCard,
    times: &CardTimes,
    now_ms: i64,
    has_active_watch: bool,
) -> bool {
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
    // v1 ThreadSettlementService.ts:163: settling ends an active PR watch, which would silently
    // drop a reviewer's later comments or check results.
    if has_active_watch
        || card
            .pull_requests
            .as_deref()
            .is_some_and(|prs| prs.iter().any(|pr| pr.watching))
    {
        return false;
    }
    // GOAT 2: a bot's thread is its home, one per bot, forever; it is never settled.
    if card.kind == ThreadKind::Bot {
        return false;
    }
    !is_snoozed(card, times, now_ms)
}

/// v1 `isAutoSettlementCandidate` (ThreadSettlementService.ts:162-179) over card fields.
pub fn is_auto_settlement_candidate(card: &ThreadCard, times: &CardTimes, now_ms: i64) -> bool {
    let has_watch = card
        .pull_requests
        .as_deref()
        .is_some_and(|prs| prs.iter().any(|pr| pr.watching));
    is_auto_settlement_candidate_with_watches(card, times, now_ms, has_watch)
}

/// v1 `resolveAutoSettlementAt` (ThreadSettlementService.ts:215-271 @ `064e2b2814d`): when the
/// thread settles by PR merge/close or inactivity, or `None`, evaluated against an authoritative
/// (untruncated) list of linked PRs and active-watch status.
pub fn resolve_auto_settlement_at_with_prs(
    card: &ThreadCard,
    times: &CardTimes,
    now_ms: i64,
    policy: AutoSettlePolicy,
    all_prs: &[ThreadCardPullRequest],
    has_active_watch: bool,
) -> Option<i64> {
    if !is_auto_settlement_candidate_with_watches(
        card,
        times,
        now_ms,
        has_active_watch || all_prs.iter().any(|pr| pr.watching),
    ) {
        return None;
    }
    let activity = times
        .last_activity_at
        .or_else(|| parse_ms(&card.updated_at))?;

    let links = settlement_pull_request_links(all_prs);
    let has_open_link = links
        .iter()
        .any(|link| link.state == PullRequestState::Open);
    let latest_terminal = if has_open_link || links.is_empty() {
        None
    } else {
        links
            .into_iter()
            .filter_map(|link| link_terminal_at_ms(link).map(|ms| (ms, link)))
            .max_by_key(|(ms, _)| *ms)
            .map(|(_, link)| link)
    };
    if let Some(pr) = latest_terminal
        && pull_request_settles(card, times, pr, policy.on_merge)
    {
        return Some(activity);
    }
    if policy.keep_pull_requests && !all_prs.is_empty() {
        return None;
    }
    let after_ms = policy.after_ms?;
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

/// v1 `resolveAutoSettlementAt` (ThreadSettlementService.ts:215-271 @ `064e2b2814d`): when the
/// thread settles by PR merge/close or inactivity, or `None`.
pub fn resolve_auto_settlement_at_with_policy(
    card: &ThreadCard,
    times: &CardTimes,
    now_ms: i64,
    policy: AutoSettlePolicy,
) -> Option<i64> {
    let all_prs = card.pull_requests.as_deref().unwrap_or(&[]);
    let has_watch = all_prs.iter().any(|pr| pr.watching);
    resolve_auto_settlement_at_with_prs(card, times, now_ms, policy, all_prs, has_watch)
}

/// Convenience wrapper for [resolve_auto_settlement_at_with_policy] using the default PR policy
/// (`on_merge = true`, `keep_pull_requests = false`).
pub fn resolve_auto_settlement_at(
    card: &ThreadCard,
    times: &CardTimes,
    now_ms: i64,
    after_ms: Option<i64>,
) -> Option<i64> {
    resolve_auto_settlement_at_with_policy(
        card,
        times,
        now_ms,
        AutoSettlePolicy {
            after_ms,
            on_merge: true,
            keep_pull_requests: false,
        },
    )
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
/// child's result, an engine continuation the actor recorded (`continuations`) or a board wake.
pub fn is_automatic(input: &QueuedInput, continuations: &[InputId]) -> bool {
    matches!(input.source, InputSource::Child { .. })
        || continuations.contains(&input.input_id)
        || is_board_wake(input)
}

/// A wake the host owes a thread for a board ([is_board_wake] once queued), and a child result a
/// board may take instead of waking the parent.
pub use goat2_board::{BoardWake, ChildResult, wake::BOARD_WAKE_TEXT_PREFIX};

/// A board wake the host queued (`Msg::BoardWake`), told from what the queued entry keeps across a
/// restart: written by the host itself (source `system`, no author or sender, created by the server)
/// with the board wake text. A person's or an agent's message never has that shape.
pub fn is_board_wake(input: &QueuedInput) -> bool {
    matches!(input.source, InputSource::System)
        && input.created_by.is_none()
        && input.sender_thread_id.is_none()
        && input.creation_source == Some(goat2_contracts::CreationSource::Server)
        && (input.text).starts_with(goat2_board::wake::BOARD_WAKE_TEXT_PREFIX)
}

/// Starts the request id of a host overload alert (goat2-host-mcp-dispatch `overload_alerts`).
pub const OVERLOAD_ALERT_REQUEST_PREFIX: &str = "host-overload:";

/// Whether a wake with this request id is only worth something to the turn that runs now: one that cannot be
/// steered is refused, since a queued one would start a run on a machine that is already full.
pub fn steers_or_drops(client_request_id: &str) -> bool {
    client_request_id.starts_with(OVERLOAD_ALERT_REQUEST_PREFIX)
}

/// The first accepted input in a thread's log that `wanted` picks, such as the one a repeated client
/// request id already has.
pub fn accepted_input(
    lines: Vec<LogLine>,
    wanted: impl Fn(&InputAccepted) -> bool,
) -> Option<InputAccepted> {
    lines.into_iter().find_map(|line| match line.event {
        LogEvent::InputAccepted(input) if wanted(&input) => Some(input),
        _ => None,
    })
}

/// Whether a board wake with `text` joins `queued`, a board wake still waiting for the same board
/// ([goat2_board::wake::wake_joins]), so a board keeps at most one waiting row.
pub fn same_board_wake(queued: &QueuedInput, text: &str) -> bool {
    is_board_wake(queued) && goat2_board::wake::wake_joins(&queued.text, text)
}

/// True when a queued input is a non-board-wake `Followup` turn that establishes an ordering
/// barrier: board wakes must not steer ahead of pending follow-up turns.
pub fn is_followup_barrier(queued: &QueuedInput) -> bool {
    queued.mode == goat2_contracts::InputMode::Followup && !is_board_wake(queued)
}

/// Select queued board wakes that may steer right now, strictly respecting FIFO ordering barriers
/// created by pending non-board-wake `Followup` inputs.
pub fn steerable_wakes_before_barrier(
    pending: &[QueuedInput],
    goal_run: bool,
    urgent_wakes: &[InputId],
) -> Vec<QueuedInput> {
    let mut eligible = Vec::new();
    for q in pending {
        if is_followup_barrier(q) {
            break;
        }
        if is_board_wake(q) && (goal_run || urgent_wakes.contains(&q.input_id)) {
            eligible.push(q.clone());
        }
    }
    eligible
}

/// A person's own `/goal <objective>` or `/goal resume` (source `User`, typed by them): a run that
/// carries one is a goal run on any engine. Text from a report, a child, another thread or the host
/// never counts, even when it starts with `/goal`.
pub fn starts_goal(input: &QueuedInput) -> bool {
    use goat2_engine_api::CodexGoalCommand::{Resume, Set};
    let goal = goat2_engine_api::codex_goal_command(&input.text);
    input.source == InputSource::User
        && crate::core::queue_policy::is_person_queued(input)
        && matches!(goal, Some(Set(_) | Resume))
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
        !matches!(r.kind, RequestKind::Question | RequestKind::UsageLimit)
            || (r.kind == RequestKind::Question
                && (r.item_id.is_some()
                    || r.run_id.is_some()
                    || engine_requests.contains(&r.request_id)))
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

/// A board wake preparation is committed only after its input is accepted.
pub trait BoardWakeTicket: Send {
    fn sent(self: Box<Self>, input: &InputId);
}

/// Admission result for a board wake.
pub enum BoardWakeAdmit {
    Deliver(Option<Box<dyn BoardWakeTicket>>),
    Hold,
    Drop,
}

#[cfg(test)]
mod board_wake_tests {
    use super::*;

    #[test]
    fn a_board_wake_joins_only_a_queued_wake_for_the_same_board() {
        let queued = |text: &str, source: InputSource| -> QueuedInput {
            serde_json::from_value(serde_json::json!({
                "inputId": "in_1", "text": text, "mode": "followup", "source": source,
                "creationSource": "server"
            }))
            .unwrap()
        };
        let a1 = "[board wake] Board brd_thr_a has event bev_1 for you. Read it with board.read.";
        let a2 = "[board wake] Board brd_thr_a has event bev_3 for you. Read it with board.read.";
        let wait = "[board wake] Your board.wait on board brd_thr_a has a matching event after seq 3. Read it with board.read.";
        let b1 = "[board wake] Board brd_thr_b has event bev_2 for you. Read it with board.read.";
        assert!(same_board_wake(&queued(a1, InputSource::System), a2));
        assert!(!same_board_wake(&queued(a1, InputSource::System), b1));
        assert!(!same_board_wake(&queued(a1, InputSource::System), wait));
        // A person's message that only looks like a wake is never joined.
        assert!(!same_board_wake(&queued(a1, InputSource::User), a2));
        assert!(!same_board_wake(&queued("hello", InputSource::System), a2));
    }

    #[test]
    fn only_a_persons_own_goal_command_starts_a_goal_run() {
        let input = |text: &str, source: InputSource, extra: serde_json::Value| -> QueuedInput {
            let mut value = serde_json::json!({
                "inputId": "in_1", "text": text, "mode": "followup", "source": source
            });
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(value).unwrap()
        };
        let none = serde_json::json!({});
        assert!(starts_goal(&input(
            "/goal ship it",
            InputSource::User,
            none.clone()
        )));
        assert!(starts_goal(&input(
            " /goal resume",
            InputSource::User,
            none.clone()
        )));
        for text in [
            "/goal",
            "/goal pause",
            "/goal clear",
            "/goals x",
            "ship /goal x",
        ] {
            assert!(
                !starts_goal(&input(text, InputSource::User, none.clone())),
                "{text}"
            );
        }
        let child = InputSource::Child {
            thread_id: goat2_contracts::ThreadId::new("thr_child"),
        };
        for source in [InputSource::System, child] {
            assert!(!starts_goal(&input("/goal ship it", source, none.clone())));
        }
        let agent = serde_json::json!({"createdBy": "agent"});
        assert!(!starts_goal(&input(
            "/goal ship it",
            InputSource::User,
            agent
        )));
        let peer = serde_json::json!({"senderThreadId": "thr_peer"});
        assert!(!starts_goal(&input(
            "/goal ship it",
            InputSource::User,
            peer
        )));
    }

    fn board_wake_row(id: &str, board: &str) -> QueuedInput {
        let row = QueuedInput {
            input_id: id.into(),
            text: format!(
                "{}board {board} has event for you.",
                goat2_board::wake::BOARD_WAKE_TEXT_PREFIX
            ),
            mode: goat2_contracts::InputMode::Followup,
            source: InputSource::System,
            attachments: Vec::new(),
            context_records: Vec::new(),
            created_by: None,
            sender_thread_id: None,
            creation_source: Some(goat2_contracts::CreationSource::Server),
            model_override: None,
            quoted_message: None,
        };
        assert!(is_board_wake(&row));
        row
    }

    fn user_row(id: &str, mode: goat2_contracts::InputMode) -> QueuedInput {
        QueuedInput {
            input_id: id.into(),
            text: "queued follow-up turn".into(),
            mode,
            source: InputSource::User,
            attachments: Vec::new(),
            context_records: Vec::new(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
            quoted_message: None,
        }
    }

    #[test]
    fn pending_followup_blocks_board_wakes_queued_behind_it() {
        let pending = vec![
            user_row("user-followup", goat2_contracts::InputMode::Followup),
            board_wake_row("wake-urgent", "b1"),
        ];
        let urgent = vec![InputId::from("wake-urgent")];
        assert!(
            steerable_wakes_before_barrier(&pending, false, &urgent).is_empty(),
            "urgent board wake behind a pending Followup must not steer ahead"
        );
        assert!(
            steerable_wakes_before_barrier(&pending, true, &urgent).is_empty(),
            "goal-run board wake behind a pending Followup must not steer ahead"
        );
    }

    #[test]
    fn board_wakes_ahead_of_followup_still_steer_while_later_ones_wait() {
        let pending = vec![
            board_wake_row("wake-before", "b1"),
            user_row("user-followup", goat2_contracts::InputMode::Followup),
            board_wake_row("wake-after", "b2"),
        ];
        let urgent = vec![InputId::from("wake-before"), InputId::from("wake-after")];
        let wakes = steerable_wakes_before_barrier(&pending, false, &urgent);
        let selected: Vec<&str> = wakes.iter().map(|q| q.input_id.as_str()).collect();
        assert_eq!(selected, vec!["wake-before"]);
    }

    #[test]
    fn routine_board_wake_and_non_followup_inputs_do_not_block_urgent_board_wake() {
        let pending = vec![
            board_wake_row("wake-routine", "b1"),
            user_row("user-steer", goat2_contracts::InputMode::Steer),
            user_row("user-collect", goat2_contracts::InputMode::Collect),
            board_wake_row("wake-urgent", "b2"),
        ];
        let urgent = vec![InputId::from("wake-urgent")];
        let wakes = steerable_wakes_before_barrier(&pending, false, &urgent);
        let selected: Vec<&str> = wakes.iter().map(|q| q.input_id.as_str()).collect();
        assert_eq!(selected, vec!["wake-urgent"]);
    }
}
