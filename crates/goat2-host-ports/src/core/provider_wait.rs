//! The active run's wait on its model (P0 2026-12-03 "A turn waits forever when the model never
//! answers"). Pure: the actor feeds it the engine's signals and the clock; it decides what the
//! card shows ([ProviderWait]), when to look again and when the host gives up on the turn.
//!
//! GOAT 1 @ 916b5ccc1b2: a retry of any cause fails after 10 minutes from its first signal
//! (provider-core server/failure.ts:23 PROVIDER_RETRY_BUDGET_MS, ProviderRetryTimers.ts:7); an
//! announced retry that stays silent fails after 15 minutes plus its announced delay, any thread
//! activity restarting the window (orchestration-v2/ProviderRetryStallWatch.ts:14 and :179). Here
//! the silence window belongs to connection (transport) retries and the 10-minute budget to the
//! other causes; model output ends either wait (CodexAdapterV2.ts:1347 "only model output proves
//! recovery"). Engines without retry signals get a notice after a stretch of silence while no
//! tool, approval or background task is pending; it informs and never stops the turn. A tool the
//! turn waits on without an item (Codex `sleep`, [ProviderWatch::tool_wait]) counts as pending too, and
//! any event of the thread counts as a sign of life, as in v1's stall watch (:34-53).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use goat2_contracts::{
    IsoDateTime, ProviderFailure, ProviderFailureClass, ProviderRetry, ProviderWait,
    ProviderWaitState, RunId,
};

/// How long each kind of wait lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitBudgets {
    /// A retry of any cause but the connection, from its first signal (v1 10 minutes).
    pub retry: Duration,
    /// A connection retry: silence after its last signal and announced delay (v1 15 minutes).
    pub connection_silence: Duration,
    /// No engine event while nothing is pending: shown as a notice only.
    pub silence_notice: Duration,
}

impl Default for WaitBudgets {
    fn default() -> Self {
        Self {
            retry: Duration::from_secs(10 * 60),
            connection_silence: Duration::from_secs(15 * 60),
            silence_notice: Duration::from_secs(5 * 60),
        }
    }
}

/// One reading of the clock: the monotonic instant for deadlines, the wall clock (ms since the
/// epoch) for what the card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub at: Instant,
    pub wall_ms: i64,
}

impl Now {
    pub fn read() -> Self {
        Self {
            at: Instant::now(),
            wall_ms: crate::thread_rules::now_ms(),
        }
    }
}

#[derive(Debug, Clone)]
struct Retrying {
    failure: ProviderFailure,
    retry: ProviderRetry,
    first: Now,
    /// The announced delay before the next attempt (part of a connection retry's window).
    delay: Duration,
    deadline: Instant,
    gives_up_ms: i64,
    next_retry_ms: Option<i64>,
}

/// A retry the model recovered from, or the host gave up on: what the timeline row records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryEnd {
    /// Which retry episode of the run (a new row each time the provider fails again).
    pub episode: u32,
    pub failure: ProviderFailure,
    pub retry: ProviderRetry,
    /// Wall clock of the first signal.
    pub since_ms: i64,
}

/// What [ProviderWatch::check] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Nothing changed.
    Unchanged,
    /// The card's wait changed (silence began or ended).
    Changed,
    /// The retry budget ran out: stop the turn and fail the run with this retry's failure.
    GiveUp(RetryEnd),
}

/// A failure no retry can fix (an unpaid account, an exhausted quota): the host gives up at its first
/// signal.
fn is_terminal(failure: &ProviderFailure) -> bool {
    goat2_host_kit::harness::TerminalUsagePolicy.is_terminal(failure)
}

