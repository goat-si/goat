//! The one prompt error that is worth a second try.
//!
//! Cursor's server ends a stream it could not serve with a trailer that says only
//! `invalid_argument` and "Error". The same trailer with a real message is a request that is wrong and
//! stays wrong, so the whole text has to match. The prompt goes out again once, and only while the
//! agent did nothing with it: the turn drops its copy ([ActiveTurn::resend]) at the first sign of work.

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry};

use super::*;

const CATCH_ALL: &str = "ConnectError: [invalid_argument] Error";

/// A turn's first prompt, as it was sent.
pub(super) struct Resend {
    pub(super) blocks: Vec<ContentBlock>,
    /// The second write asks for a permit of its own: memory may have been turned off meanwhile.
    pub(super) gate: Option<Arc<dyn SendGate>>,
    pub(super) replay_id: Option<String>,
}

/// What a turn knows about sending its first prompt again.
#[derive(Default)]
pub(super) enum ResendState {
    /// It may not: the agent did something, a steer followed, or it went out again already.
    #[default]
    No,
    Ready(Box<Resend>),
    /// It is on its way. A steer now would overtake it.
    Writing,
}

impl ResendState {
    pub(super) fn is_writing(&self) -> bool {
        matches!(self, Self::Writing)
    }
}

/// Whether the error says exactly the catch-all and nothing else. An agent may wrap it as the detail of
/// its own "Internal error".
pub(super) fn is_catch_all(message: &str, data: Option<&Value>) -> bool {
    let detail = |key: &str| data.and_then(|data| data.get(key)).and_then(Value::as_str);
    let details = [
        detail("details"),
        detail("message"),
        data.and_then(Value::as_str),
    ];
    let mut details = details.into_iter().flatten().map(str::trim).peekable();
    let wrapped = details.peek().is_some() && message.trim() == "Internal error";
    (wrapped || message.trim() == CATCH_ALL) && details.all(|detail| detail == CATCH_ALL)
}

impl Shared {
    /// The agent did something for the running turn, so its prompt can not be sent again.
    pub(super) fn note_agent_work(&self) {
        if let Some(turn) = self.state().turn.as_mut()
            && !turn.resend.is_writing()
        {
            turn.resend = ResendState::No;
        }
    }

    /// Sends the prompt of `turn_id` that failed with the catch-all once more. False when it may not
    /// be sent again or was not: the failure then stands. Boxed, because the task that calls this
    /// was started by [Self::send_prompt] itself.
    pub(super) fn resend_prompt(
        self: &Arc<Self>,
        turn_id: String,
        prompt_seq: u64,
    ) -> BoxFuture<'static, bool> {
        let shared = Arc::clone(self);
        Box::pin(async move {
            let resend = {
                let mut state = shared.state();
                let idle = state.pending.is_empty();
                let Some(turn) = state.turn.as_mut().filter(|turn| {
                    idle && turn.turn_id == turn_id
                        && turn.prompt_seq == prompt_seq
                        && turn.prompt_settled.is_none()
                        && !turn.interrupted
                }) else {
                    return false;
                };
                let ResendState::Ready(resend) = std::mem::take(&mut turn.resend) else {
                    return false;
                };
                turn.resend = ResendState::Writing;
                // An agent that echoes prompts echoes this one too.
                turn.set_outgoing_prompt(outgoing_v2_prompt(shared.init.get(), &resend.blocks));
                // The failed answer marked the prompt as answered.
                turn.in_flight_prompts.insert(prompt_seq);
                turn.steps.answered_at_text_seq.remove(&prompt_seq);
                resend
            };
            let failure = ProviderFailure {
                class: ProviderFailureClass::ProviderError,
                message: "The provider ended the request without giving a reason.".into(),
                code: Some("invalid_argument".into()),
                retryable: Some(true),
                reset_at: None,
                log: None,
            };
            let retry = ProviderRetry {
                attempt: 1,
                max_attempts: Some(1),
                retry_delay_ms: None,
            };
            shared.provider_retry(&shared.session_id(), failure, retry);
            let delivery = PromptDelivery {
                gate: resend.gate,
                run_id: None,
                replay_id: resend.replay_id,
                again: true,
            };
            let sent = shared
                .send_prompt(turn_id.clone(), prompt_seq, resend.blocks, delivery)
                .await;
            if let Some(turn) = shared.state().turn.as_mut()
                && turn.turn_id == turn_id
            {
                turn.resend = ResendState::No;
            }
            if sent.is_err() {
                return false;
            }
            shared.rearm_idle_settlement();
            shared.rearm_transcript_settlement();
            true
        })
    }
}
