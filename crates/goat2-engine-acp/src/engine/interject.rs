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
            if self.0.len() >= MAX_READ {
                self.0.pop_front();
            }
            self.0.push_back(interject_id(input));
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

    pub(super) async fn withdraw_interject(
        &self,
        id: &str,
    ) -> Result<InterjectWithdrawal, EngineError> {
        let init = self.init.get().cloned().unwrap_or_default();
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