/// The wait of one run.
#[derive(Debug, Clone)]
pub struct ProviderWatch {
    budgets: WaitBudgets,
    run_id: RunId,
    origin_at: Instant,
    last_event: Now,
    awake_clock: goat2_host_kit::awake_clock::AwakeSilenceClock,
    planned_sleeps: goat2_host_kit::awake_clock::PlannedSleepTracker,
    retrying: Option<Retrying>,
    episode: u32,
    silent: bool,
    /// Silence was due at the last check but something was pending: look again from here, never
    /// at a time already past (a pending tool can last long).
    recheck_at: Option<Instant>,
    exhausted: Option<RetryEnd>,
    /// Tool calls without an item of their own the turn waits on (the engine's `ToolWait`).
    waiting_tools: HashSet<String>,
}

/// How often silence is looked at again while something is pending.
const PENDING_RECHECK: Duration = Duration::from_secs(30);

/// How long after an announced retry of a non-connection cause the host still waits for it
/// before its budget may end the wait: an announced attempt is never cut off before it is made.
const ANNOUNCED_RETRY_GRACE: Duration = Duration::from_secs(60);

fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(crate::thread_rules::format_ms(ms))
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// A connection failure: retried for as long as the provider keeps answering, given up after
/// silence. Every other cause has a fixed budget.
pub fn is_connection(failure: &ProviderFailure) -> bool {
    failure.class == ProviderFailureClass::TransportError
}

impl ProviderWatch {
    pub fn new(run_id: RunId, budgets: WaitBudgets, now: Now) -> Self {
        Self {
            budgets,
            run_id,
            origin_at: now.at,
            last_event: now,
            awake_clock: goat2_host_kit::awake_clock::AwakeSilenceClock::new(now.wall_ms, 0),
            planned_sleeps: goat2_host_kit::awake_clock::PlannedSleepTracker::default(),
            retrying: None,
            episode: 0,
            silent: false,
            recheck_at: None,
            exhausted: None,
            waiting_tools: HashSet::new(),
        }
    }

    fn awake_ms(&self, now: Now) -> u64 {
        u64::try_from(now.at.saturating_duration_since(self.origin_at).as_millis())
            .unwrap_or(u64::MAX)
    }

    /// A connection retry's window: silence for this long after the last sign of life.
    fn connection_window(&self, delay: Duration) -> Duration {
        self.budgets.connection_silence + delay
    }

    pub fn budgets(&self) -> &WaitBudgets {
        &self.budgets
    }

    /// The engine retries its provider (each attempt). A new episode starts when none is shown.
    pub fn on_retry(&mut self, now: Now, failure: ProviderFailure, retry: ProviderRetry) {
        if self.exhausted.is_some() {
            return;
        }
        let awake = self.awake_ms(now);
        self.last_event = now;
        self.awake_clock.record_activity(now.wall_ms, awake);
        self.silent = false;
        self.recheck_at = None;
        let delay = retry.retry_delay_ms.map(Duration::from_millis);
        let first = match &self.retrying {
            Some(r) => r.first,
            None => {
                self.episode += 1;
                now
            }
        };
        // A connection retry gives up after silence since this signal (and its announced delay);
        // any other cause after a fixed budget from the episode's first signal, held open past an
        // announced retry (its delay capped at that budget) plus a grace, and never moved earlier.
        let (deadline, gives_up_ms) = if is_terminal(&failure) {
            (now.at, now.wall_ms)
        } else if is_connection(&failure) {
            let window = self.connection_window(delay.unwrap_or_default());
            (now.at + window, now.wall_ms + ms(window))
        } else {
            let mut end = (
                first.at + self.budgets.retry,
                first.wall_ms + ms(self.budgets.retry),
            );
            if let Some(wait) = delay.map(|d| d.min(self.budgets.retry) + ANNOUNCED_RETRY_GRACE)
                && let Some(at) = now.at.checked_add(wait)
                && at > end.0
            {
                end = (at, now.wall_ms.saturating_add(ms(wait)));
            }
            if let Some(r) = self
                .retrying
                .as_ref()
                .filter(|r| !is_connection(&r.failure))
                && r.deadline > end.0
            {
                end = (r.deadline, r.gives_up_ms);
            }
            end
        };
        self.retrying = Some(Retrying {
            next_retry_ms: delay.map(|d| now.wall_ms.saturating_add(ms(d))),
            delay: delay.unwrap_or_default(),
            failure,
            retry,
            first,
            deadline,
            gives_up_ms,
        });
    }

