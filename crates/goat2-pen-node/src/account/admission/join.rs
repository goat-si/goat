//! The joining machine's side of a confirmed kind 0x04 session: the account join (assertion, card, then the joined
//! set or a queued request) and the QR refresh of a queued request. The joiner part calls these.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/mesh/account.go:327-431` (`AccountOutcome`,
//! `AccountJoin`, `RefreshAccountQR`, `SameKey`).
use goat2_pen_net::conn::Link;
use goat2_pen_proto::identity::{PenIdentity, valid_node_id};
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{Card, Record};
use goat2_pen_proto::mesh::set::MAX_RECORDS;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use tokio::time::Instant;

use super::pending::PendingStatus;
use super::store::Lines;
use crate::membership::{JoinError, SessionError};

/// `AccountOutcome`: the joiner's result, the joined set or a queued request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountOutcome {
    pub mesh_id: String,
    pub records: Vec<Record>,
    /// Set when a locked mesh queued the request on member `queued_by`.
    pub queued_id: String,
    pub queued_by: String,
    pub qr_request_id: String,
    pub qr_challenge: String,
    pub qr_expires_at: i64,
    pub qr_approver_node_id: String,
    pub qr_verify_code: String,
}

impl AccountOutcome {
    fn queued(&mut self, m: Msg) {
        self.queued_id = m.id;
        self.queued_by = m.member;
        self.qr_request_id = m.qr_request_id;
        self.qr_challenge = m.qr_challenge;
        self.qr_expires_at = m.qr_expires_at;
        self.qr_approver_node_id = m.qr_approver_node_id;
        self.qr_verify_code = m.qr_verify_code;
    }
}

/// Go's `runtime.GOOS`, the `deviceOs` an assertion line carries (Rust says `macos` where Go says `darwin`).
pub(crate) fn go_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    }
}

fn refused(m: Msg) -> JoinError {
    JoinError::Refused {
        reason: m.reason,
        not_member: m.not_member,
        denied_until_ms: m.denied_until_ms,
    }
}

fn mismatch(why: &str) -> JoinError {
    JoinError::Mismatch(why.into())
}

/// `AccountJoin`: the joiner side of a confirmed kind 0x04 session with `assertion` (its JSON form), every read ending
/// at `deadline`.
pub(crate) async fn account_join(
    link: &dyn Link,
    id: &PenIdentity,
    ch: ChannelTag,
    name: &str,
    assertion: &Value,
    deadline: Instant,
) -> Result<AccountOutcome, JoinError> {
    let mut c = Lines::new(link, deadline);
    c.write(&Msg {
        t: "assertion".into(),
        assertion: Some(assertion.clone()),
        device_os: go_os().into(),
        ..Msg::default()
    })
    .await?;
    let m = c.read().await?;
    if m.t == "refused" {
        return Err(refused(m));
    }
    if m.t != "offer" || m.mesh.is_empty() || !valid_node_id(&m.inviter) {
        link.close(close_code::CRYPTO).await;
        return Err(mismatch("expected an offer"));
    }
    let card = Card::make(id, ch, &m.mesh, &m.inviter, &m.nonce, name)
        .map_err(|e| SessionError::other(e.0))?;
    c.write(&Msg {
        t: "card".into(),
        card: Some(card),
        ..Msg::default()
    })
    .await?;
    let mut out = AccountOutcome {
        mesh_id: m.mesh,
        ..AccountOutcome::default()
    };
    // Go counts every element of a records line, null ones included.
    let mut got = 0usize;
    loop {
        let m = c.read().await?;
        match m.t.as_str() {
            "refused" => return Err(refused(m)),
            "queued" => {
                out.queued(m);
                return Ok(out);
            }
            "records" => {
                got += m.records.as_ref().map_or(0, Vec::len);
                out.records
                    .extend(m.records.into_iter().flatten().flatten());
                if got > MAX_RECORDS {
                    link.close(close_code::CRYPTO).await;
                    return Err(mismatch("more than 4096 records"));
                }
            }
            "done" => {
                if m.mesh != out.mesh_id {
                    link.close(close_code::CRYPTO).await;
                    return Err(mismatch("done names another mesh"));
                }
                return Ok(out);
            }
            _ => {}
        }
    }
}

/// `RefreshAccountQR`: asks a locked member over a confirmed kind 0x04 session to rotate this machine's QR challenge
/// and verify code.
pub(crate) async fn refresh_account_qr(
    link: &dyn Link,
    deadline: Instant,
) -> Result<AccountOutcome, JoinError> {
    let mut c = Lines::new(link, deadline);
    c.write(&Msg {
        t: "refresh-qr".into(),
        ..Msg::default()
    })
    .await?;
    let m = c.read().await?;
    if m.t == "refused" {
        return Err(refused(m));
    }
    if m.t != "qr-refreshed"
        || m.qr_request_id.is_empty()
        || m.qr_challenge.is_empty()
        || m.qr_verify_code.is_empty()
    {
        link.close(close_code::CRYPTO).await;
        return Err(SessionError::other("account join: expected qr-refreshed").into());
    }
    let mut out = AccountOutcome::default();
    out.queued(m);
    Ok(out)
}

/// `CheckPending`: asks a member over a confirmed kind 0x04 session what became of this machine's own request. A member
/// older than this question refuses it (`expected an assertion`).
pub(crate) async fn check_pending(
    link: &dyn Link,
    deadline: Instant,
) -> Result<PendingStatus, JoinError> {
    let mut c = Lines::new(link, deadline);
    c.write(&Msg {
        t: "check-pending".into(),
        ..Msg::default()
    })
    .await?;
    let m = c.read().await?;
    if m.t == "refused" {
        return Err(refused(m));
    }
    match (m.t.as_str(), m.status.as_str()) {
        ("pending-status", "queued") => Ok(PendingStatus::Queued {
            qr_stale: m.qr_stale,
        }),
        ("pending-status", "denied") => Ok(PendingStatus::Denied {
            until_ms: m.denied_until_ms,
        }),
        _ => {
            link.close(close_code::CRYPTO).await;
            Err(SessionError::other("account join: expected a pending-status").into())
        }
    }
}

/// `SameKey`: whether base64url key `k` names `b`. Go exports it and nothing in its daemon calls it; the tests pin it.
#[cfg(test)]
pub(crate) fn same_key(k: &str, b: &[u8]) -> bool {
    goat2_pen_proto::mesh::b64::decode_key(k).is_some_and(|d| d.as_slice() == b)
}
