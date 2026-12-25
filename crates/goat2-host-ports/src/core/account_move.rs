//! Rules of a thread's move to another account of its provider (goat-si/goat#7245), read from its log. The marks a
//! move leaves there are in goat2_contracts::account_move.

use std::collections::{BTreeSet, HashMap};

use goat2_contracts::account_move::is_continue_input;
use goat2_contracts::{
    InputId, InputSource, LogEvent, LogLine, ProviderGoal, ProviderGoalStatus, QueuedInput,
    RequestKind, RequestOpened, RunId, RunOutcome,
};

use super::usage_limit::{
    parse_usage_limit_run_id, retry_origin_run_of_input, usage_limit_reset_unknown,
};
use crate::thread_rules::parse_ms;

/// What the agent is asked to do on the new account after its turn was stopped. objective is the goal the switch
/// ended, which only the agent can carry on.
pub fn continue_text(objective: Option<&str>) -> String {
    let mut text = "GOAT moved this thread to another account of the same provider, which stopped the previous turn. Continue that work from where it stopped. Before you repeat a step that changes something, check whether it already ran.".to_owned();
    if let Some(objective) = objective {
        text.push_str(&format!(
            " The goal of the thread is still: {}",
            objective.trim()
        ));
    }
    text
}

/// What a thread still works toward when it moves. A usage limit itself stops a Codex goal, which then goes on too.
pub fn open_objective(goal: Option<&ProviderGoal>) -> Option<&str> {
    goal.filter(|goal| {
        matches!(
            goal.status,
            ProviderGoalStatus::Active | ProviderGoalStatus::UsageLimited
        )
    })
    .map(|goal| goal.objective.trim())
    .filter(|objective| !objective.is_empty())
}

/// The order of the queue with the work a move carries on first, or None when it is in that order already.
pub fn moved_work_first(queue: &[QueuedInput]) -> Option<Vec<InputId>> {
    let moved = |id: &InputId| is_continue_input(id) || retry_origin_run_of_input(id).is_some();
    let ids = || queue.iter().map(|queued| queued.input_id.clone());
    let order: Vec<InputId> = (ids().filter(moved))
        .chain(ids().filter(|id| !moved(id)))
        .collect();
    (!order.iter().eq(queue.iter().map(|queued| &queued.input_id))).then_some(order)
}

/// An account is not tried again before this much time after its limit, whatever reset it stated.
const RETRY_NOT_BEFORE_MS: i64 = 5 * 60 * 1000;

/// The accounts a thread stopped at a limit already used for the work it is stopped at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LimitTrail {
    /// The account the latest limit was reached on. Another one than the thread's now means that a move ended
    /// between the switch and the retry.
    pub latest: Option<String>,
    /// Every account that reached a limit since the last completed run or the last new message of a person. One
    /// whose stated reset has passed counts as fresh again.
    pub at_limit: BTreeSet<String>,
}

impl LimitTrail {
    /// Reads the trail back from the end of the log. current is the thread's account now.
    pub fn read(lines: &[LogLine], current: &str, now_ms: i64) -> Self {
        let mut trail = Self::default();
        let mut account = current.to_owned();
        // A limit counts for the account its run started on: its request can be opened again after a switch.
        let mut of_run: HashMap<RunId, (&RequestOpened, &str)> = HashMap::new();
        let mut seen = BTreeSet::new();
        let mut first = true;
        for line in lines.iter().rev() {
            match &line.event {
                LogEvent::ProviderSwitched(switched) => {
                    account = switched.from_provider_instance_id.to_string();
                }
                LogEvent::RequestOpened(request) if request.kind == RequestKind::UsageLimit => {
                    match parse_usage_limit_run_id(&request.request_id) {
                        Some(run) => {
                            of_run.entry(run).or_insert((request, &line.at));
                        }
                        None => {
                            trail.note(&account, request, &line.at, now_ms, &mut seen, first);
                            first = false;
                        }
                    }
                }
                LogEvent::RunStarted(started) => {
                    if let Some((request, at)) = of_run.remove(&started.run_id) {
                        trail.note(&account, request, at, now_ms, &mut seen, first);
                        first = false;
                    }
                }
                LogEvent::RunFinished(finished) if finished.outcome == RunOutcome::Completed => {
                    break;
                }
                LogEvent::InputAccepted(input)
                    if !matches!(input.from, InputSource::System | InputSource::Child { .. })
                        && retry_origin_run_of_input(&input.input_id).is_none() =>
                {
                    break;
                }
                _ => {}
            }
        }
        trail
    }

    fn note(
        &mut self,
        account: &str,
        request: &RequestOpened,
        at: &str,
        now_ms: i64,
        seen: &mut BTreeSet<String>,
        latest: bool,
    ) {
        if latest {
            self.latest = Some(account.to_owned());
        }
        // Walking back, the first limit of an account is its latest one.
        if !seen.insert(account.to_owned()) {
            return;
        }
        let not_before = parse_ms(at)
            .unwrap_or(now_ms)
            .saturating_add(RETRY_NOT_BEFORE_MS);
        let reset = (!usage_limit_reset_unknown(request))
            .then(|| request.expires_at.as_deref().and_then(parse_ms))
            .flatten();
        if reset.is_none_or(|reset| reset.max(not_before) > now_ms) {
            self.at_limit.insert(account.to_owned());
        }
    }
}

#[cfg(test)]
#[path = "account_move_tests.rs"]
mod tests;