    /// Model output (text, reasoning, an item, a request): the provider answers. Returns the
    /// retry it recovered from, if one was shown.
    pub fn on_output(&mut self, now: Now) -> Option<RetryEnd> {
        let awake = self.awake_ms(now);
        self.last_event = now;
        self.awake_clock.record_activity(now.wall_ms, awake);
        self.silent = false;
        self.recheck_at = None;
        let r = self.retrying.take()?;
        Some(RetryEnd {
            episode: self.episode,
            failure: r.failure,
            retry: r.retry,
            since_ms: r.first.wall_ms,
        })
    }

    /// Any other engine event of the run (usage, progress, a late item): not a recovery, but a
    /// sign of life. A connection retry's silence window starts again from here (v1
    /// ProviderRetryStallWatch.ts:186-192: only a whole silent window is a stall); the budget of
    /// any other cause does not move.
    pub fn on_activity(&mut self, now: Now) {
        let awake = self.awake_ms(now);
        self.last_event = now;
        self.awake_clock.record_activity(now.wall_ms, awake);
        self.silent = false;
        self.recheck_at = None;
        let window = self
            .retrying
            .as_ref()
            .filter(|r| is_connection(&r.failure))
            .map(|r| self.connection_window(r.delay));
        if let (Some(window), Some(r)) = (window, self.retrying.as_mut()) {
            r.deadline = now.at + window;
            r.gives_up_ms = now.wall_ms + ms(window);
        }
    }

    /// Look at the clock. With pending true (a tool, approval, question, planned sleep up to 12h,
    /// or background task of the run is pending) silence is expected and not shown. System sleep
    /// wakeup jumps (`> 60s`) reset the awake silence timer while preserving true last-activity.
    pub fn check(&mut self, now: Now, pending: bool) -> Check {
        let awake = self.awake_ms(now);
        self.awake_clock.observe_sample(now.wall_ms, awake);
        let planned_sleep = self.planned_sleeps.is_sleeping(awake);
        let pending = pending || !self.waiting_tools.is_empty() || planned_sleep;
        if self.exhausted.is_some() {
            return Check::Unchanged;
        }
        if let Some(r) = &self.retrying {
            if now.at < r.deadline {
                return Check::Unchanged;
            }
            let r = self.retrying.take().expect("retrying");
            let end = RetryEnd {
                episode: self.episode,
                failure: r.failure,
                retry: r.retry,
                since_ms: r.first.wall_ms,
            };
            self.exhausted = Some(end.clone());
            return Check::GiveUp(end);
        }
        let silence_ms = self.awake_clock.awake_silence_ms(awake);
        let due = Duration::from_millis(silence_ms) >= self.budgets.silence_notice;
        self.recheck_at =
            (due && pending).then(|| now.at + PENDING_RECHECK.min(self.budgets.silence_notice));
        let silent = due && !pending;
        if silent == self.silent {
            return Check::Unchanged;
        }
        self.silent = silent;
        Check::Changed
    }

    /// Registers a planned-sleep item (capped at 12h) that suppresses silence detection until
    /// expiry, the next step, or turn end.
    pub fn register_planned_sleep(
        &mut self,
        now: Now,
        id: &str,
        duration: Duration,
    ) -> Option<RetryEnd> {
        let awake = self.awake_ms(now);
        let requested_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.planned_sleeps.register(id, awake, requested_ms);
        self.on_output(now)
    }

