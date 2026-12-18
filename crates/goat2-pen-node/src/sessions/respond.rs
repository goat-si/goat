//! The responder handshake over one link (Go `session.Respond`): message 1 within the handshake deadline, the
//! admission decision, message 2, then the key confirmation, all through `goat2_pen_proto::responder`.
//!
//! Every end closes the link exactly where Go's `respond` does: a check or a confirmation record that fails closes 4400,
//! a refusal closes with its code (an explained refusal sends its message 2 first), and the deadline closes 4408. A link
//! that fails or that the peer closes is returned as is, without a close of our own (Go returns the error).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/session/session.go:449-603`.

use goat2_pen_net::conn::{BoxConn, LinkError};
use goat2_pen_net::limits::MAX_QUEUED;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::MLKEM768_CT_LEN;
use goat2_pen_proto::responder::{
    Admit, Close, CloseReason, Confirm, HANDSHAKE_TIMEOUT, Message1, ResponderPolicy,
    read_message1, timeout_close,
};
use tokio::time::{Instant, timeout_at};

use super::secure::Secure;

/// How a handshake ended without a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// This node closed the link with `code`.
    Closed { code: u16, reason: CloseReason },
    /// The link failed or the peer closed it.
    Link(LinkError),
}

impl Ended {
    /// The close code (0 for a link failure without one).
    pub fn code(&self) -> u16 {
        match self {
            Self::Closed { code, .. } => *code,
            Self::Link(e) => e.code(),
        }
    }
}

async fn fail(conn: &BoxConn, c: Close) -> Ended {
    if let Some(m2) = &c.message2 {
        // Best effort, as Go's explained refusal: the close below is what counts.
        let _ = conn.send(m2).await;
    }
    conn.close(c.code).await;
    Ended::Closed {
        code: c.code,
        reason: c.reason,
    }
}

/// The next message before `deadline`; a deadline that passes closes 4408.
async fn next(conn: &BoxConn, deadline: Instant) -> Result<Vec<u8>, Ended> {
    match timeout_at(deadline, conn.recv()).await {
        Ok(Ok(m)) => Ok(m),
        Ok(Err(e)) => Err(Ended::Link(e)),
        Err(_) => Err(fail(conn, timeout_close()).await),
    }
}

/// Runs the responder side on `conn`; `admit` decides after message 1 (Go's `AdmitFunc`).
pub(crate) async fn respond(
    conn: &BoxConn,
    policy: &ResponderPolicy,
    id: &PenIdentity,
    admit: impl FnOnce(&Message1) -> Admit,
) -> Result<Secure, Ended> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let m1 = next(conn, deadline).await?;
    let m1 = match read_message1(policy, id, &m1) {
        Ok(m) => m,
        Err(c) => return Err(fail(conn, c).await),
    };
    let decision = admit(&m1);
    let answer = match m1.answer(id, decision) {
        Ok(a) => a,
        Err(c) => return Err(fail(conn, c).await),
    };
    conn.send(&answer.message2).await.map_err(Ended::Link)?;
    let mut confirming = answer.confirming;
    // The plaintext of each confirmation record, as Go's Recv counts it: the KEM ciphertext of a hybrid session, then
    // the empty confirmation.
    let mut counted = Vec::with_capacity(2);
    loop {
        let record = next(conn, deadline).await?;
        match confirming.on_record(&record) {
            Confirm::More(c) => {
                counted.push(MLKEM768_CT_LEN);
                confirming = *c;
            }
            Confirm::Established(e) => {
                counted.push(0);
                if e.raise_queue {
                    conn.set_queue_limit(MAX_QUEUED);
                }
                return Ok(Secure::new(
                    conn.clone(),
                    e.session,
                    e.payload,
                    false,
                    &counted,
                ));
            }
            Confirm::Close(c) => return Err(fail(conn, c).await),
        }
    }
}
