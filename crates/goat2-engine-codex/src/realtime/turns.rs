//! What the Codex turn behind the voice runs into. The voice hands work to a turn on the call's own
//! thread, and that turn reports trouble with the ordinary "error" and "turn/completed"
//! notifications, never with a realtime one (#7453).

use goat2_contracts::ProviderFailureClass as Class;

use super::{Notification, RealtimeNotification};
use crate::protocol::client::{TurnError, TurnStatusWire};
use crate::retry;

/// Why the work is in trouble. Codex's own text stays out of a call: it can name an address or an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnFault {
    /// No answer from the model's endpoint.
    Connection,
    SignIn,
    UsageLimit,
    /// Any other failure of the provider.
    Provider,
}

/// What became of a delegated turn. A turn that never had trouble reports nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegatedTurn {
    /// Codex tries again by itself. It retries a lost connection without a limit, so nothing may follow.
    Retrying(TurnFault),
    Failed(TurnFault),
    /// The turn finished after all.
    Recovered,
    /// The turn was stopped while it was in trouble.
    Interrupted,
}

fn fault(error: &TurnError) -> TurnFault {
    let info = error.codex_error_info.as_ref();
    if error.is_unauthorized() {
        return TurnFault::SignIn;
    }
    match retry::class(retry::error_code(info).as_deref(), info, &error.message) {
        Class::UsageLimit => TurnFault::UsageLimit,
        // An HTTP status is an answer: the endpoint was reached.
        Class::TransportError if retry::http_status(info).is_none() => TurnFault::Connection,
        _ => TurnFault::Provider,
    }
}

/// The turn of one call that is being retried.
#[derive(Default)]
pub(super) struct Turns {
    retrying: Option<String>,
}

impl Turns {
    /// The news in one notification for the call's thread, if any. A turn is reported as retrying once.
    pub(super) fn read(
        &mut self,
        thread: &str,
        frame: Notification,
    ) -> Option<RealtimeNotification> {
        let (thread_id, turn_id, state) = match frame {
            // A final error (no willRetry) comes back with the turn's completion.
            Notification::Error(n) if n.thread_id == thread && n.will_retry => {
                if self.retrying.as_ref() == Some(&n.turn_id) {
                    return None;
                }
                self.retrying = Some(n.turn_id.clone());
                (
                    n.thread_id,
                    n.turn_id,
                    DelegatedTurn::Retrying(fault(&n.error)),
                )
            }
            Notification::TurnCompleted(n) if n.thread_id == thread => {
                let retried = self.retrying.take_if(|turn| *turn == n.turn.id).is_some();
                let state = match n.turn.status? {
                    TurnStatusWire::Failed => DelegatedTurn::Failed(
                        n.turn.error.as_ref().map_or(TurnFault::Provider, fault),
                    ),
                    TurnStatusWire::Completed if retried => DelegatedTurn::Recovered,
                    TurnStatusWire::Interrupted if retried => DelegatedTurn::Interrupted,
                    _ => return None,
                };
                (n.thread_id, n.turn.id, state)
            }
            _ => return None,
        };
        Some(RealtimeNotification::Turn {
            thread_id,
            turn_id,
            state,
        })
    }
}