    /// Clears a specific planned-sleep item when its wait ends.
    pub fn clear_planned_sleep(&mut self, now: Now, id: &str) {
        self.planned_sleeps.clear_item(id);
        self.on_activity(now);
    }

    /// Clears all tracked planned-sleep items on turn end.
    pub fn on_turn_end(&mut self) {
        self.planned_sleeps.on_turn_end();
        self.waiting_tools.clear();
    }

    /// True last-activity wall-clock timestamp (preserved across sleep wakeup resets).
    pub const fn last_activity_wall_ms(&self) -> i64 {
        self.awake_clock.last_activity_wall_ms()
    }

    /// The turn started (`waiting`) or ended waiting on a tool call that is no item of its own
    /// (Codex `sleep`). Tracked as a planned-sleep item capped at 12h and cleared on next step,
    /// end signal, or turn end.
    pub fn tool_wait(&mut self, now: Now, id: &str, waiting: bool) -> Option<RetryEnd> {
        if waiting {
            self.register_planned_sleep(
                now,
                id,
                Duration::from_millis(goat2_host_kit::awake_clock::MAX_PLANNED_SLEEP_MS),
            )
        } else {
            self.waiting_tools.remove(id);
            self.clear_planned_sleep(now, id);
            None
        }
    }

    /// The model writes (assistant, reasoning or plan text): output as [Self::on_output], and no
    /// tool call or planned sleep holds the turn any more.
    pub fn on_model_text(&mut self, now: Now) -> Option<RetryEnd> {
        self.waiting_tools.clear();
        self.planned_sleeps.on_next_step();
        self.on_output(now)
    }

    /// When [Self::check] should run next: the retry's deadline, the end of the silence window,
    /// or a later look while something is pending. None once silence is shown (the next engine
    /// event ends it) or the host gave up. Never a time a check already passed.
    pub fn next_check(&self) -> Option<Instant> {
        if self.exhausted.is_some() {
            return None;
        }
        if let Some(r) = &self.retrying {
            return Some(r.deadline);
        }
        if self.silent {
            return None;
        }
        let anchor =
            self.origin_at + Duration::from_millis(self.awake_clock.silence_anchor_awake_ms());
        let window = anchor + self.budgets.silence_notice;
        Some(self.recheck_at.map_or(window, |at| at.max(window)))
    }

    /// The retry the host gave up on (None before).
    pub fn exhausted_end(&self) -> Option<&RetryEnd> {
        self.exhausted.as_ref()
    }

    /// The failure the run ends with once the host gave up (None before).
    pub fn given_up(&self) -> Option<ProviderFailure> {
        self.exhausted
            .as_ref()
            .map(|end| exhausted_failure(end, &self.budgets))
    }

    /// Whether the card shows a wait now ([Self::view] is Some).
    pub fn shown(&self) -> bool {
        self.exhausted.is_some() || self.retrying.is_some() || self.silent
    }

    /// The episode a retry row of this run belongs to (for its item id).
    pub fn episode(&self) -> u32 {
        self.episode
    }

    /// The retry being waited on, if any: its failure, attempt and first signal (wall ms).
    pub fn retrying(&self) -> Option<(&ProviderFailure, &ProviderRetry, i64)> {
        self.retrying
            .as_ref()
            .map(|r| (&r.failure, &r.retry, r.first.wall_ms))
    }

    /// What the card shows.
    pub fn view(&self) -> Option<ProviderWait> {
        if let Some(end) = &self.exhausted {
            return Some(ProviderWait {
                state: ProviderWaitState::Exhausted,
                run_id: self.run_id.clone(),
                failure: Some(exhausted_failure(end, &self.budgets)),
                retry: Some(end.retry.clone()),
                since: iso(end.since_ms),
                next_retry_at: None,
                gives_up_at: None,
            });
        }
        if let Some(r) = &self.retrying {
            return Some(ProviderWait {
                state: ProviderWaitState::Retrying,
                run_id: self.run_id.clone(),
                failure: Some(r.failure.clone()),
                retry: Some(r.retry.clone()),
                since: iso(r.first.wall_ms),
                next_retry_at: r.next_retry_ms.map(iso),
                gives_up_at: Some(iso(r.gives_up_ms)),
            });
        }
        self.silent.then(|| ProviderWait {
            state: ProviderWaitState::Silent,
            run_id: self.run_id.clone(),
            failure: None,
            retry: None,
            since: iso(self.awake_clock.last_activity_wall_ms()),
            next_retry_at: None,
            gives_up_at: None,
        })
    }
}

