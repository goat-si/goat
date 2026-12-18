//! Outgoing sessions: the initiator handshake on one link, raced over every path to a member by
//! `goat2_pen_net::pathrace` (direct candidates first, then the relays, then the fallbacks), with only the winner
//! confirmed (`race.go`, `session.InitiateHandshake` and `Pending.Confirm`).
//!
//! The initiator offers the hybrid exchange unless this node's PQ policy is `off` and always offers the 65536 rekey
//! interval, as Go's `defaultOpts`. A refusal the node explains ends the race with that reason; message 2 that does not
//! verify (a stripped offer under `require` included) closes the link 4400; message 1 not sent and message 2 not
//! received within 10 s close it 4408.
//! Control streams (mesh, join, account, pairing, addrs and the `goat2` / `goat2-raft` services) are dialed as
//! control sessions (`?channel=control`).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/race.go`, `pen/internal/pathrace/pathrace.go:561-577`
//! (`ControlServices`, `ControlStream`) and the initiator of `pen/internal/session/session.go:300-445`.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Link, LinkError, close_code};
use goat2_pen_net::limits::MAX_QUEUED;
use goat2_pen_net::pathrace::runtime::{Pending, StartError, StartFn};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{
    InitiatorHandshake, KIND_SESSION, MLKEM768_CT_LEN, NoiseError, PendingInitiatorSession, PqMode,
    SessionPayload,
};
use goat2_pen_proto::responder::HANDSHAKE_TIMEOUT;
use goat2_pen_proto::wire::ChannelTag;
use tokio::time::{Instant, timeout_at};

use super::secure::Cut;
use super::secure::Secure;

/// The service streams a relay carries as control (contract "Relay metering").
pub const CONTROL_SERVICES: &[&str] = &["goat2", "goat2-raft"];

/// Whether a session with `p` is control: mesh sync, a join, an account session, a pairing, the `addrs` ask or a
/// control service. `tcp` and every other service are metered.
pub fn control_stream(p: &SessionPayload) -> bool {
    match p.stream.as_str() {
        "mesh" | "join" | "account" | "account-phone" | "account-room-key" | "service-pair"
        | "addrs" => true,
        "service" => p
            .name
            .as_deref()
            .is_some_and(|n| CONTROL_SERVICES.contains(&n)),
        _ => false,
    }
}

/// The member a session goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub node_id: String,
    /// Its Noise static key (the view's).
    pub noise_pub: [u8; 32],
}

/// An initiator handshake whose message 2 verified, waiting for its key confirmation (Go `session.Pending`).
pub struct Initiated {
    conn: BoxConn,
    cut: Arc<Cut>,
    pending: PendingInitiatorSession,
    payload: SessionPayload,
    cancel: Cancel,
    deadline: Instant,
}

impl Initiated {
    /// Whether the session will run on the hybrid keys.
    pub fn hybrid(&self) -> bool {
        self.pending.is_hybrid()
    }
}

/// The key confirmation's sends.
struct Confirmer<'a> {
    conn: &'a BoxConn,
    cancel: &'a Cancel,
    deadline: Instant,
}

impl Confirmer<'_> {
    /// Sends one confirmation record unless the race was cancelled first (the cancel wins over a send that could
    /// still complete) or the handshake's deadline passed (4408).
    async fn send(&self, record: &[u8]) -> Result<(), StartError> {
        let cancelled = || StartError::Other("race cancelled".into());
        if self.cancel.is_cancelled() {
            self.conn.close(close_code::NORMAL).await;
            return Err(cancelled());
        }
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => {
                self.conn.close(close_code::NORMAL).await;
                Err(cancelled())
            }
            r = timeout_at(self.deadline, self.conn.send(record)) => match r {
                Ok(r) => r.map_err(StartError::Link),
                Err(_) => {
                    self.conn.close(close_code::TIMEOUT).await;
                    Err(StartError::Link(LinkError::closed(close_code::TIMEOUT)))
                }
            },
        }
    }
}

impl Pending for Initiated {
    type Secure = Secure;

