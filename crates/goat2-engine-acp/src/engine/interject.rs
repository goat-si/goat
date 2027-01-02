//! Taking back a message the person sent into the running turn ([EngineSession::interject_withdraw]).
//!
//! A steer is written to the agent at once, as a prompt of its own, and waits there until the model's next
//! step reads it. Until then ACP's `$/cancel_request` for that one prompt takes it back. The agent decides:
//! only its answer that the prompt was cancelled makes the message withdrawn, and any sign that a step read
//! it makes it consumed.

use std::collections::VecDeque;

use goat2_engine_api::{InterjectWithdrawal, interject_id};

use super::*;

/// How long the agent has to say that it dropped the prompt. The host waits for this answer.
const WITHDRAW_TIMEOUT: Duration = Duration::from_secs(2);
/// Read messages a session remembers.
const MAX_READ: usize = 256;

/// The messages of this session the agent has read, newest last.
#[derive(Default)]
pub(super) struct ReadInterjects(VecDeque<String>);

impl ReadInterjects {
    pub(super) fn note(&mut self, inputs: &[InputId]) {
        for input in inputs {
            let id = interject_id(input);
            if self.has(&id) {
                continue;
            }
            if self.0.len() >= MAX_READ {
                self.0.pop_front();
            }
            self.0.push_back(id);
        }
    }

    fn has(&self, id: &str) -> bool {
        self.0.iter().any(|read| read == id)
    }
}

impl Shared {
    fn has_read(&self, id: &str) -> bool {
        self.read_interjects
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .has(id)
    }

    pub(super) async fn steer_with_interject(
        self: &Arc<Self>,
        turn_id: &str,
        inputs: &[EngineInput],
    ) -> SteerResult {
        let blocks = match self.prompt_blocks(inputs, None) {
            Ok((blocks, _)) => blocks,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let block_values: Vec<Value> = match blocks.iter().map(serde_json::to_value).collect() {
            Ok(values) => values,
            Err(err) => {
                return SteerResult::Declined {
                    reason: format!("invalid interject content: {err}"),
                };
            }
        };
        if self.conn().is_err() {
            return SteerResult::Declined {
                reason: "the agent connection is closed".into(),
            };
        }
        let steer_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
        let prompt_seq = {
            let state = self.state();
            if !state.pending.is_empty() {
                return SteerResult::Declined {
                    reason: "the running turn is waiting for a permission or question answer"
                        .into(),
                };
            }
            match state.turn.as_ref() {
                Some(turn) if turn.turn_id == turn_id && turn.prompt_settled.is_some() => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} is finishing"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id && turn.interrupted => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} is stopping"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id && turn.resend.is_writing() => {
                    return SteerResult::Declined {
                        reason: format!("the prompt of turn {turn_id} is being sent again"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id => turn.prompt_seq,
                Some(_) => {
                    return SteerResult::RefusedUnowned {
                        reason: format!("turn {turn_id} is not the running turn"),
                    };
                }
                None => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} ended before it could be steered"),
                    };
                }
            }
        };
        let session_id = self.session_id();
        let prompt_id = prompt_id_of(turn_id, prompt_seq);
        let Some((method, params)) =
            self.flavor
                .interject_request(&session_id, &prompt_id, &block_values)
        else {
            return SteerResult::Declined {
                reason: "this agent takes a new message only between turns".into(),
            };
        };
        match self.request(method, params, self.timeouts.request).await {
            Ok(response) => {
                if let Some(reason) = self.flavor.interject_rejected(&response) {
                    return SteerResult::Declined {
                        reason: self.scrub_error_text(&reason),
                    };
                }
                // Hold `state` across the active-turn check and `SteerUpdated::Completed` emit so
                // `finalize_with_options` cannot interleave `TurnFinished` ahead of `Completed`
                // (`emit` only locks `read_interjects` and sends on an unbounded channel).
                let emitted = {
                    let state = self.state();
                    if state
                        .turn
                        .as_ref()
                        .is_some_and(|turn| turn.turn_id == turn_id)
                    {
                        if !steer_ids.is_empty() {
                            emit(
                                self,
                                EngineEvent::SteerUpdated {
                                    turn_id: turn_id.to_owned(),
                                    input_ids: steer_ids,
                                    status: SteerStatus::Completed,
                                },
                            );
                        }
                        true
                    } else {
                        self.read_interjects
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .note(&steer_ids);
                        false
                    }
                };
                if !emitted {
                    return SteerResult::Unknown {
                        reason: format!(
                            "turn {turn_id} finished while mid-turn interject was in flight"
                        ),
                    };
                }
                self.note_agent_work();
                self.rearm_deferred_finalize();
                self.rearm_idle_settlement();
                self.rearm_transcript_settlement();
                SteerResult::Accepted
            }
            Err(error) => {
                use agent_client_protocol::ErrorCode;
                if error.code == ErrorCode::METHOD_NOT_FOUND {
                    self.flavor.interject_unsupported(&session_id);
                }
                let reason = self.scrub_error_text(&crate::sign_in::error_text(
                    &error.message,
                    error.data.as_ref(),
                ));
                if matches!(
                    error.code,
                    ErrorCode::METHOD_NOT_FOUND
                        | ErrorCode::INVALID_REQUEST
                        | ErrorCode::INVALID_PARAMS
                ) {
                    SteerResult::Declined { reason }
                } else {
                    // Timeout / transport / internal errors have ambiguous delivery: fail as
                    // `Unknown` so the host does not automatically replay a possibly delivered
                    // interjection.
                    SteerResult::Unknown { reason }
                }
            }
        }
    }