/// The failure a run ends with when the host gave up on its retry.
pub fn exhausted_failure(end: &RetryEnd, budgets: &WaitBudgets) -> ProviderFailure {
    if is_terminal(&end.failure) {
        return ProviderFailure {
            retryable: Some(false),
            log: None,
            ..end.failure.clone()
        };
    }
    let why = if is_connection(&end.failure) {
        format!(
            "No answer from the provider for {} after a connection retry",
            minutes(budgets.connection_silence)
        )
    } else {
        format!("The provider kept failing for {}", minutes(budgets.retry))
    };
    ProviderFailure {
        class: end.failure.class.clone(),
        message: format!("{why}: {}", end.failure.message),
        code: end.failure.code.clone(),
        retryable: Some(false),
        reset_at: end.failure.reset_at.clone(),
        log: None,
    }
}

/// "15 minutes", "1 minute", or seconds below a minute (test budgets).
fn minutes(d: Duration) -> String {
    match d.as_secs() {
        s if s < 60 => format!("{s} seconds"),
        60..=119 => "1 minute".to_owned(),
        s => format!("{} minutes", s / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budgets() -> WaitBudgets {
        WaitBudgets {
            retry: Duration::from_secs(600),
            connection_silence: Duration::from_secs(900),
            silence_notice: Duration::from_secs(300),
        }
    }

    fn at(base: Instant, secs: u64) -> Now {
        Now {
            at: base + Duration::from_secs(secs),
            wall_ms: 1_000_000 + (secs as i64) * 1000,
        }
    }

    fn failure(class: ProviderFailureClass) -> ProviderFailure {
        ProviderFailure {
            class,
            message: "stream disconnected".into(),
            code: None,
            retryable: Some(true),
            reset_at: None,
            log: None,
        }
    }

    fn retry(attempt: u32, delay_ms: Option<u64>) -> ProviderRetry {
        ProviderRetry {
            attempt,
            max_attempts: Some(5),
            retry_delay_ms: delay_ms,
        }
    }

    fn watch(base: Instant) -> ProviderWatch {
        ProviderWatch::new(RunId::new("run_1"), budgets(), at(base, 0))
    }

    #[test]
    fn a_retry_the_account_cannot_pay_for_is_given_up_at_once_and_keeps_its_cause() {
        let base = Instant::now();
        let with_code = |code: &str| ProviderFailure {
            code: Some(code.into()),
            message: "The account needs credits.".into(),
            ..failure(ProviderFailureClass::ProviderError)
        };
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            with_code("insufficient_quota"),
            retry(1, Some(60_000)),
        );
        let Check::GiveUp(end) = w.check(at(base, 10), false) else {
            panic!("gives up at the first check")
        };
        let shown = exhausted_failure(&end, &budgets());
        assert_eq!(shown.message, "The account needs credits.");
        assert_eq!(shown.retryable, Some(false));

        let mut w = watch(base);
        w.on_retry(at(base, 10), with_code("rate_limit_error"), retry(1, None));
        assert!(
            !matches!(w.check(at(base, 60), false), Check::GiveUp(_)),
            "a limit that lifts by itself keeps its budget"
        );
    }

    #[test]
    fn a_connection_retry_gives_up_after_silence_since_its_last_signal() {
        let base = Instant::now();
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::TransportError),
            retry(1, Some(2000)),
        );
        let view = w.view().unwrap();
        assert_eq!(view.state, ProviderWaitState::Retrying);
        assert_eq!(view.retry.as_ref().unwrap().attempt, 1);
        assert_eq!(view.next_retry_at, Some(iso(at(base, 12).wall_ms)));
        // A second attempt moves the window: 900 s of silence plus its 3 s delay from 100 s.
        w.on_retry(
            at(base, 100),
            failure(ProviderFailureClass::TransportError),
            retry(2, Some(3000)),
        );
        assert_eq!(
            w.next_check(),
            Some(base + Duration::from_secs(1003)),
            "window restarts at the last signal"
        );
        assert_eq!(
            w.view().unwrap().gives_up_at,
            Some(iso(at(base, 1003).wall_ms))
        );
        assert_eq!(w.check(at(base, 1002), false), Check::Unchanged);
        let Check::GiveUp(end) = w.check(at(base, 1003), false) else {
            panic!("gives up")
        };
        assert_eq!(end.retry.attempt, 2);
        assert_eq!(end.since_ms, at(base, 10).wall_ms, "since the first signal");
        let view = w.view().unwrap();
        assert_eq!(view.state, ProviderWaitState::Exhausted);
        assert!(
            view.failure
                .unwrap()
                .message
                .starts_with("No answer from the provider for 15 minutes")
        );
        assert_eq!(w.next_check(), None);
        // Nothing moves an exhausted wait.
        w.on_retry(
            at(base, 1004),
            failure(ProviderFailureClass::TransportError),
            retry(3, None),
        );
        assert_eq!(w.view().unwrap().state, ProviderWaitState::Exhausted);
    }

    #[test]
    fn activity_restarts_a_connection_retrys_window_but_not_another_causes_budget() {
        let base = Instant::now();
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::TransportError),
            retry(1, Some(2000)),
        );
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(912)));
        // Usage or a late item 800 s later: alive, so a whole window from there.
        w.on_activity(at(base, 800));
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(1702)));
        assert_eq!(
            w.view().unwrap().gives_up_at,
            Some(iso(at(base, 1702).wall_ms))
        );
        assert_eq!(w.check(at(base, 912), false), Check::Unchanged);
        assert_eq!(
            w.view().unwrap().state,
            ProviderWaitState::Retrying,
            "not a recovery"
        );
        let mut other = watch(base);
        other.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::UsageLimit),
            retry(1, None),
        );
        other.on_activity(at(base, 500));
        assert_eq!(other.next_check(), Some(base + Duration::from_secs(610)));
        assert!(other.given_up().is_none());
        assert!(matches!(
            other.check(at(base, 610), false),
            Check::GiveUp(_)
        ));
        assert!(
            other
                .given_up()
                .unwrap()
                .message
                .starts_with("The provider kept failing")
        );
    }

    #[test]
    fn an_announced_retry_past_the_budget_is_waited_for_and_the_deadline_never_moves_earlier() {
        let base = Instant::now();
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::ProviderError),
            retry(1, None),
        );
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(610)));
        // At 500 s the provider names a 300 s wait: the attempt at 800 s plus 60 s of grace.
        w.on_retry(
            at(base, 500),
            failure(ProviderFailureClass::ProviderError),
            retry(2, Some(300_000)),
        );
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(860)));
        assert_eq!(
            w.view().unwrap().gives_up_at,
            Some(iso(at(base, 860).wall_ms))
        );
        // A later attempt with no announced wait keeps the later deadline.
        w.on_retry(
            at(base, 520),
            failure(ProviderFailureClass::ProviderError),
            retry(3, None),
        );
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(860)));
        assert_eq!(w.check(at(base, 859), false), Check::Unchanged);
        assert!(matches!(w.check(at(base, 860), false), Check::GiveUp(_)));
        // An absurd announced wait is capped at the budget (600 s) plus the grace.
        let mut huge = watch(base);
        huge.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::ProviderError),
            retry(1, Some(u64::MAX)),
        );
        assert_eq!(huge.next_check(), Some(base + Duration::from_secs(670)));
    }

    #[test]
    fn another_cause_gives_up_a_fixed_budget_after_its_first_signal() {
        let base = Instant::now();
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::ProviderError),
            retry(1, None),
        );
        w.on_retry(
            at(base, 500),
            failure(ProviderFailureClass::ProviderError),
            retry(2, None),
        );
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(610)));
        assert!(matches!(w.check(at(base, 610), false), Check::GiveUp(_)));
    }

    #[test]
    fn model_output_ends_a_retry_and_the_next_failure_is_a_new_episode() {
        let base = Instant::now();
        let mut w = watch(base);
        w.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::TransportError),
            retry(1, None),
        );
        assert_eq!(w.episode(), 1);
        let end = w.on_output(at(base, 20)).expect("recovered");
        assert_eq!((end.episode, end.retry.attempt), (1, 1));
        assert!(w.view().is_none());
        assert!(
            w.on_output(at(base, 21)).is_none(),
            "nothing to recover from"
        );
        w.on_retry(
            at(base, 30),
            failure(ProviderFailureClass::TransportError),
            retry(1, None),
        );
        assert_eq!(w.episode(), 2);
        assert_eq!(w.view().unwrap().since, iso(at(base, 30).wall_ms));
    }

    #[test]
    fn silence_is_shown_only_while_nothing_is_pending_and_ends_with_any_event() {
        let base = Instant::now();
        let mut w = watch(base);
        assert_eq!(w.check(at(base, 299), false), Check::Unchanged);
        // A tool runs: silence is expected, and the next look is later, never in the past.
        assert_eq!(w.check(at(base, 400), true), Check::Unchanged);
        assert!(w.view().is_none());
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(430)));
        assert_eq!(w.check(at(base, 401), false), Check::Changed);
        let view = w.view().unwrap();
        assert_eq!(view.state, ProviderWaitState::Silent);
        assert_eq!(view.since, iso(at(base, 0).wall_ms));
        assert!(view.failure.is_none() && view.gives_up_at.is_none());
        // Shown: no timer until the next engine event; silence never gives up on its own.
        assert_eq!(w.next_check(), None);
        assert_eq!(w.check(at(base, 100_000), false), Check::Unchanged);
        w.on_activity(at(base, 100_001));
        assert!(w.view().is_none());
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(100_301)));
        // A pending tool also clears a shown notice at the next check.
        assert_eq!(w.check(at(base, 100_301), false), Check::Changed);
        assert_eq!(w.check(at(base, 100_302), true), Check::Changed);
        assert!(w.view().is_none());
    }

    #[test]
    fn the_failure_a_run_ends_with_names_the_cause_and_the_wait() {
        let end = RetryEnd {
            episode: 1,
            failure: failure(ProviderFailureClass::TransportError),
            retry: retry(3, None),
            since_ms: 0,
        };
        let f = exhausted_failure(&end, &budgets());
        assert_eq!(f.class, ProviderFailureClass::TransportError);
        assert_eq!(f.retryable, Some(false));
        assert_eq!(
            f.message,
            "No answer from the provider for 15 minutes after a connection retry: stream disconnected"
        );
        let other = RetryEnd {
            failure: failure(ProviderFailureClass::UsageLimit),
            ..end
        };
        assert!(
            exhausted_failure(&other, &budgets())
                .message
                .starts_with("The provider kept failing for 10 minutes")
        );
    }

    #[test]
    fn a_tool_the_turn_waits_on_is_pending_until_it_ends() {
        let base = Instant::now();
        let mut w = watch(base);
        // Codex `sleep` at 10 s, for longer than the notice window.
        assert!(w.tool_wait(at(base, 10), "sleep-1", true).is_none());
        assert_eq!(w.check(at(base, 400), false), Check::Unchanged);
        assert!(w.view().is_none(), "a sleeping turn is not silent");
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(430)));
        // It ends at 900 s: alive then, so a whole window from there.
        w.tool_wait(at(base, 900), "sleep-1", false);
        assert_eq!(w.next_check(), Some(base + Duration::from_secs(1200)));
        assert_eq!(w.check(at(base, 1199), false), Check::Unchanged);
        assert_eq!(w.check(at(base, 1200), false), Check::Changed);
        assert_eq!(w.view().unwrap().since, iso(at(base, 900).wall_ms));
        // Starting one is the model's output: it ends a shown retry.
        let mut r = watch(base);
        r.on_retry(
            at(base, 10),
            failure(ProviderFailureClass::TransportError),
            retry(1, None),
        );
        assert!(r.tool_wait(at(base, 20), "sleep-2", true).is_some());
        assert!(r.view().is_none());
    }

    #[test]
    fn model_text_settles_a_tool_wait_whose_end_never_came() {
        let base = Instant::now();
        let mut w = watch(base);
        w.tool_wait(at(base, 10), "sleep-1", true);
        // Other signs of life leave it open.
        w.on_activity(at(base, 20));
        w.on_output(at(base, 30));
        assert_eq!(w.check(at(base, 400), false), Check::Unchanged);
        assert!(w.view().is_none());
        // The model writes: no tool holds the turn any more.
        w.on_model_text(at(base, 500));
        assert_eq!(w.check(at(base, 800), false), Check::Changed);
        assert_eq!(w.view().unwrap().since, iso(at(base, 500).wall_ms));
    }

    #[test]
    fn wakeup_jump_resets_silence_timer_but_preserves_true_last_activity_and_planned_sleep() {
        let base = Instant::now();
        let mut w = watch(base);
        // 250s awake (still under 300s notice window).
        assert_eq!(w.check(at(base, 250), false), Check::Unchanged);
        // System sleeps for 10 minutes: wall_ms jumps +600s while awake instant advances +5s.
        let after_wake = Now {
            at: base + Duration::from_secs(255),
            wall_ms: at(base, 250).wall_ms + 605_000,
        };
        assert_eq!(w.check(after_wake, false), Check::Unchanged);
        // Silence timer reset at awake=255s, so 299s later (awake=554s) it is still not silent.
        let before_due = Now {
            at: base + Duration::from_secs(554),
            wall_ms: after_wake.wall_ms + 299_000,
        };
        assert_eq!(w.check(before_due, false), Check::Unchanged);
        // At awake=555s (300s after wakeup reset), silence fires with the TRUE last_activity_wall_ms.
        let at_due = Now {
            at: base + Duration::from_secs(555),
            wall_ms: after_wake.wall_ms + 300_000,
        };
        assert_eq!(w.check(at_due, false), Check::Changed);
        assert_eq!(w.view().unwrap().since, iso(at(base, 0).wall_ms));
        assert_eq!(w.last_activity_wall_ms(), at(base, 0).wall_ms);

        // Planned sleep suppresses silence up to 12h cap and clears on next step / turn end.
        let mut ps = watch(base);
        ps.register_planned_sleep(at(base, 10), "sleep_long", Duration::from_secs(20 * 3600));
        assert_eq!(
            ps.check(at(base, 10 + 12 * 3600 - 1), false),
            Check::Unchanged
        );
        // Past 12h cap, silence is no longer suppressed.
        assert_eq!(ps.check(at(base, 10 + 12 * 3600), false), Check::Changed);
        // Next step clears planned sleep immediately.
        ps.register_planned_sleep(at(base, 50_000), "sleep_step", Duration::from_secs(3600));
        ps.on_model_text(at(base, 50_001));
        assert_eq!(ps.check(at(base, 50_301), false), Check::Changed);
    }
}
