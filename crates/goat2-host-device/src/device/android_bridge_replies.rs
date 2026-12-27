//! What this host remembers about notification replies, so the same reply is never posted twice. The
//! phone suppresses a repeated operationId for one minute only.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use super::android_bridge_client::BridgeError;

/// Replies remembered per phone. When the record is full of younger ones, new replies are refused:
/// forgetting one could post it twice.
const MAX_REPLIES: usize = 4_096;
/// How long a reply is remembered at least.
const REMEMBERED: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a reply without an answer may be sent again: safely inside the phone's own minute.
const RESEND_WINDOW: Duration = Duration::from_secs(45);

struct Reply {
    operation_id: String,
    content: [u8; 32],
    first_sent: Instant,
    /// The phone confirmed it. Otherwise it may or may not have been posted.
    posted: bool,
}

/// The replies one phone was sent. It outlives a connection, and is gone when this host restarts.
#[derive(Clone, Default)]
pub struct ReplyLedger(Arc<StdMutex<VecDeque<Reply>>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyStep {
    Send,
    AlreadyPosted,
}

impl ReplyLedger {
    fn replies(&self) -> std::sync::MutexGuard<'_, VecDeque<Reply>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// What to do with this reply. An operationId stands for one content only.
    pub fn check(
        &self,
        operation_id: &str,
        content: [u8; 32],
        now: Instant,
    ) -> Result<ReplyStep, BridgeError> {
        let replies = self.replies();
        let Some(known) = replies.iter().find(|r| r.operation_id == operation_id) else {
            return Ok(ReplyStep::Send);
        };
        if known.content != content {
            Err(BridgeError::refused("operation_id_conflict"))
        } else if known.posted {
            Ok(ReplyStep::AlreadyPosted)
        } else if now.duration_since(known.first_sent) >= RESEND_WINDOW {
            Err(BridgeError::refused("reply_outcome_unknown"))
        } else {
            Ok(ReplyStep::Send)
        }
    }

    /// Records the reply right before it is sent, so a caller that goes away leaves it behind as one
    /// that may have been posted.
    pub fn sending(
        &self,
        operation_id: &str,
        content: [u8; 32],
        now: Instant,
    ) -> Result<ReplyAttempt<'_>, BridgeError> {
        let mut replies = self.replies();
        let known = replies.iter().any(|r| r.operation_id == operation_id);
        if !known {
            if replies.len() >= MAX_REPLIES {
                let old = |r: &Reply| now.duration_since(r.first_sent) >= REMEMBERED;
                if !replies.front().is_some_and(old) {
                    return Err(BridgeError::refused("too_many_replies"));
                }
                replies.pop_front();
            }
            replies.push_back(Reply {
                operation_id: operation_id.to_owned(),
                content,
                first_sent: now,
                posted: false,
            });
        }
        Ok(ReplyAttempt {
            ledger: self,
            operation_id: operation_id.to_owned(),
            first: !known,
        })
    }
}

pub struct ReplyAttempt<'a> {
    ledger: &'a ReplyLedger,
    operation_id: String,
    first: bool,
}

impl ReplyAttempt<'_> {
    pub fn finish<T>(self, sent: &Result<T, BridgeError>) {
        let mut replies = self.ledger.replies();
        match sent {
            Ok(_) => {
                let reply = replies
                    .iter_mut()
                    .find(|r| r.operation_id == self.operation_id);
                if let Some(reply) = reply {
                    reply.posted = true;
                }
            }
            // Nothing went out, now or before.
            Err(err) if !err.maybe_sent && self.first => {
                replies.retain(|r| r.operation_id != self.operation_id);
            }
            Err(_) => {}
        }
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
            cause: None,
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
        ledger
            .sending("op", [1; 32], start)
            .unwrap()
            .finish(&refused);
        assert_eq!(check(later(500)), Ok(ReplyStep::Send), "it never went out");

        ledger
            .sending("op", [1; 32], start)
            .unwrap()
            .finish(&lost());
        assert_eq!(check(later(44)), Ok(ReplyStep::Send));
        // A second attempt that is refused says nothing about the first one.
        ledger
            .sending("op", [1; 32], later(44))
            .unwrap()
            .finish(&refused);
        let late = check(later(45)).unwrap_err();
        assert_eq!(late.code, "reply_outcome_unknown");

        // A caller that goes away while it waits.
        assert_eq!(ledger.check("gone", [2; 32], start), Ok(ReplyStep::Send));
        drop(ledger.sending("gone", [2; 32], start).unwrap());
        assert!(ledger.check("gone", [2; 32], later(45)).is_err());

        ledger
            .sending("op", [1; 32], later(46))
            .unwrap()
            .finish(&Ok(()));
        assert_eq!(check(later(9_000)), Ok(ReplyStep::AlreadyPosted));
        assert_eq!(
            ledger.check("op", [9; 32], start).unwrap_err().code,
            "operation_id_conflict"
        );
    }

    #[test]
    fn a_full_record_forgets_only_what_is_a_day_old() {
        let ledger = ReplyLedger::default();
        let start = Instant::now();
        for n in 0..MAX_REPLIES {
            let attempt = ledger.sending(&format!("op-{n}"), [1; 32], start).unwrap();
            attempt.finish(&Ok(()));
        }
        let full = ledger.sending("new", [1; 32], start).err().unwrap();
        assert_eq!(full.code, "too_many_replies");
        assert_eq!(
            ledger.check("op-0", [1; 32], start),
            Ok(ReplyStep::AlreadyPosted)
        );
        assert!(ledger.sending("new", [1; 32], start + REMEMBERED).is_ok());
    }
}