    pub(super) async fn withdraw_interject(
        &self,
        id: &str,
    ) -> Result<InterjectWithdrawal, EngineError> {
        let init = self.init.get().cloned().unwrap_or_default();
        if self.flavor.steers_with_interject(&self.session_id(), &init) {
            return Ok(if self.has_read(id) {
                InterjectWithdrawal::AlreadyConsumed
            } else {
                InterjectWithdrawal::Unsupported
            });
        }
        if !self.flavor.steers_with_prompt(&init) {
            return Ok(InterjectWithdrawal::Unsupported);
        }
        let (rpc_id, dropped) = {
            let mut guard = self.state();
            let state = &mut *guard;
            let waiting = state.turn.as_ref().and_then(|turn| {
                let steer = turn.steered_inputs.iter().find(|steer| {
                    steer
                        .input_ids
                        .iter()
                        .any(|input| interject_id(input) == id)
                })?;
                Some((turn, steer.prompt_seq))
            });
            let Some((turn, seq)) = waiting else {
                return if self.has_read(id) {
                    Ok(InterjectWithdrawal::AlreadyConsumed)
                } else {
                    Err(EngineError::Unavailable(format!("no waiting message {id}")))
                };
            };
            // With no earlier prompt open, the turn runs on this one: the agent has it.
            if turn.open_prompt_before(seq).is_none() {
                return Ok(InterjectWithdrawal::AlreadyConsumed);
            }
            let rpc_id = turn
                .prompt_rpc_ids
                .iter()
                .find(|(_, prompt)| **prompt == seq)
                .and_then(|(rpc_id, _)| serde_json::from_str::<Value>(rpc_id).ok());
            // Its answer is already here: it is no longer waiting.
            let Some(rpc_id) = rpc_id else {
                return Ok(InterjectWithdrawal::AlreadyConsumed);
            };
            // One whose caller stopped waiting may be asked for again.
            let asked = state.withdrawing.get(&seq);
            if asked.is_some_and(|tell| !tell.is_closed()) {
                return Err(EngineError::Unavailable(format!(
                    "message {id} is already being withdrawn"
                )));
            }
            let (tell, dropped) = oneshot::channel();
            state.withdrawing.insert(seq, tell);
            (rpc_id, dropped)
        };
        self.notify("$/cancel_request", json!({"requestId": rpc_id}))?;
        match tokio::time::timeout(WITHDRAW_TIMEOUT, dropped).await {
            Ok(Ok(true)) => Ok(InterjectWithdrawal::Withdrawn),
            Ok(Ok(false)) => Ok(InterjectWithdrawal::AlreadyConsumed),
            Ok(Err(_)) if self.has_read(id) => Ok(InterjectWithdrawal::AlreadyConsumed),
            _ => Err(EngineError::Unavailable(format!(
                "the agent did not say what became of message {id}"
            ))),
        }
    }

    /// The prompt `prompt_seq` was answered. True when it was a message being taken back and the agent
    /// dropped it unread: it then says nothing about the turn, which goes on under the prompt before it.
    pub(super) fn finish_withdrawal(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        cancelled: bool,
    ) -> bool {
        let unheard = {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(tell) = state.withdrawing.remove(&prompt_seq) else {
                return false;
            };
            let steer = state.turn.as_mut().and_then(|turn| {
                let ours = cancelled && turn.turn_id == turn_id && !turn.interrupted;
                let before = ours
                    .then(|| turn.open_prompt_before(prompt_seq))
                    .flatten()?;
                let index = turn
                    .steered_inputs
                    .iter()
                    .position(|steer| steer.prompt_seq == prompt_seq)?;
                let steer = turn.steered_inputs.remove(index);
                turn.remove_pending_steer(prompt_seq);
                turn.prompt_aborts.retain(|(seq, _)| *seq != prompt_seq);
                if turn.prompt_seq == prompt_seq {
                    turn.prompt_seq = before;
                }
                Some(steer)
            });
            let Some(steer) = steer else {
                let _ = tell.send(false);
                return false;
            };
            // The caller gave up waiting and still has the message as sent: give it back.
            tell.send(true).is_err().then_some(steer.input_ids)
        };
        if let Some(input_ids) = unheard {
            emit(
                self,
                EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids,
                    status: SteerStatus::Cancelled {
                        reason: "the agent dropped the message after it was asked to".into(),
                    },
                },
            );
        }
        self.rearm_idle_settlement();
        self.rearm_transcript_settlement();
        true
    }
}
