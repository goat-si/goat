//! The session's native goal (the server's `opencode.goal` RPC and its `goal` command, OpenCode 2.2.5+).
//!
//! The RPC only reads: `get` answers the goal, and `rpc.opencode.goal.changed` carries every change. The
//! server changes a goal through the `goal` command: an objective, `pause`, `resume` or `clear`. An objective
//! and `resume` start work: as the turn GOAT sent the command for, or as background work that the
//! session offers like any other wake.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{GoalControlAction, ProviderGoal, ProviderGoalStatus};
use goat2_engine_api::{
    CodexGoalCommand, EngineError, EngineGoalControlResult, TurnOutcome, TurnStartResult,
    codex_goal_command,
};
use serde_json::Value;

use super::Inner;
use super::api::ApiError;
use super::control::Failure;
use super::state::{State, data};
use crate::seam::{Input, LogLevel};
use crate::v2::capabilities::supports_native_goals;

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const CHANGED: &str = "rpc.opencode.goal.changed";

/// What the session knows of its goal.
#[derive(Default)]
pub(super) struct GoalState {
    /// None until the server told it.
    known: Option<Option<ProviderGoal>>,
    /// Moves with every change, so an answer that was asked for before one is not taken over it.
    revision: u64,
}

/// The server's goal in the contract's words. Err: not a goal this build can read.
fn parse(value: &Value) -> Result<Option<ProviderGoal>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    let objective = value["objective"].as_str().filter(|text| !text.is_empty());
    let status = match value["status"].as_str() {
        Some("active") => ProviderGoalStatus::Active,
        Some("paused") => ProviderGoalStatus::Paused,
        Some("complete") => ProviderGoalStatus::Complete,
        _ => return Err(()),
    };
    Ok(Some(ProviderGoal {
        objective: objective.ok_or(())?.to_owned(),
        status,
        tokens_used: None,
        token_budget: None,
        time_used_seconds: None,
        checks: Some(value["rounds"].as_u64().ok_or(())?),
        last_check: value["reason"].as_str().map(str::to_owned),
    }))
}

fn is_active(goal: Option<&ProviderGoal>) -> bool {
    goal.is_some_and(|goal| goal.status == ProviderGoalStatus::Active)
}

fn transport(message: &str) -> EngineError {
    EngineError::Transport(message.to_owned())
}

impl Inner {
    fn set_goal(&self, st: &mut State, goal: Option<ProviderGoal>) {
        st.goal.revision += 1;
        if st.goal.known.as_ref() != Some(&goal) {
            st.goal.known = Some(goal.clone());
            self.sink.goal_updated(goal);
        }
    }

    /// The goal changed. A change this build cannot read is asked for again.
    pub(super) fn on_goal_changed(self: &Arc<Self>, st: &mut State, event: &Value) {
        if !supports_native_goals(&self.version) {
            return;
        }
        match parse(&data(event)["goal"]) {
            Ok(goal) => self.set_goal(st, goal),
            Err(()) => {
                st.goal.revision += 1;
                self.refresh_goal();
            }
        }
    }

    /// Read the goal in the background: when a session resumes, and after the stream was gone.
    pub(super) fn refresh_goal(self: &Arc<Self>) {
        if !supports_native_goals(&self.version) {
            return;
        }
        let inner = self.clone();
        tokio::spawn(async move {
            if inner.read_goal().await.is_err() && !inner.st().closed {
                inner
                    .sink
                    .log(LogLevel::Warn, "OpenCode 2 goal could not be read");
            }
        });
    }

    /// The goal as the server has it now. A change that arrives meanwhile is newer and wins.
    async fn read_goal(&self) -> Result<Option<ProviderGoal>, ApiError> {
        let revision = self.st().goal.revision;
        let read = self.api.goal_get(&self.engine_ref, &self.cfg.cwd);
        let answer = self.call(READ_TIMEOUT, read).await?;
        let goal = parse(&answer).map_err(|()| ApiError::Malformed)?;
        let mut st = self.st();
        if st.goal.revision != revision
            && let Some(newer) = st.goal.known.clone()
        {
            return Ok(newer);
        }
        self.set_goal(&mut st, goal.clone());
        Ok(goal)
    }

