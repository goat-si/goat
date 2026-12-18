//! The plain `invite` op: a single-use join token for this node's relays, and with `wait` the outcome of that
//! invite on the same connection (admitted, burned, cancelled or expired) until the client hangs up.
//!
//! Bound invites stay P2-G's. The control server routes every line carrying `subject`, `mintId` or `expiresAt` (even
//! `null`) to the bound handler before decoding, and a node without one answers `unknown op`; this handler checks the
//! raw line again, so such a request is refused without effect and never becomes a plain invite
//! (`pen/internal/daemon/boundinvite.go:76-93`, `control.go:282-289`).
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/daemon/control.go:700-857` (`InviteReply`,
//! `requireRelaysForInvite`, `createInviteNotify`, `inviteReply`, `controlInvite`, `awaitJoin`).

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::reply::{InviteOutcome, InviteReply, invite_expiry_error_line};
use goat2_pen_proto::control::{error_line, is_bound_op, unknown_op};
use goat2_pen_proto::tokens::invite::{InviteToken, MAX_TOKEN_RELAYS};
use goat2_pen_store::offers::{INVITE_BURNED, INVITE_CANCELLED, Invite};
use zeroize::Zeroizing;

use super::book::{Ended, ExpiryState, InviteBook, Signals};
use super::commands::{install_command, install_command_windows};
use super::node::{JoinOutcome, MESH_SESSION_TIMEOUT, Membership};
use crate::control::{ControlConn, MemberJson, OpCall};

/// `errNoRelaysForInvite`.
pub const NO_RELAYS: &str = "no relay configured; invite tokens require at least one relay";
/// An invite's lifetime when the request names none (`goat2-pen invite --ttl`'s default).
pub const DEFAULT_TTL_MS: i64 = 10 * 60 * 1000;

impl Membership {
    /// `requireRelaysForInvite`: the relay plan's mesh relays (configured, then learned), at most 8.
    fn invite_relays(&self) -> Result<Vec<String>, String> {
        let mut relays = self.relay_hooks().mesh_relays(&self.core);
        if relays.is_empty() {
            return Err(NO_RELAYS.into());
        }
        relays.truncate(MAX_TOKEN_RELAYS);
        Ok(relays)
    }

    /// `createInviteNotify`: a plain invite in `book`, its reply and the invite's id. Refused with
    /// [`super::ACCOUNT_DELETING`] while an account deletion runs, before anything is written (`control.go:733-735`),
    /// and again under the book's lock when the deletion's sweep ran since the book's epoch was read here, first
    /// ([`InviteBook::create`]): Go's single check comes before `requireRelaysForInvite` and the lock, so an invite
    /// that passed it could be published after `CancelAllLive` swept the book (`account.go:2088`).
    pub(crate) fn create_invite(
        &self,
        book: &InviteBook,
        ttl_ms: i64,
        sig: Option<Signals>,
    ) -> Result<(InviteReply, String), String> {
        let since = book.epoch();
        self.not_deleting()?;
        let relays = self.invite_relays()?;
        let ttl = if ttl_ms <= 0 { DEFAULT_TTL_MS } else { ttl_ms };
        let inv = book.create(ttl, self.core.now_ms(), sig, since, || {
            self.account_deleting()
        })?;
        // a live invite must be answerable over a relay (reach.go)
        self.core.poke_reach();
        let reply = self.invite_reply(&inv, &relays)?;
        Ok((reply, inv.id.clone()))
    }

    /// `inviteReply`.
    fn invite_reply(&self, inv: &Invite, relays: &[String]) -> Result<InviteReply, String> {
        let Some(first) = relays.first() else {
            return Err(NO_RELAYS.into());
        };
        let mut secret = Zeroizing::new([0u8; 32]);
        match inv.secret.as_deref() {
            Some(s) if s.len() == 32 => secret.copy_from_slice(s),
            _ => return Err("invite: no secret".into()),
        }
        let keys = self.core.keys();
        let decode =
            |k: &str| goat2_pen_proto::mesh::b64::decode_key(k).ok_or("invite: bad node key");
        let tok = InviteToken {
            sign_pub: decode(&keys.sign_pub)?,
            noise_pub: decode(&keys.noise_pub)?,
            secret,
            relays: relays.to_vec(),
        };
        let ch = self.core.channel();
        let s = tok.encode(ch);
        let dl = self.download_relay();
        Ok(InviteReply {
            token: s.as_str().into(),
            relay: first.clone(),
            expires_at: inv.expires_at,
            command: install_command(ch, &dl, &s).into(),
            windows_command: install_command_windows(ch, &dl, &s).into(),
            id: String::new(),
            mint_id: String::new(),
        })
    }
}

/// Serves `invite` (with or without `wait`).
pub(crate) async fn serve(m: Arc<Membership>, call: OpCall) {
    let OpCall {
        request,
        line,
        mut conn,
        ..
    } = call;
    if is_bound_op(&line) {
        // P2-G's; never a plain invite (the server routes these lines elsewhere, this is the second check)
        let _ = conn.write(&unknown_op(&request.op)).await;
        return;
    }
    let book = m.book();
    if !request.wait {
        let out = match m.create_invite(&book, request.ttl_ms, None) {
            Ok((r, _)) => encoder_line(&r),
            Err(e) => error_line(&e),
        };
        let _ = conn.write(&out).await;
        return;
    }
    let sig = Signals::default();
    match m.create_invite(&book, request.ttl_ms, Some(sig.clone())) {
        Ok((r, id)) => await_join(&m, conn, r, &book, &id, sig).await,
        Err(e) => {
            let _ = conn.write(&error_line(&e)).await;
        }
    }
}

fn outcome_line(o: JoinOutcome) -> Vec<u8> {
    match o.member {
        Some(member) => InviteOutcome::Admitted {
            member: MemberJson(member),
            delivered: o.delivered,
        },
        None => InviteOutcome::Burned,
    }
    .line()
}

fn plain(o: InviteOutcome<MemberJson>) -> Vec<u8> {
    o.line()
}

/// `awaitJoin`: answers `r`, then what became of the invite, until the client hangs up or the daemon stops.
async fn await_join(
    m: &Arc<Membership>,
    conn: ControlConn,
    r: InviteReply,
    book: &InviteBook,
    id: &str,
    sig: Signals,
) {
    let mut outcome = m.add_waiter(id);
    struct Unwait<'a>(&'a Membership, &'a str);
    impl Drop for Unwait<'_> {
        fn drop(&mut self) {
            self.0.drop_waiter(self.1);
        }
    }
    let _unwait = Unwait(m, id);
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&encoder_line(&r)).await.is_err() {
        return;
    }
    let mut stop = m.core.stop_signal();
    let until = |ms: i64| Duration::from_millis(u64::try_from(ms).unwrap_or(0));
    let mut expiry = Box::pin(tokio::time::sleep(until(r.expires_at - m.core.now_ms())));
    loop {
        tokio::select! {
            o = &mut outcome => {
                if let Ok(o) = o {
                    let _ = writer.write(&outcome_line(o)).await;
                }
                return;
            }
            e = sig.wait() => match e {
                Ended::Cancelled => {
                    let _ = writer.write(&plain(InviteOutcome::Cancelled)).await;
                    return;
                }
                Ended::Burned => break,
            },
            () = &mut expiry => match book.wait_expiry(id, &sig, || m.core.now_ms()) {
                Err(e) => {
                    let _ = writer.write(&invite_expiry_error_line(&e)).await;
                    return;
                }
                // fired early by the node's clock (it was set back): wait for the time left
                Ok(ExpiryState::Live(left)) => {
                    expiry = Box::pin(tokio::time::sleep(until(left)));
                }
                Ok(ExpiryState::Ended(s)) if s == INVITE_BURNED => break,
                Ok(ExpiryState::Ended(s)) => {
                    let o = if s == INVITE_CANCELLED { InviteOutcome::Cancelled } else { InviteOutcome::Expired };
                    let _ = writer.write(&plain(o)).await;
                    return;
                }
            },
            () = reader.gone() => return,
            _ = stop.stopped() => return,
        }
    }
    // a join used the invite: its outcome is the answer, for as long as that join may run
    tokio::select! {
        o = &mut outcome => {
            let line = match o {
                Ok(o) => outcome_line(o),
                Err(_) => plain(InviteOutcome::Burned),
            };
            let _ = writer.write(&line).await;
        }
        () = tokio::time::sleep(MESH_SESSION_TIMEOUT) => {
            let _ = writer.write(&plain(InviteOutcome::Burned)).await;
        }
        () = reader.gone() => {}
        _ = stop.stopped() => {}
    }
}
