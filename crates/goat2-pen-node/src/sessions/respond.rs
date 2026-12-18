//! The responder handshake over one link (Go `session.Respond`): message 1 within the handshake deadline, the
//! admission decision, message 2, then the key confirmation, all through `goat2_pen_proto::responder`.
//!
//! Every end closes the link exactly where Go's `respond` does: a check or a confirmation record that fails closes 4400,
//! a refusal closes with its code (an explained refusal sends its message 2 first), and the deadline closes 4408. The
//! deadline bounds every receive and send of the handshake. A link that fails or that the peer closes is returned as
//! is, without a close of our own (Go returns the error); a link the gate cut ends with the cut's code.
//!
//! Message 1's payload is decoded by `goat2_pen_proto`'s `SessionPayload` (exact member names), Go's by
//! `encoding/json` (case-insensitive, last member wins, `assertion` and `tempWebGrant` decoded); P1-A-D3 lists the
//! payloads where the two differ. Every one of them that this decoder accepts carries bytes the parsed payload does not
//! account for, so admission learns whether message 1's payload is exactly as long as the parsed payload written back
//! the way Go (or the phone) writes it ([`canonical`]); a non-canonical payload is never admitted (4400, where Go closes
//! the cases it cannot decode).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/session/session.go:449-603`.

use std::sync::Arc;

use goat2_pen_net::conn::{BoxConn, LinkError};
use goat2_pen_net::limits::MAX_QUEUED;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{MLKEM768_CT_LEN, SessionPayload, encode_payload_line};
use goat2_pen_proto::responder::{
    Admit, Close, CloseReason, Confirm, HANDSHAKE_TIMEOUT, Message1, ResponderPolicy,
    read_message1, timeout_close,
};
use tokio::time::{Instant, timeout_at};

use super::secure::{Cut, Secure};

/// Message 1's bytes around its payload line: kind, ephemeral key, encrypted static key and the payload's tag.
const MESSAGE1_OVERHEAD: usize = 1 + 32 + 48 + 16;

/// How a handshake ended without a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// This node closed the link with `code`.
    Closed { code: u16, reason: CloseReason },
    /// The link failed, the peer closed it, or the gate cut it.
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

/// Whether a payload line of `line_len` bytes is exactly the parsed `payload` written back, as `serde_json` (the
/// phone) or Go's `json.Marshal` (which also escapes `<`, `>`, `&`, U+2028 and U+2029) writes it. Member order is
/// not checked: a reordered payload of the same members decodes alike in both.
pub fn canonical(payload: &SessionPayload, line_len: usize) -> bool {
    let Ok(line) = encode_payload_line(payload) else {
        return false;
    };
    let html = line
        .iter()
        .filter(|b| matches!(b, b'<' | b'>' | b'&'))
        .count();
    let seps = line
        .windows(3)
        .filter(|w| w[0] == 0xE2 && w[1] == 0x80 && matches!(w[2], 0xA8 | 0xA9))
        .count();
    line.len() == line_len || line.len() + 5 * html + 3 * seps == line_len
}

async fn fail(conn: &BoxConn, cut: &Cut, c: Close) -> Ended {
    if !cut.cut_local(c.code) {
        return Ended::Link(LinkError::closed(cut.code().unwrap_or(c.code)));
    }
    if let Some(m2) = &c.message2 {
        // Best effort, as Go's explained refusal: the close below is what counts.
        let _ = timeout_at(Instant::now() + HANDSHAKE_TIMEOUT, conn.send(m2)).await;
    }
    conn.close(c.code).await;
    Ended::Closed {
        code: c.code,
        reason: c.reason,
    }
}

fn cut_err(cut: &Cut) -> Ended {
    Ended::Link(cut.code().map_or(LinkError::LocalClosed, LinkError::closed))
}

/// The next message before `deadline`; a deadline that passes closes 4408.
async fn next(conn: &BoxConn, cut: &Cut, deadline: Instant) -> Result<Vec<u8>, Ended> {
    tokio::select! {
        r = timeout_at(deadline, conn.recv()) => match r {
            Ok(Ok(m)) => Ok(m),
            Ok(Err(e)) => Err(Ended::Link(e)),
            Err(_) => Err(fail(conn, cut, timeout_close()).await),
        },
        () = cut.cut_done() => Err(cut_err(cut)),
    }
}

/// Runs the responder side on `cut`'s link; `admit` decides after message 1 (Go's `AdmitFunc`) and learns whether its
/// payload is [`canonical`].
pub(crate) async fn respond(
    cut: &Arc<Cut>,
    conn: &BoxConn,
    policy: &ResponderPolicy,
    id: &PenIdentity,
    admit: impl FnOnce(&Message1, bool) -> Admit,
) -> Result<Secure, Ended> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let raw = next(conn, cut, deadline).await?;
    let m1 = match read_message1(policy, id, &raw) {
        Ok(m) => m,
        Err(c) => return Err(fail(conn, cut, c).await),
    };
    let exact = raw
        .len()
        .checked_sub(MESSAGE1_OVERHEAD)
        .is_some_and(|n| canonical(m1.payload(), n));
    let decision = admit(&m1, exact);
    let answer = match m1.answer(id, decision) {
        Ok(a) => a,
        Err(c) => return Err(fail(conn, cut, c).await),
    };
    tokio::select! {
        r = timeout_at(deadline, conn.send(&answer.message2)) => match r {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(Ended::Link(e)),
            Err(_) => return Err(fail(conn, cut, timeout_close()).await),
        },
        () = cut.cut_done() => return Err(cut_err(cut)),
    }
    let mut confirming = answer.confirming;
    // The plaintext of each confirmation record, as Go's Recv counts it: the KEM ciphertext of a hybrid session, then
    // the empty confirmation.
    let mut counted = Vec::with_capacity(2);
    loop {
        let record = next(conn, cut, deadline).await?;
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
                    Arc::clone(cut),
                    e.session,
                    e.payload,
                    false,
                    &counted,
                ));
            }
            Confirm::Close(c) => return Err(fail(conn, cut, c).await),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_counts_every_byte_go_or_the_phone_would_write() {
        let mut p = SessionPayload::tcp(22);
        let line = encode_payload_line(&p).unwrap();
        assert!(canonical(&p, line.len()));
        // one more member (V, assertion, a duplicate) or a space: longer than the parsed payload
        assert!(!canonical(&p, line.len() + 6));
        assert!(!canonical(&p, line.len() + 1));
        // Go escapes <, > and & as \u003c...: five more bytes each
        p.stream = "service".into();
        p.port = None;
        p.name = Some("a<b".into());
        let line = encode_payload_line(&p).unwrap();
        assert!(canonical(&p, line.len()));
        assert!(canonical(&p, line.len() + 5));
        assert!(!canonical(&p, line.len() + 4));
    }
}
