//! URL consent is the answer to the request. A subsequent ACP completion is only
//! a signal to resume the two quiet-turn watchdogs on this connection.

use super::*;
use crate::registry::coordinator::URL_AUTH_ACTION_TTL;
use tokio::time::Instant;

// Never evict an id and mistake its replay for a fresh sign-in. Beyond these
// bounds the manual answer and provider terminal result still work normally.
const MAX_IDS: usize = 4096;
const MAX_ID_BYTES: usize = 512;

#[derive(Default)]
pub(super) struct UrlCompletions {
    unique: HashMap<String, bool>,
    waiting: HashMap<String, Wait>,
}

struct Wait {
    turn_id: String,
    deadline: Instant,
    timer: tokio::task::AbortHandle,
}

impl Drop for Wait {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

impl UrlCompletions {
    /// Remember every wire id, even on a form or before a turn. A second
    /// occurrence makes both requests ambiguous, including any existing wait.
    pub(super) fn observe(&mut self, id: &str) -> bool {
        if id.is_empty() || id.len() > MAX_ID_BYTES || id.trim() != id {
            return false;
        }
        if let Some(unique) = self.unique.get_mut(id) {
            *unique = false;
            return false;
        }
        if self.unique.len() == MAX_IDS {
            return false;
        }
        self.unique.insert(id.to_owned(), true);
        true
    }

    pub(super) fn holds(&self, turn_id: &str) -> bool {
        self.waiting.values().any(|wait| wait.turn_id == turn_id)
    }

    pub(super) fn cancel(&mut self) {
        self.waiting.clear();
    }
}

impl Shared {
    // ACP binds completion to the connection. If an older sender supplies an
    // explicit session as well, reject a mismatch. Never infer one from metadata.
    pub(super) fn matches_elicitation_session(&self, params: &Value) -> bool {
        params.get("sessionId").is_none_or(|session| {
            self.session_id
                .get()
                .is_some_and(|own| session.as_str() == Some(own.as_str()))
        })
    }

    /// Called under the answer lock only after the responder queued an explicit
    /// Accept. A racing completion cannot get between delivery and registration.
    pub(super) fn wait_for_url(
        self: &Arc<Self>,
        state: &mut State,
        id: String,
        turn_id: String,
    ) -> bool {
        if state.url_completions.unique.get(&id) != Some(&true)
            || !state.turn.as_ref().is_some_and(|turn| {
                turn.turn_id == turn_id && !turn.interrupted && turn.prompt_settled.is_none()
            })
        {
            return false;
        }
        let shared = Arc::downgrade(self);
        let deadline = Instant::now() + URL_AUTH_ACTION_TTL;
        let timer_id = id.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(shared) = shared.upgrade() {
                shared.release_url_wait(&timer_id, true);
            }
        });
        state.url_completions.waiting.insert(
            id,
            Wait {
                turn_id,
                deadline,
                timer: task.abort_handle(),
            },
        );
        true
    }

    pub(super) fn release_url_wait(self: &Arc<Self>, id: &str, expired: bool) {
        let turn_id = {
            let mut state = self.state.lock().expect("state");
            let waits = &mut state.url_completions;
            if !expired
                && (waits.unique.get(id) != Some(&true)
                    || waits
                        .waiting
                        .get(id)
                        .is_none_or(|wait| Instant::now() >= wait.deadline))
            {
                return;
            }
            let Some(wait) = waits.waiting.remove(id) else {
                return;
            };
            wait.turn_id.clone()
        };
        self.rearm_idle_settlement_for(Some(&turn_id));
        self.rearm_transcript_settlement_for(Some(&turn_id));
    }
}
