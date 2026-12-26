//! `/compact` as Muse's own `session/compact`: one GOAT turn that ends with the compaction item.

use std::sync::Arc;

use goat2_contracts::RunId;
use goat2_engine_api::{EngineInput, EngineInputKind, TurnStartResult};
use serde_json::{Map, Value, json};

use super::Inner;
use super::state::{State, Turn};
use super::turns::{admission_failed, declined, drain, start_cancel, unknown};
use crate::muse::wire::{MspError, mint_command_id};

const FAILED: &str = "Muse could not compact the conversation";

/// The input is the bare command, as the person wrote it. `/compact` with any other text stays a prompt:
/// MSP takes no instructions for a compaction, and the text may only talk about the command.
pub(super) fn is_compact_command(inputs: &[EngineInput]) -> bool {
    let [input] = inputs else { return false };
    if !input.attachments.is_empty() {
        return false;
    }
    match &input.kind {
        EngineInputKind::Compact { instructions } => instructions.trim().is_empty(),
        EngineInputKind::Prompt => {
            let written = input.authored_text.as_deref().unwrap_or(&input.text);
            written.trim().eq_ignore_ascii_case("/compact")
        }
    }
}

/// Runs between `starting = true` and its reset, as `turns::admit` does.
pub(super) async fn start(inner: &Arc<Inner>, run_id: Option<RunId>) -> TurnStartResult {
    let id = mint_command_id();
    {
        let mut state = inner.lock();
        if state.closed {
            return declined("Muse host is closed");
        }
        if state.start_stopped {
            return declined("Muse turn was stopped before it started");
        }
        let mut turn = Turn::new(id.clone(), id.clone(), false);
        turn.compacting = true;
        state.active = Some(turn);
    }
    let answer = inner
        .command_until(
            "session/compact",
            Map::new(),
            Some(id.clone()),
            None,
            Some(start_cancel(inner)),
        )
        .await;
    let ack = match answer {
        Ok(ack) => ack,
        Err(error) => {
            // A lost answer leaves at most a compacted context behind, never a prompt that ran.
            let refused = matches!(error, MspError::Remote { .. });
            let result = admission_failed(inner, &error, false);
            return match result {
                TurnStartResult::Declined { .. } if refused => declined(FAILED),
                TurnStartResult::Declined { .. }
                    if matches!(
                        error,
                        MspError::Timeout | MspError::Transport(_) | MspError::Protocol(_)
                    ) =>
                {
                    unknown("Muse did not confirm the compaction")
                }
                result => result,
            };
        }
    };
    let mut state = inner.lock();
    if state.closed || state.active.as_ref().map(|turn| turn.id.as_str()) != Some(id.as_str()) {
        return unknown("Muse host exited during compaction");
    }
    let stopped = state.start_stopped;
    if let Some(turn) = state.active.as_mut() {
        turn.admitted = true;
    }
    if !stopped {
        inner.turn_started(run_id, &id);
    }
    if ack.get("status").and_then(Value::as_str) == Some("noop") {
        let native = json!({
            "itemId": "compaction",
            "kind": "compaction",
            "status": "completed",
            "text": "There was nothing to compact.",
        });
        inner.finish_compaction(&mut state, &native);
    } else {
        drain(inner, &mut state, &id);
        if stopped {
            inner.stop_compaction(&mut state);
        }
    }
    TurnStartResult::Accepted { turn_id: id }
}

impl Inner {
    /// A notification while a compaction is the running turn. True when it was handled here.
    pub(super) fn notify_compaction(&self, state: &mut State, method: &str, p: &Value) -> bool {
        match method {
            "item/started" | "item/updated" | "item/completed" => {
                let Some(native) = p
                    .get("item")
                    .filter(|item| item.get("kind").and_then(Value::as_str) == Some("compaction"))
                else {
                    return false;
                };
                let manual = native.get("trigger").and_then(Value::as_str) != Some("auto");
                let ended = native.get("status").and_then(Value::as_str) != Some("inProgress");
                if manual && ended {
                    self.finish_compaction(state, native);
                }
                true
            }
            // A turn of Muse's own (background work ended) is offered like one that starts while idle.
            "turn/started" => {
                self.offer_wake(state, p);
                true
            }
            _ => false,
        }
    }

    fn finish_compaction(&self, state: &mut State, native: &Value) {
        let Some(mut turn) = state.active.take() else {
            return;
        };
        turn.finish();
        self.emit_item(&mut turn, native);
        let word = |key: &str| native.get(key).and_then(Value::as_str);
        let outcome = match (word("status"), word("outcome")) {
            (Some("completed"), Some("compacted" | "noop") | None) => json!({ "type": "done" }),
            (Some("cancelled"), _) | (_, Some("cancelled")) if turn.interrupted => {
                json!({ "type": "interrupted" })
            }
            _ => json!({ "type": "failed", "reason": FAILED }),
        };
        self.emit(json!({ "type": "turn_finished", "turnId": turn.id, "outcome": outcome }));
    }

    /// MSP has no cancel for a compaction: the turn ends here, and Muse finishes on its own.
    pub(super) fn stop_compaction(&self, state: &mut State) {
        if let Some(turn) = state.active.take_if(|turn| turn.compacting) {
            turn.finish();
            self.emit(json!({
                "type": "turn_finished",
                "turnId": turn.id,
                "outcome": { "type": "interrupted" },
            }));
        }
    }
}
