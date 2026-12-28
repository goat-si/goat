//! The session's native goal. `session/goalChanged` carries the whole goal on every change, and `goal/pause`,
//! `goal/resume` and `goal/clear` are answered at admission: what they did arrives as a change. A resumed goal
//! starts a turn of Muse's own, which the session offers like any other background work.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{GoalControlAction, ProviderGoal, ProviderGoalStatus};
use goat2_engine_api::{EngineError, EngineEvent, EngineGoalControlResult};
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use super::notify::string;
use super::state::State;
use super::turns::STOPPED_EARLY;
use super::{COMMAND_TIMEOUT, Inner};
use crate::jsonl::WriteCancel;
use crate::muse::wire::MspError;

/// How long an admitted change may take to be reported before the goal is read.
const REPORT_WAIT: Duration = Duration::from_secs(1);

/// None until Muse told the goal: a resumed session is not told the one it already has.
pub(super) type KnownGoal = watch::Sender<Option<Option<ProviderGoal>>>;

/// Muse's goal in the contract's words. Its status is free text: one this build does not know is kept.
fn parse(value: &Value) -> Result<Option<ProviderGoal>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    let objective = string(value, "objective").filter(|text| !text.is_empty());
    let status = match string(value, "status").ok_or(())? {
        "completed" => "complete",
        "usageLimited" => "usage_limited",
        "budgetLimited" => "budget_limited",
        other => other,
    };
    Ok(Some(ProviderGoal {
        objective: objective.ok_or(())?.to_owned(),
        status: serde_json::from_value(json!(status)).map_err(|_| ())?,
        tokens_used: None,
        token_budget: None,
        time_used_seconds: None,
        checks: None,
        last_check: None,
    }))
}

/// Whether `goal` is where `action` leads.
fn reached(action: GoalControlAction, goal: Option<&ProviderGoal>) -> bool {
    let is_active = goal.is_some_and(|goal| goal.status == ProviderGoalStatus::Active);
    match action {
        GoalControlAction::Pause => !is_active,
        GoalControlAction::Resume => is_active,
        GoalControlAction::Clear => goal.is_none(),
    }
}

impl Inner {
    fn set_goal(&self, state: &State, goal: Option<ProviderGoal>) {
        let goal = goal.map(|mut goal| {
            goal.objective = self.relay.scrub_text(&goal.objective);
            goal
        });
        let changed = state.goal.send_replace(Some(goal.clone())) != Some(goal.clone());
        if changed {
            self.relay
                .push(&self.events, EngineEvent::GoalUpdated { goal });
        }
    }

    /// `session/goalChanged`: the goal is the session's, whether or not a turn runs. One that cannot be read
    /// changes nothing.
    pub(super) fn on_goal_changed(&self, state: &State, p: &Value) {
        if let Some(Ok(goal)) = p.get("goal").map(parse) {
            self.set_goal(state, goal);
        }
    }

    /// The goal from the session's folded state.
    pub(super) async fn read_goal(&self) -> Result<Option<ProviderGoal>, EngineError> {
        let failed = || EngineError::Transport("Muse did not report the goal".into());
        let mut changes = self.lock().goal.subscribe();
        let params = json!({ "sessionId": self.engine_ref, "excludeItems": false });
        let read = self
            .client
            .request("session/read", Some(params), COMMAND_TIMEOUT)
            .await
            .map_err(|_| failed())?;
        let goal = read.pointer("/history/snapshot/state/goal");
        let goal = goal.map(parse).and_then(Result::ok).ok_or_else(failed)?;
        let state = self.lock();
        // A change that arrived meanwhile is newer.
        if !changes.has_changed().unwrap_or(false) {
            self.set_goal(&state, goal);
        }
        let known = changes.borrow_and_update().clone();
        known.ok_or_else(failed)
    }

    /// `cancel` gives the change up while it is not written. After that Muse has it, and its answer is awaited.
    pub(super) async fn goal_control(
        self: &Arc<Self>,
        action: GoalControlAction,
        cancel: Option<Arc<WriteCancel>>,
    ) -> Result<EngineGoalControlResult, EngineError> {
        let (mut changes, before) = {
            let state = self.lock();
            if state.closed {
                return Err(EngineError::Unavailable("Muse host is closed".into()));
            }
            if action == GoalControlAction::Resume
                && (state.active.is_some() || state.starting || state.wake.is_some())
            {
                return Err(EngineError::NotAllowed(
                    "Muse is already working; wait for it to finish before resuming the goal"
                        .into(),
                ));
            }
            let changes = state.goal.subscribe();
            let before = changes.borrow().clone();
            (changes, before)
        };
        let method = match action {
            GoalControlAction::Pause => "goal/pause",
            GoalControlAction::Resume => "goal/resume",
            GoalControlAction::Clear => "goal/clear",
        };
        let answer = self.command_until(method, Map::new(), None, None, cancel);
        let admitted = match answer.await {
            Ok(_) => true,
            Err(MspError::Cancelled) => {
                return Err(EngineError::NotAllowed(STOPPED_EARLY.into()));
            }
            // Not in the state this action starts from: it may be done already.
            Err(MspError::Remote { kind, .. }) if kind == "commandRejected" => false,
            Err(MspError::Remote { kind, .. }) if kind == "methodNotFound" => {
                return Err(EngineError::Unsupported("goals need a newer Muse".into()));
            }
            Err(_) => {
                return Err(EngineError::Transport(
                    "Muse did not confirm the goal change".into(),
                ));
            }
        };
        let reported = changes
            .wait_for(|goal| (goal.as_ref()).is_some_and(|goal| reached(action, goal.as_ref())));
        let wait = if admitted {
            REPORT_WAIT
        } else {
            Duration::ZERO
        };
        let reported = match tokio::time::timeout(wait, reported).await {
            Ok(Ok(goal)) => goal.clone(),
            _ => None,
        };
        let goal = match reported {
            Some(goal) => goal,
            None => self.read_goal().await?,
        };
        let is_done =
            reached(action, goal.as_ref()) || (admitted && action == GoalControlAction::Resume);
        if !is_done {
            return Err(EngineError::NotAllowed(match action {
                GoalControlAction::Pause => "Muse did not pause the goal".into(),
                GoalControlAction::Clear => "Muse did not clear the goal".into(),
                GoalControlAction::Resume => "Muse has no paused goal to resume".into(),
            }));
        }
        Ok(EngineGoalControlResult {
            goal,
            cleared: admitted && action == GoalControlAction::Clear && before != Some(None),
            resumed_turn_id: None,
        })
    }
}
