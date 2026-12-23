// Parity-Pair: packages/goat2-client/src/testing/inboxRequestState.ts
//! One request on screen, from its summary to its answer.
//!
//! The rules it keeps:
//! - An answer names the request that was on screen. A newer request of the same thread never takes its place under a finger.
//! - One answer is sent at a time, and a request this device answered is not offered again while a list still shows it.
//! - An answer whose fate is unknown may be sent again, and then has to reuse its key ([InboxRequestState::is_unconfirmed]),
//!   so the host carries it out once.

use serde::{Deserialize, Serialize};

use super::fleet::InboxReadiness;
use super::is_owner_only_request;

/// How many answered requests of one row are remembered.
const MAX_ANSWERED: usize = 32;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxRequestPhase {
    /// The list holds a summary. The thread was not read yet.
    #[default]
    NeedsLoading,
    Loading,
    /// The whole request is on screen and waits for an answer.
    Ready,
    Submitting,
    /// This device answered it. The list may not have caught up.
    Resolved,
    /// It is not open any more: answered elsewhere, withdrawn, or replaced by another one.
    Stale,
    /// Its thread could not be read.
    Unreachable,
    /// Only the app of the computer that asks takes the answer.
    OwnerOnly,
    Unsupported,
}

/// Start with the default and send [InboxRequestEvent::Listed] with the row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InboxRequestState {
    pub phase: InboxRequestPhase,
    /// The request on screen. Every answer names it.
    pub request_id: Option<String>,
    /// The request the list names. None for a summary that does not name one.
    pub listed_request_id: Option<String>,
    pub is_listed: bool,
    /// The [super::InboxRow::readiness] of the newest list.
    pub listed_readiness: InboxReadiness,
    /// The [super::InboxRow::revision] of the newest list.
    pub listed_revision: String,
    /// The revision that the request on screen belongs to.
    pub revision: String,
    /// Requests this device answered here, oldest first. They are never matched again.
    pub answered_request_ids: Vec<String>,
    /// The last answer may or may not have arrived. Send the same answer again with the same key.
    pub is_unconfirmed: bool,
}

