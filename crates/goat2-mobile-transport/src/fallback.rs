//! QUIC first, then the existing WebSocket path, without losing or repeating a message.
//!
//! [connect_with_fallback] gives the QUIC attempt a deadline; a handshake failure, a blocked UDP path
//! or the deadline falls back to the WebSocket attempt. Messages go through a [ReliableOutbox]: each
//! has an id, the peer acknowledges ids cumulatively, and after a switch the sender replays exactly
//! the unacknowledged ones. The receiver's [Dedup] drops a replayed id it already delivered, so a
//! message that arrived just before the old path died is not delivered twice.

use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;

/// The transport a session ended up on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Quic,
    WebSocket,
}

/// Why the QUIC attempt was abandoned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackReason {
    /// The peer did not grant `transport/quic-v1`, so QUIC was not tried.
    NotNegotiated,
    /// The deadline passed (typically UDP silently dropped).
    Timeout,
    /// The local network refused UDP.
    UdpBlocked(String),
    /// TLS or QUIC handshake failure.
    HandshakeFailed(String),
}

/// A failed QUIC attempt, as the attempt reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuicAttemptError {
    UdpBlocked(String),
    Handshake(String),
}

/// The connected session and how it got there.
#[derive(Debug)]
pub struct Connected<T> {
    pub session: T,
    pub kind: TransportKind,
    pub fallback: Option<FallbackReason>,
}

/// Tries `quic` (when `quic_granted`) within `deadline`, else `websocket`. The WebSocket error is
/// returned when both fail.
pub async fn connect_with_fallback<T, E, Q, W>(
    quic_granted: bool,
    deadline: Duration,
    quic: Q,
    websocket: W,
) -> Result<Connected<T>, E>
where
    Q: Future<Output = Result<T, QuicAttemptError>>,
    W: Future<Output = Result<T, E>>,
{
    let reason = if quic_granted {
        match tokio::time::timeout(deadline, quic).await {
            Ok(Ok(session)) => {
                return Ok(Connected {
                    session,
                    kind: TransportKind::Quic,
                    fallback: None,
                });
            }
            Ok(Err(QuicAttemptError::UdpBlocked(why))) => FallbackReason::UdpBlocked(why),
            Ok(Err(QuicAttemptError::Handshake(why))) => FallbackReason::HandshakeFailed(why),
            Err(_) => FallbackReason::Timeout,
        }
    } else {
        FallbackReason::NotNegotiated
    };
    let session = websocket.await?;
    Ok(Connected {
        session,
        kind: TransportKind::WebSocket,
        fallback: Some(reason),
    })
}

/// The outbox refused a message: too many are waiting for acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("outbox full: {0} messages wait for acknowledgement")]
pub struct OutboxFull(pub usize);

/// Unacknowledged messages, kept until the peer acknowledges them, and bounded.
#[derive(Debug)]
pub struct ReliableOutbox<T> {
    next_id: u64,
    unacked: VecDeque<(u64, T)>,
    cap: usize,
}

impl<T: Clone> ReliableOutbox<T> {
    pub fn new(cap: usize) -> Self {
        Self {
            next_id: 1,
            unacked: VecDeque::new(),
            cap,
        }
    }

    /// Assigns the next id and keeps a copy until it is acknowledged.
    pub fn push(&mut self, message: T) -> Result<u64, OutboxFull> {
        if self.unacked.len() >= self.cap {
            return Err(OutboxFull(self.unacked.len()));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.unacked.push_back((id, message));
        Ok(id)
    }

    /// Drops every message through `through`.
    pub fn ack(&mut self, through: u64) {
        while self.unacked.front().is_some_and(|(id, _)| *id <= through) {
            self.unacked.pop_front();
        }
    }

    /// The messages to send again on a new transport, oldest first.
    pub fn replay(&self) -> Vec<(u64, T)> {
        self.unacked.iter().cloned().collect()
    }

    pub fn pending(&self) -> usize {
        self.unacked.len()
    }
}

/// A gap in the ids: a message was lost, which the outbox never allows, so the session restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("message {got} arrived but {expected} is missing")]
pub struct Gap {
    pub expected: u64,
    pub got: u64,
}

/// The receiver's side: delivers each id once and in order.
#[derive(Debug, Default)]
pub struct Dedup {
    delivered_through: u64,
}

impl Dedup {
    /// `Ok(true)` to deliver, `Ok(false)` for a duplicate.
    pub fn accept(&mut self, id: u64) -> Result<bool, Gap> {
        if id <= self.delivered_through {
            return Ok(false);
        }
        if id != self.delivered_through + 1 {
            return Err(Gap {
                expected: self.delivered_through + 1,
                got: id,
            });
        }
        self.delivered_through = id;
        Ok(true)
    }

