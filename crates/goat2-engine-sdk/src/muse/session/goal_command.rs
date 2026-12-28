//! A typed `/goal`. MSP reads a prompt's text as plain words, so the command goes out as the goal method it
//! names. An objective and `resume` start work: the turn Muse names for it is the run's. The rest ends at once.
//! No goal method carries GOAT's instructions, so an unsent preamble waits for the next prompt.

use std::sync::Arc;

use goat2_contracts::GoalControlAction;
use goat2_engine_api::{
    CodexGoalCommand, EngineError, EngineInput, EngineInputKind, SendGate, TurnSettings,
    TurnStartResult, codex_goal_command,
};
use serde_json::{Map, Value, json};

use super::Inner;
use super::state::State;
use super::turns::{
    STOPPED_EARLY, admission_failed, declined, drain, prepare, start_cancel, stop_admitted, unknown,
};
use crate::muse::wire::{MspError, mint_command_id};

/// What a message that is only a goal command asks for. None: an ordinary message.
pub(super) fn parse(inputs: &[EngineInput]) -> Option<CodexGoalCommand<'_>> {
    match inputs {
        [input] if input.attachments.is_empty() && input.kind == EngineInputKind::Prompt => {
            codex_goal_command(input.authored_text.as_deref().unwrap_or(&input.text))
        }
        _ => None,
    }
}

/// Runs between `starting = true` and its reset, as `turns::admit` does.
pub(super) async fn start(
    inner: &Arc<Inner>,
    command: CodexGoalCommand<'_>,
    settings: &TurnSettings,
    gate: Option<Arc<dyn SendGate>>,
    epoch: u64,
) -> TurnStartResult {
    let mut params = Map::new();
    let (method, refused) = match command {
        CodexGoalCommand::Show => {
            return control(inner, settings, None).await;
        }
        CodexGoalCommand::Pause => {
            return control(inner, settings, Some(GoalControlAction::Pause)).await;
        }
        CodexGoalCommand::Clear => {
            return control(inner, settings, Some(GoalControlAction::Clear)).await;
        }
        CodexGoalCommand::Resume => ("goal/resume", "Muse has no paused goal to resume"),
        CodexGoalCommand::Set(objective) => {
            params.insert("objective".into(), json!(objective));
            ("goal/set", "Muse did not take the goal")
        }
    };
    // Its work runs in the thread's mode and with its model, like a prompt's.
    let config = match prepare(inner, settings, epoch).await {
        Ok(config) => config,
        Err(refused) => return refused,
    };
    let id = mint_command_id();
    {
        let mut state = inner.lock();
        if state.start_stopped {
            return declined(STOPPED_EARLY);
        }
        inner.begin_turn(&mut state, &id);
    }
    let cancel = Some(start_cancel(inner));
    let answer = inner
        .command_until(method, params, Some(id.clone()), gate, cancel)
        .await;
    drop(config);
    let ack = match answer {
        Ok(ack) => ack,
        Err(error) if is_remote(&error, "methodNotFound") => {
            // Nothing was admitted, so the next prompt may run.
            admission_failed(inner, &error, false);
            return declined("goals need a newer Muse");
        }
        Err(error) => {
            let is_refusal = is_remote(&error, "commandRejected");
            let result = admission_failed(inner, &error, true);
            return if is_refusal {
                declined(refused)
            } else {
                result
            };
        }
    };
    let mut state = inner.lock();
    let stopped = state.start_stopped;
    let Some(turn) = state.active.as_mut().filter(|turn| turn.id == id) else {
        return unknown("Muse host exited while the goal was set");
    };
    // Muse was at work already: that turn goes on with the goal.
    let native = ack.get("turnId").and_then(Value::as_str);
    let native = native.map(str::to_owned).or(turn.adopted_wake.clone());
    turn.admitted = true;
    if let Some(native) = &native {
        turn.native.clone_from(native);
        // A wake turn it took over is stopped as the turn itself, not once more as a joined one.
        turn.joined.remove(native);
    }
    if !stopped {
        inner.turn_started(settings.run_id.clone(), &id);
    }
    if native.is_none() {
        // The goal is kept and no turn works on it. One that starts later is offered as background work.
        inner.end_idle_turn(&mut state, stopped);
        return TurnStartResult::Accepted { turn_id: id };
    }
    drain(inner, &mut state, &id);
    drop(state);
    if stopped {
        stop_admitted(inner, &id);
    }
    TurnStartResult::Accepted { turn_id: id }
}

fn is_remote(error: &MspError, expected: &str) -> bool {
    matches!(error, MspError::Remote { kind, .. } if kind == expected)
}

/// A command that starts no work: its run ends with the answer. No action reads the goal. A stop ends a
/// read. A change Muse already has is awaited, so that no later command can overtake it.
async fn control(
    inner: &Arc<Inner>,
    settings: &TurnSettings,
    action: Option<GoalControlAction>,
) -> TurnStartResult {
    let cancel = start_cancel(inner);
    let done = match action {
        Some(action) => inner.goal_control(action, Some(cancel)).await.map(drop),
        None => tokio::select! {
            biased;
            () = cancel.cancelled() => return declined(STOPPED_EARLY),
            goal = inner.read_goal() => goal.map(drop),
        },
    };
    if let Err(error) = done {
        return declined(&match error {
            EngineError::Unavailable(reason)
            | EngineError::Unsupported(reason)
            | EngineError::NotAllowed(reason)
            | EngineError::Transport(reason) => reason,
            other => other.to_string(),
        });
    }
    let stopped = {
        let state = inner.lock();
        if state.closed {
            return declined("Muse host is closed");
        }
        state.start_stopped
    };
    let id = mint_command_id();
    // A stopped turn is not announced.
    if !stopped {
        inner.turn_started(settings.run_id.clone(), &id);
    }
    inner.finish_idle(&id, if stopped { "interrupted" } else { "done" });
    TurnStartResult::Accepted { turn_id: id }
}

impl Inner {
    fn finish_idle(&self, turn_id: &str, outcome: &str) {
        let outcome = json!({ "type": outcome });
        self.emit(json!({ "type": "turn_finished", "turnId": turn_id, "outcome": outcome }));
    }

    /// Ends the turn before any work ran in it. What arrived meanwhile is handled as if there were none.
    fn end_idle_turn(self: &Arc<Self>, state: &mut State, stopped: bool) {
        let Some(turn) = state.active.take() else {
            return;
        };
        turn.finish();
        self.finish_idle(&turn.id, if stopped { "interrupted" } else { "done" });
        for (method, params) in turn.queue {
            self.replay(state, &method, params);
        }
    }
}
