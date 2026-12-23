//! What this host remembers about notification replies, so the same reply is never posted twice. The
//! phone suppresses a repeated operationId for one minute only.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use super::android_bridge_client::BridgeError;

/// Replies remembered per phone.
const MAX_REPLIES: usize = 256;
/// How long a reply without an answer may be sent again: safely inside the phone's own minute.
const RESEND_WINDOW: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Nothing reached the phone's app.
    NotSent,
    /// Sent at this time; whether it was posted is not known.
    Unknown(Instant),
    Posted,
}

struct Reply {
    operation_id: String,
    content: [u8; 32],
    outcome: Outcome,
}

/// The replies of one phone. It outlives a connection, and is gone when this host restarts.
#[derive(Clone, Default)]
pub struct ReplyLedger(Arc<StdMutex<VecDeque<Reply>>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyStep {
    Send,
    AlreadyPosted,
}

impl ReplyLedger {
    /// What to do with this reply. An operationId stands for one content only.
    pub fn check(
        &self,
        operation_id: &str,
        content: [u8; 32],
        now: Instant,
    ) -> Result<ReplyStep, BridgeError> {
        let mut replies = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some(known) = replies.iter().find(|r| r.operation_id == operation_id) else {
            if replies.len() >= MAX_REPLIES {
                replies.pop_front();
            }
            replies.push_back(Reply {
                operation_id: operation_id.to_owned(),
                content,
                outcome: Outcome::NotSent,
            });
            return Ok(ReplyStep::Send);
        };
        if known.content != content {
            return Err(BridgeError::refused("operation_id_conflict"));
        }
        match known.outcome {
            Outcome::Posted => Ok(ReplyStep::AlreadyPosted),
            Outcome::Unknown(sent) if now.duration_since(sent) >= RESEND_WINDOW => {
                Err(BridgeError::refused("reply_outcome_unknown"))
            }
            Outcome::Unknown(_) | Outcome::NotSent => Ok(ReplyStep::Send),
        }
    }

    /// Called right before sending, so a caller that goes away leaves an unknown outcome behind.
    pub fn sending(&self, operation_id: &str, now: Instant) -> ReplyAttempt<'_> {
        let before = self.set(operation_id, |outcome| match outcome {
            Outcome::NotSent => Outcome::Unknown(now),
            known => known,
        });
        ReplyAttempt {
            ledger: self,
            operation_id: operation_id.to_owned(),
            before,
        }
    }

    fn set(&self, operation_id: &str, change: impl FnOnce(Outcome) -> Outcome) -> Outcome {
        let mut replies = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some(reply) = replies.iter_mut().find(|r| r.operation_id == operation_id) else {
            return Outcome::NotSent;
        };
        let before = reply.outcome;
        reply.outcome = change(before);
        before
    }
}

pub struct ReplyAttempt<'a> {
    ledger: &'a ReplyLedger,
    operation_id: String,
    before: Outcome,
}

impl ReplyAttempt<'_> {
    pub fn finish<T>(self, sent: &Result<T, BridgeError>) {
        match sent {
            Ok(_) => self.ledger.set(&self.operation_id, |_| Outcome::Posted),
            // Not sent this time; an earlier attempt may still have been.
            Err(err) if !err.maybe_sent => self.ledger.set(&self.operation_id, |_| self.before),
            Err(_) => return,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lost() -> Result<(), BridgeError> {
        Err(BridgeError {
            code: "timeout".to_owned(),
            maybe_sent: true,
            retryable: false,
        })
    }

    #[test]
    fn a_reply_is_sent_again_only_while_the_phone_would_suppress_it() {
        let ledger = ReplyLedger::default();
        let start = Instant::now();
        let later = |secs| start + Duration::from_secs(secs);
        let check = |at| ledger.check("op", [1; 32], at);

        assert_eq!(check(start), Ok(ReplyStep::Send));
        let refused: Result<(), _> = Err(BridgeError::refused("paused"));
        ledger.sending("op", start).finish(&refused);
        assert_eq!(check(later(500)), Ok(ReplyStep::Send), "it never went out");

        ledger.sending("op", start).finish(&lost());
        assert_eq!(check(later(44)), Ok(ReplyStep::Send));
        // A second attempt that is refused says nothing about the first one.
        ledger.sending("op", later(44)).finish(&refused);
        let late = check(later(45)).unwrap_err();
        assert_eq!(late.code, "reply_outcome_unknown");

        // A caller that goes away while it waits.
        assert_eq!(ledger.check("gone", [2; 32], start), Ok(ReplyStep::Send));
        drop(ledger.sending("gone", start));
        assert!(ledger.check("gone", [2; 32], later(45)).is_err());

        ledger.sending("op", later(46)).finish(&Ok(()));
        assert_eq!(check(later(9_000)), Ok(ReplyStep::AlreadyPosted));
        assert_eq!(
            ledger.check("op", [9; 32], start).unwrap_err().code,
            "operation_id_conflict"
        );
    }
}