    /// The id to acknowledge.
    pub fn delivered_through(&self) -> u64 {
        self.delivered_through
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quic_failures_fall_back_to_websocket() {
        let ws = || async { Ok::<_, String>("ws") };
        let blocked = connect_with_fallback(
            true,
            Duration::from_secs(1),
            async { Err(QuicAttemptError::UdpBlocked("EPERM".into())) },
            ws(),
        )
        .await
        .unwrap();
        assert_eq!(
            (blocked.session, blocked.kind),
            ("ws", TransportKind::WebSocket)
        );
        assert_eq!(
            blocked.fallback,
            Some(FallbackReason::UdpBlocked("EPERM".into()))
        );

        let handshake = connect_with_fallback(
            true,
            Duration::from_secs(1),
            async { Err(QuicAttemptError::Handshake("bad cert".into())) },
            ws(),
        )
        .await
        .unwrap();
        assert_eq!(
            handshake.fallback,
            Some(FallbackReason::HandshakeFailed("bad cert".into()))
        );

        let not_granted =
            connect_with_fallback(false, Duration::from_secs(1), async { Ok("quic") }, ws())
                .await
                .unwrap();
        assert_eq!(
            (not_granted.session, not_granted.fallback),
            ("ws", Some(FallbackReason::NotNegotiated))
        );

        let quic = connect_with_fallback(true, Duration::from_secs(1), async { Ok("quic") }, ws())
            .await
            .unwrap();
        assert_eq!(
            (quic.session, quic.kind, quic.fallback),
            ("quic", TransportKind::Quic, None)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_udp_path_times_out_into_websocket() {
        let silent = std::future::pending::<Result<&str, QuicAttemptError>>();
        let out = connect_with_fallback(true, Duration::from_millis(1500), silent, async {
            Ok::<_, String>("ws")
        })
        .await
        .unwrap();
        assert_eq!(
            (out.session, out.fallback),
            ("ws", Some(FallbackReason::Timeout))
        );
    }

    #[test]
    fn a_switch_replays_unacked_messages_once_without_loss_or_duplicates() {
        let mut outbox = ReliableOutbox::new(64);
        let mut receiver = Dedup::default();
        let mut delivered = Vec::new();
        for i in 1..=10u64 {
            outbox.push(format!("m{i}")).unwrap();
        }
        // The old path delivered 1..=8, but only the acknowledgement through 6 made it back.
        for (id, message) in outbox.replay().into_iter().take(8) {
            if receiver.accept(id).unwrap() {
                delivered.push(message);
            }
        }
        outbox.ack(6);
        assert_eq!(outbox.pending(), 4);
        // The new path replays 7..=10: 7 and 8 are dropped as duplicates.
        for (id, message) in outbox.replay() {
            if receiver.accept(id).unwrap() {
                delivered.push(message);
            }
        }
        outbox.ack(receiver.delivered_through());
        let expected: Vec<_> = (1..=10).map(|i| format!("m{i}")).collect();
        assert_eq!(delivered, expected);
        assert_eq!(outbox.pending(), 0);
        assert_eq!(
            receiver.accept(12),
            Err(Gap {
                expected: 11,
                got: 12
            })
        );
    }

    #[test]
    fn the_outbox_is_bounded() {
        let mut outbox = ReliableOutbox::new(2);
        outbox.push(1).unwrap();
        outbox.push(2).unwrap();
        assert_eq!(outbox.push(3), Err(OutboxFull(2)));
        outbox.ack(1);
        assert_eq!(outbox.push(3), Ok(3));
    }
}