    fn confirm(self) -> BoxFuture<'static, Result<Secure, StartError>> {
        Box::pin(async move {
            let counted: &[usize] = if self.pending.is_hybrid() {
                &[MLKEM768_CT_LEN, 0]
            } else {
                &[0]
            };
            let Initiated {
                conn,
                cut,
                pending,
                payload,
                cancel,
                deadline,
            } = self;
            let (records, session) = pending
                .confirm()
                .map_err(|e| StartError::Other(e.to_string()))?;
            let sender = Confirmer {
                conn: &conn,
                cancel: &cancel,
                deadline,
            };
            for r in &records {
                sender.send(r).await?;
            }
            conn.set_queue_limit(MAX_QUEUED);
            Ok(Secure::new(cut, session, payload, true, counted))
        })
    }

    fn abort(self, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move { self.conn.close(code).await })
    }

    fn close_secure(sec: Secure, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move { sec.close(code).await })
    }
}

/// What one initiator handshake needs besides its link.
#[derive(Clone)]
pub struct Initiator {
    pub channel: ChannelTag,
    pub identity: Arc<PenIdentity>,
    pub pq: PqMode,
    /// The race's cancel (the admission gate's close cancels it): a cancelled race confirms nothing more.
    pub cancel: Cancel,
}

impl Initiator {
    /// Sends message 1 of a kind 0x01 session with `payload` to `target` on `conn` and verifies message 2.
    pub async fn start(
        &self,
        conn: BoxConn,
        target: &Target,
        payload: SessionPayload,
    ) -> Result<Initiated, StartError> {
        self.start_kind(conn, target, KIND_SESSION, None, payload)
            .await
    }

    /// [`Self::start`] for any kind: a kind 0x03 join sends the invite's PSK (Go `session.InitiateHandshake` with
    /// `kind` and `psk`).
    pub async fn start_kind(
        &self,
        conn: BoxConn,
        target: &Target,
        kind: u8,
        psk: Option<[u8; 32]>,
        payload: SessionPayload,
    ) -> Result<Initiated, StartError> {
        let (hs, m1) = match InitiatorHandshake::start(
            self.channel,
            kind,
            &target.node_id,
            target.noise_pub,
            &self.identity,
            psk,
            &payload,
            self.pq,
            true,
        ) {
            Ok(x) => x,
            Err(e) => {
                conn.close(close_code::CRYPTO).await;
                return Err(StartError::Other(e.to_string()));
            }
        };
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let exchanged = timeout_at(deadline, async {
            conn.send(&m1).await?;
            conn.recv().await
        })
        .await;
        let m2 = match exchanged {
            Ok(Ok(m)) => m,
            Ok(Err(e)) => return Err(StartError::Link(e)),
            Err(_) => {
                conn.close(close_code::TIMEOUT).await;
                return Err(StartError::Link(LinkError::closed(close_code::TIMEOUT)));
            }
        };
        match hs.read_message2(&m2) {
            Ok(pending) => Ok(Initiated {
                cut: Cut::new(conn.clone()),
                conn,
                pending,
                payload,
                cancel: self.cancel.clone(),
                deadline,
            }),
            // The node's own answer: it closes the link 4401 after it; this side sends nothing more.
            Err(NoiseError::ExplainedRefusal { reason }) => Err(StartError::Refused(reason)),
            Err(_) => {
                conn.close(close_code::CRYPTO).await;
                Err(StartError::BadMessage2)
            }
        }
    }

    /// The race's handshake for `target` and `payload`.
    pub fn start_fn(&self, target: Target, payload: SessionPayload) -> StartFn<Initiated> {
        let me = self.clone();
        Arc::new(move |conn: BoxConn| {
            let (me, target, payload) = (me.clone(), target.clone(), payload.clone());
            Box::pin(async move { me.start(conn, &target, payload).await })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(stream: &str, name: Option<&str>) -> SessionPayload {
        let mut p = SessionPayload::tcp(22);
        p.stream = stream.into();
        p.port = None;
        p.name = name.map(Into::into);
        p
    }

    #[test]
    fn control_streams_match_go() {
        for s in [
            "mesh",
            "join",
            "account",
            "account-phone",
            "account-room-key",
            "service-pair",
            "addrs",
        ] {
            assert!(control_stream(&p(s, None)), "{s}");
        }
        assert!(control_stream(&p("service", Some("goat2"))));
        assert!(control_stream(&p("service", Some("goat2-raft"))));
        assert!(!control_stream(&p("service", Some("goat2.raft"))));
        assert!(!control_stream(&p("service", Some("goat2-data"))));
        assert!(!control_stream(&SessionPayload::tcp(22)));
        assert!(!control_stream(&p("join-code", None)));
    }
}