    /// Pause, resume or clear the goal without a chat message. Work that a resume starts arrives as
    /// background work.
    pub(super) async fn goal_control(
        self: &Arc<Self>,
        action: GoalControlAction,
    ) -> Result<EngineGoalControlResult, EngineError> {
        if !supports_native_goals(&self.version) {
            return Err(EngineError::Unsupported(
                "goals need OpenCode 2.2.5 or newer".into(),
            ));
        }
        let word = match action {
            GoalControlAction::Pause => "pause",
            GoalControlAction::Clear => "clear",
            GoalControlAction::Resume => {
                {
                    let st = self.st();
                    if st.active.is_some()
                        || st.starting
                        || st.recovering
                        || st.wakes.last().is_some_and(|wake| wake.running)
                    {
                        return Err(EngineError::NotAllowed(
                            "OpenCode is already working; wait for it to finish before resuming the goal"
                                .into(),
                        ));
                    }
                }
                // The goal's work uses GOAT's tools, which a restarted server no longer knows.
                if self.ensure_mcp().await.is_err() {
                    return Err(transport(
                        "OpenCode 2 could not connect the GOAT MCP server",
                    ));
                }
                "resume"
            }
        };
        if self.st().closed {
            return Err(transport("OpenCode 2 session is closed"));
        }
        let command = self.api.session_command(&self.engine_ref, "goal", word);
        let changed = match self.call(COMMAND_TIMEOUT, command).await {
            Ok(()) => true,
            // The goal was not in the state this action starts from: it may be done already.
            Err(error) if error.command_refused() => false,
            Err(_) => return Err(transport("OpenCode 2 did not confirm the goal change")),
        };
        let goal = self
            .read_goal()
            .await
            .map_err(|_| transport("OpenCode 2 goal could not be read"))?;
        let refused = |message: &str| Err(EngineError::NotAllowed(message.to_owned()));
        match action {
            GoalControlAction::Resume if !changed => {
                refused("OpenCode has no paused goal to resume")
            }
            GoalControlAction::Pause if !changed && is_active(goal.as_ref()) => {
                refused("OpenCode did not pause the goal")
            }
            GoalControlAction::Clear if !changed && goal.is_some() => {
                refused("OpenCode did not clear the goal")
            }
            _ => Ok(EngineGoalControlResult {
                goal,
                cleared: changed && action == GoalControlAction::Clear,
                resumed_turn_id: None,
            }),
        }
    }

    /// What a message that is only a goal command asks for. None: an ordinary message.
    pub(super) fn goal_command<'a>(&self, inputs: &'a [Input]) -> Option<CodexGoalCommand<'a>> {
        match inputs {
            [input] if input.attachments.is_empty() && supports_native_goals(&self.version) => {
                codex_goal_command(&input.text)
            }
            _ => None,
        }
    }

    /// A goal command that starts no work: show, pause or clear. The turn ends with its answer.
    pub(super) async fn run_goal_command(
        self: &Arc<Self>,
        action: Option<GoalControlAction>,
    ) -> Result<TurnStartResult, Failure> {
        let done = match action {
            None => self
                .read_goal()
                .await
                .map(drop)
                .map_err(|_| transport("OpenCode 2 goal could not be read")),
            Some(action) => self.goal_control(action).await.map(drop),
        };
        done.map_err(|error| Failure::Helper(super::control::message_of(&error)))?;
        if self.st().closed {
            return Ok(TurnStartResult::Declined {
                reason: "OpenCode 2 session is closed".into(),
            });
        }
        let id = format!("{}:goal:{}", self.engine_ref, uuid::Uuid::new_v4());
        self.sink.turn_finished(&id, TurnOutcome::Done);
        Ok(TurnStartResult::Accepted { turn_id: id })
    }
}

#[cfg(test)]
#[path = "goal_tests.rs"]
mod tests;