/// What became of an answer that was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxAnswerFailure {
    /// The request is not open any more.
    Closed,
    /// The host refused this answer. Another one can be sent, with a new key.
    Refused,
    /// Nobody knows whether it arrived.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InboxRequestEvent {
    /// A list shows the row, as [super::InboxRow] has it.
    Listed {
        request_id: Option<String>,
        readiness: InboxReadiness,
        revision: String,
    },
    /// No list shows the row any more.
    Unlisted,
    /// The person opened the card or asked to try again: its thread is being read.
    Load,
    /// The thread has this request. `readiness` is what [super::open_requests] says about it.
    Loaded {
        request_id: String,
        readiness: InboxReadiness,
    },
    /// The thread was read and has no such open request.
    LoadedNothing,
    LoadFailed,
    Submit {
        request_id: String,
    },
    /// The host accepted it. `keeps_open` is the one of its [super::InboxActionCommand].
    Accepted {
        keeps_open: bool,
    },
    /// An answer that was taken for accepted was refused after all, for example by an outbox that sent it later.
    Reopened {
        request_id: String,
    },
    Failed {
        failure: InboxAnswerFailure,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxTransition {
    pub state: InboxRequestState,
    /// False when the event does not fit the state, which then stays as it was. Send an answer only after a
    /// [InboxRequestEvent::Submit] that was applied.
    pub is_applied: bool,
}

/// Reads the `reason` of a refused command. No reason means that no answer came back.
pub fn classify_answer_failure(reason: Option<&str>) -> InboxAnswerFailure {
    match reason.map(str::trim).unwrap_or_default() {
        "request_not_found" | "thread_not_found" => InboxAnswerFailure::Closed,
        "" | "peer_unreachable" | "remote_unreachable" | "unknown_outcome" | "outcome_unknown"
        | "no_answer" | "timeout" | "timed_out" => InboxAnswerFailure::Unknown,
        _ => InboxAnswerFailure::Refused,
    }
}

/// The list moved on to another request, or dropped the row.
fn is_gone(state: &InboxRequestState) -> bool {
    !state.is_listed
        || state
            .listed_request_id
            .as_ref()
            .is_some_and(|listed| state.request_id.as_ref() != Some(listed))
}

/// A summary that names no request stands for the thread's next one now. What was on screen is over.
fn move_on(state: &mut InboxRequestState) {
    state.revision.clone_from(&state.listed_revision);
    state.phase = InboxRequestPhase::NeedsLoading;
    state.request_id = None;
    state.is_unconfirmed = false;
}

fn listed(
    state: &mut InboxRequestState,
    request_id: Option<&String>,
    readiness: InboxReadiness,
    revision: &str,
) -> bool {
    use InboxRequestPhase as P;
    let was_listed = std::mem::replace(&mut state.is_listed, true);
    state.listed_request_id = request_id.cloned();
    state.listed_revision = revision.to_owned();
    state.listed_readiness = readiness;
    // The answer on its way belongs to the request it names, whatever the list says meanwhile.
    if state.phase == P::Submitting {
        return true;
    }
    if let Some(id) = request_id
        && state.request_id.as_ref() != Some(id)
    {
        // A read that is under way goes on when the list names its request meanwhile.
        if state.request_id.is_some() || state.phase != P::Loading {
            state.phase = P::NeedsLoading;
        }
        state.request_id = Some(id.clone());
        state.is_unconfirmed = false;
    } else if request_id.is_some() {
        if state.phase == P::Stale && !was_listed {
            state.phase = P::NeedsLoading;
        }
    } else if matches!(
        state.phase,
        P::Resolved | P::Stale | P::OwnerOnly | P::Unsupported
    ) && (!was_listed || state.revision != revision)
    {
        move_on(state);
    }
    if request_id.is_some() || state.phase == P::NeedsLoading {
        state.revision = revision.to_owned();
    }
    if request_id.is_some_and(|id| state.answered_request_ids.contains(id)) {
        state.phase = P::Resolved;
        return true;
    }
    match readiness {
        InboxReadiness::OwnerOnly => state.phase = P::OwnerOnly,
        InboxReadiness::Unsupported => state.phase = P::Unsupported,
        // A list can still show a request that its computer already called closed.
        InboxReadiness::Ready if request_id.is_some() && state.phase != P::Stale => {
            state.phase = P::Ready;
        }
        InboxReadiness::Ready | InboxReadiness::NeedsLoading => {}
    }
    true
}

fn apply(state: &mut InboxRequestState, event: &InboxRequestEvent) -> bool {
    use InboxRequestEvent as E;
    use InboxRequestPhase as P;
    match event {
        E::Listed {
            request_id,
            readiness,
            revision,
        } => {
            let request_id = request_id.as_ref().filter(|id| !id.is_empty());
            return listed(state, request_id, *readiness, revision);
        }
        E::Unlisted => {
            state.is_listed = false;
            state.listed_request_id = None;
            if !matches!(state.phase, P::Submitting | P::Resolved) {
                state.phase = P::Stale;
                state.is_unconfirmed = false;
            }
        }
        E::Load => match state.phase {
            P::NeedsLoading | P::Unreachable | P::Stale if state.is_listed => {
                state.phase = P::Loading;
                state.revision.clone_from(&state.listed_revision);
            }
            // The summary may stand for the thread's next request.
            P::Resolved | P::OwnerOnly | P::Unsupported
                if state.is_listed && state.listed_request_id.is_none() =>
            {
                move_on(state);
                state.phase = P::Loading;
            }
            _ => return false,
        },
        E::Loaded {
            request_id,
            readiness,
        } => {
            let is_other =
                |known: &Option<String>| known.as_ref().is_some_and(|known| known != request_id);
            if request_id.is_empty()
                || *readiness == InboxReadiness::NeedsLoading
                || !matches!(state.phase, P::Loading | P::Ready)
                || state.answered_request_ids.contains(request_id)
                || is_other(&state.listed_request_id)
            {
                return false;
            }
            if state.phase == P::Ready && is_other(&state.request_id) {
                state.phase = P::Stale;
                state.is_unconfirmed = false;
                return true;
            }
            if is_other(&state.request_id) {
                state.is_unconfirmed = false;
            }
            state.request_id = Some(request_id.clone());
            state.phase = match readiness {
                _ if is_owner_only_request(request_id) => P::OwnerOnly,
                InboxReadiness::OwnerOnly => P::OwnerOnly,
                InboxReadiness::Unsupported => P::Unsupported,
                InboxReadiness::Ready | InboxReadiness::NeedsLoading => P::Ready,
            };
        }
        E::LoadedNothing => {
            if !matches!(state.phase, P::Loading | P::Ready) {
                return false;
            }
            state.phase = P::Stale;
            state.is_unconfirmed = false;
        }
        E::LoadFailed => {
            if state.phase != P::Loading {
                return false;
            }
            state.phase = P::Unreachable;
        }
        E::Submit { request_id } => {
            if state.phase != P::Ready
                || state.request_id.as_ref() != Some(request_id)
                || is_owner_only_request(request_id)
            {
                return false;
            }
            state.phase = P::Submitting;
        }
        E::Accepted { keeps_open } => {
            if state.phase != P::Submitting {
                return false;
            }
            state.is_unconfirmed = false;
            if *keeps_open {
                state.phase = if is_gone(state) { P::Stale } else { P::Ready };
                return true;
            }
            if let Some(id) = state.request_id.clone() {
                state.answered_request_ids.push(id);
                let extra = state
                    .answered_request_ids
                    .len()
                    .saturating_sub(MAX_ANSWERED);
                state.answered_request_ids.drain(..extra);
            }
            state.phase = P::Resolved;
            // The list moved on while the answer was on its way.
            if is_gone(state)
                && let Some(next) = state.listed_request_id.clone()
            {
                let revision = state.listed_revision.clone();
                return listed(state, Some(&next), state.listed_readiness, &revision);
            }
            let is_next = state.is_listed
                && state.listed_request_id.is_none()
                && state.revision != state.listed_revision;
            if is_next {
                move_on(state);
            }
        }
        E::Reopened { request_id } => {
            let before = state.answered_request_ids.len();
            state.answered_request_ids.retain(|id| id != request_id);
            if state.answered_request_ids.len() == before {
                return false;
            }
            if state.phase == P::Resolved && state.request_id.as_ref() == Some(request_id) {
                state.phase = if is_gone(state) { P::Stale } else { P::Ready };
            }
        }
        E::Failed { failure } => {
            if state.phase != P::Submitting {
                return false;
            }
            let is_gone = is_gone(state);
            state.is_unconfirmed = *failure == InboxAnswerFailure::Unknown && !is_gone;
            state.phase = if is_gone || *failure == InboxAnswerFailure::Closed {
                P::Stale
            } else {
                P::Ready
            };
        }
    }
    true
}

/// The state after `event`.
pub fn transition(state: &InboxRequestState, event: &InboxRequestEvent) -> InboxTransition {
    let mut next = state.clone();
    if apply(&mut next, event) {
        InboxTransition {
            state: next,
            is_applied: true,
        }
    } else {
        InboxTransition {
            state: state.clone(),
            is_applied: false,
        }
    }
}
