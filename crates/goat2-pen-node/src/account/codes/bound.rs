//! The bound-invite lines (contract "Bound invites"): `invite` with a `subject` (and a `mintId` with an absolute
//! `expiresAt`), `invite.cancel`, `invite.status` and `invite.ack`. P2-A's server routes every line
//! `goat2_pen_proto::control::is_bound_op` accepts here before decoding it (on a verified connection of a node that
//! did not fail closed); the decoding, `validRef` and `boundExpiry` are the proto crate's.
//!
//! Ports `pen/internal/daemon/boundinvite.go:98-184` (`controlBound`), `:186-215` (`maxBoundExpiry`, `boundExpiry`),
//! `control.go:714-760` (`requireRelaysForInvite`, `inviteReply`) and `:762-857` (`awaitJoin` for a bound invite),
//! and `pen/internal/mesh/bound.go:86-128` (`CreateBoundNotify`) with `invites.go:272-278` (`newInvite`).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use goat2_pen_proto::control::bound::{
    BoundInviteRequest, BoundRequest, Expiry, InviteCancelReply, RefOp, bound_expiry, decode_bound,
};
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::reply::{InviteOutcome, InviteReply, invite_expiry_error_line};
use goat2_pen_proto::identity::fill_random;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::bound::Subject;
use goat2_pen_proto::noise::invite_id;
use goat2_pen_proto::tokens::invite::{InviteToken, MAX_TOKEN_RELAYS};
use goat2_pen_store::offers::{INVITE_BURNED, INVITE_CANCELLED, Invite};
use tokio::sync::watch;
use zeroize::Zeroizing;

use super::book::{self, WaitState};
use super::port::{BoundBook, EndHook, run, run_sweep};
use super::{seams, status};
use crate::account::Account;
use crate::control::{ControlConn, MemberJson, OpCall};
use crate::membership::commands::{install_command, install_command_windows};
use crate::membership::{Ended, JoinOutcome, MESH_SESSION_TIMEOUT, Membership, NO_RELAYS};

/// `isAccountDeleting`'s refusal (`boundinvite.go:140-143`).
pub(crate) const ERR_ACCOUNT_DELETING: &str = "account deletion is in progress";

/// The node's clock in Unix nanoseconds (Go's `d.now()` keeps nanoseconds).
pub(crate) fn now_ns(acct: &Account) -> i128 {
    match (acct.core.settings().now)().duration_since(UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(e) => -i128::try_from(e.duration().as_nanos()).unwrap_or(i128::MAX),
    }
}

/// `time.Time.UnixMilli` of a Unix nanosecond time (floor, as Go).
fn unix_milli(ns: i128) -> i64 {
    i64::try_from(ns.div_euclid(1_000_000)).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX })
}

/// `requireRelaysForInvite`: the relays the token carries (configured, then learned), at most 8.
pub(crate) fn require_relays_for_invite(acct: &Account) -> Result<Vec<String>, String> {
    let mut relays = match acct.hooks().membership() {
        Some(m) => m.relay_hooks().mesh_relays(&acct.core),
        None => acct.core.config().relay_list(),
    };
    if relays.is_empty() {
        return Err(NO_RELAYS.into());
    }
    relays.truncate(MAX_TOKEN_RELAYS);
    Ok(relays)
}

/// `inviteReply`: the token for `inv` over `relays`, with the install commands.
pub(crate) fn invite_reply(
    acct: &Account,
    inv: &Invite,
    relays: &[String],
) -> Result<InviteReply, String> {
    let Some(first) = relays.first() else {
        return Err(NO_RELAYS.into());
    };
    let mut secret = Zeroizing::new([0u8; 32]);
    match inv.secret.as_deref() {
        Some(s) if s.len() == 32 => secret.copy_from_slice(s),
        _ => return Err("invite: no secret".into()),
    }
    let tok = InviteToken {
        sign_pub: *acct.id.sign_pub(),
        noise_pub: *acct.id.noise_pub(),
        secret,
        relays: relays.to_vec(),
    };
    let ch = acct.core.channel();
    let s = tok.encode(ch);
    let dl = match acct.hooks().membership() {
        Some(m) => m.download_relay(),
        None => crate::membership::commands::download_relay_of(ch, &acct.core.config()),
    };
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

/// `newInvite` with its subject: a fresh secret and its id.
fn new_bound_invite(
    acct: &Account,
    sub: Subject,
    mint: &str,
    expires_at: i64,
) -> Result<Invite, String> {
    let mut secret = Zeroizing::new([0u8; 32]);
    fill_random(secret.as_mut()).map_err(|e| e.to_string())?;
    let mut inv = Invite::default();
    inv.id = invite_id(acct.core.channel(), secret.as_ref());
    inv.secret = Some(secret.to_vec());
    inv.expires_at = expires_at;
    inv.subject = Some(sub);
    inv.mint_id = mint.into();
    Ok(inv)
}

/// `CreateBoundNotify`: an invite that admits only `sub`, valid until `expires_at` (Unix ms); `hook` hears its end.
/// The caller's copy wipes its secret when dropped. Refused with [`ERR_ACCOUNT_DELETING`] under the book's lock, before
/// anything is written, when the book's sweep epoch is no longer `since` (the caller read [`BoundBook::epoch`] when it
/// started, before its deletion check and its relay selection) or an account deletion runs: Go checks only once, before
/// the lock (`boundinvite.go:140-143`), so a mint that passed could be published after the deletion's
/// `CancelAllLive` (`account.go:2088`).
pub(crate) fn create_bound(
    acct: &Account,
    book: &dyn BoundBook,
    sub: Subject,
    mint: &str,
    expires_at: i64,
    hook: Option<EndHook>,
    since: u64,
) -> Result<book::Owned, String> {
    book::check_bound(&sub, mint)?;
    let x = book::Owned(new_bound_invite(acct, sub, mint, expires_at)?);
    run(book, &|| acct.core.now_ms(), |t| {
        if t.epoch != since || acct.is_account_deleting() {
            return Err(ERR_ACCOUNT_DELETING.into());
        }
        Ok(((), book::create_bound(t, &x, hook.clone())?))
    })?;
    Ok(x)
}

/// `Cancel`: the state the invite is in once cancelled.
pub(crate) fn cancel(
    acct: &Account,
    book: &dyn BoundBook,
    id: &str,
    mint: &str,
) -> Result<String, String> {
    run(book, &|| acct.core.now_ms(), |t| book::cancel(t, id, mint))
}

/// `Ack`.
pub(crate) fn ack(
    acct: &Account,
    book: &dyn BoundBook,
    id: &str,
    mint: &str,
) -> Result<String, String> {
    run(book, &|| acct.core.now_ms(), |t| book::ack(t, id, mint))
}

impl Account {
    /// `inviteBook().CancelAllLive(now)` (`invites.go:456-495`): cancels every live invite, bound or not, and ends
    /// the waits on them; the count. Account deletion calls it (`account.go:2088`), as a sweep: the book's sweep
    /// epoch rises even when nothing was live ([`BoundBook::sweep`]).
    pub(crate) fn cancel_all_live(&self, now_ms: i64) -> Result<usize, String> {
        let book = seams::invite_book(self)?;
        run_sweep(book.as_ref(), &|| now_ms, |t| Ok(book::cancel_all_live(t)))
    }
}

/// `controlBound`: serves one bound-invite line.
pub(crate) async fn serve(acct: Arc<Account>, call: OpCall) {
    let OpCall { line, mut conn, .. } = call;
    // The book and its sweep epoch first, before the deletion check: a mint is refused at its publication when a
    // deletion's sweep ran since (`create_bound`).
    let live = seams::invite_book(&acct);
    let since = live.as_ref().map_or(0, |b| b.epoch());
    let decoded = decode_bound(&line, acct.is_account_deleting());
    let req = match decoded {
        Ok(r) => r,
        Err(e) => {
            let _ = conn.write(&error_line(e)).await;
            return;
        }
    };
    let book = match live {
        Ok(b) => b,
        Err(e) => {
            let _ = conn.write(&error_line(&e)).await;
            return;
        }
    };
    let (request, has) = match req {
        BoundRequest::Ref { op, reference } => {
            let (id, mint) = (reference.invite_id.as_str(), reference.mint_id.as_str());
            let out = match op {
                RefOp::Status => {
                    status::status_of(&acct.core, book.as_ref(), id, mint).map(|s| encoder_line(&s))
                }
                RefOp::Ack => ack(&acct, book.as_ref(), id, mint)
                    .map(|state| ref_line("invite-ack", id, mint, state)),
                RefOp::Cancel => cancel(&acct, book.as_ref(), id, mint)
                    .map(|state| ref_line("invite-cancel", id, mint, state)),
            };
            let _ = conn.write(&out.unwrap_or_else(|e| error_line(&e))).await;
            return;
        }
        BoundRequest::Invite { request, has } => (request, has),
    };
    match make(&acct, book.as_ref(), &request, &has, since) {
        Err(e) => {
            let _ = conn.write(&error_line(&e)).await;
        }
        Ok((r, None)) => {
            let _ = conn.write(&encoder_line(&r)).await;
        }
        Ok((r, Some(ended))) => await_join(&acct, conn, r, book, ended).await,
    }
}

fn ref_line(t: &str, id: &str, mint: &str, state: String) -> Vec<u8> {
    encoder_line(&InviteCancelReply {
        t: t.into(),
        invite_id: id.into(),
        mint_id: mint.into(),
        state,
    })
}

/// The bound invite's answer, and with `wait` what its end hook reports.
/// What a waiting maker hears from the invite's end hook.
type EndWatch = watch::Receiver<Option<Ended>>;

fn make(
    acct: &Account,
    book: &dyn BoundBook,
    req: &BoundInviteRequest,
    has: &std::collections::BTreeSet<String>,
    since: u64,
) -> Result<(InviteReply, Option<EndWatch>), String> {
    let now = now_ns(acct);
    let expires_at = match bound_expiry(req, has, now).map_err(str::to_owned)? {
        Expiry::At(ms) => ms,
        Expiry::After(ttl_ns) => unix_milli(now + i128::from(ttl_ns)),
    };
    let relays = require_relays_for_invite(acct)?;
    let (hook, ended) = if req.wait {
        let (tx, rx) = watch::channel(None);
        let hook: EndHook = Arc::new(move |e: Ended| {
            tx.send_if_modified(|s| {
                if s.is_some() {
                    return false;
                }
                *s = Some(e);
                true
            });
        });
        (Some(hook), Some(rx))
    } else {
        (None, None)
    };
    let sub = req.subject.clone().unwrap_or_default();
    let sub = Subject {
        sign_pub: sub.sign_pub,
        noise_pub: sub.noise_pub,
        name: sub.name,
    };
    let inv = create_bound(acct, book, sub, &req.mint_id, expires_at, hook, since)?;
    let mut r = invite_reply(acct, &inv, &relays)?;
    r.id.clone_from(&inv.id);
    r.mint_id.clone_from(&inv.mint_id);
    Ok((r, ended))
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

/// Removes the invite's waiter when the wait ends.
struct Unwait<'a>(Option<&'a Membership>, &'a str);

impl Drop for Unwait<'_> {
    fn drop(&mut self) {
        if let Some(m) = self.0 {
            m.drop_waiter(self.1);
        }
    }
}

/// Waits until `rx` holds what ended the invite.
async fn ended(rx: &mut watch::Receiver<Option<Ended>>) -> Ended {
    loop {
        if let Some(e) = *rx.borrow_and_update() {
            return e;
        }
        if rx.changed().await.is_err() {
            // the hook (the sender) was dropped with the book's entry: nothing more will come
            std::future::pending::<()>().await;
        }
    }
}

/// `awaitJoin`: answers `r`, then what became of the bound invite (a join's outcome, its cancel or its expiry) until
/// the client hangs up or the daemon stops.
async fn await_join(
    acct: &Arc<Account>,
    conn: ControlConn,
    r: InviteReply,
    book: Arc<dyn BoundBook>,
    mut end: watch::Receiver<Option<Ended>>,
) {
    let m = acct.hooks().membership().cloned();
    let id = r.id.clone();
    let mut outcome = m.as_ref().map(|m| m.add_waiter(&id));
    let _unwait = Unwait(m.as_deref(), &id);
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&encoder_line(&r)).await.is_err() {
        return;
    }
    let core = Arc::clone(&acct.core);
    let mut stop = core.stop_signal();
    let until = |ms: i64| Duration::from_millis(u64::try_from(ms).unwrap_or(0));
    let mut expiry = Box::pin(tokio::time::sleep(until(r.expires_at - core.now_ms())));
    let next_outcome = |o: &mut Option<tokio::sync::oneshot::Receiver<JoinOutcome>>| {
        let o = o.take();
        async move {
            match o {
                Some(rx) => rx.await.ok(),
                None => std::future::pending().await,
            }
        }
    };
    let mut waiting = Box::pin(next_outcome(&mut outcome));
    loop {
        tokio::select! {
            o = &mut waiting => {
                if let Some(o) = o {
                    let _ = writer.write(&outcome_line(o)).await;
                }
                return;
            }
            e = ended(&mut end) => match e {
                Ended::Cancelled => {
                    let _ = writer.write(&plain(InviteOutcome::Cancelled)).await;
                    return;
                }
                Ended::Burned => break,
            },
            () = &mut expiry => {
                let fired = (*end.borrow()).map(|e| match e {
                    Ended::Burned => INVITE_BURNED,
                    Ended::Cancelled => INVITE_CANCELLED,
                });
                let state = run(book.as_ref(), &|| core.now_ms(), |t| Ok(book::wait_expiry(t, &id, fired)));
                match state {
                    Err(e) => {
                        let _ = writer.write(&invite_expiry_error_line(&e)).await;
                        return;
                    }
                    // fired early by the node's clock (it was set back): wait for the time left
                    Ok(WaitState::Live(left)) => expiry = Box::pin(tokio::time::sleep(until(left))),
                    Ok(WaitState::Ended(s)) if book::is_burned(&s) => break,
                    Ok(WaitState::Ended(s)) => {
                        let o = if s == INVITE_CANCELLED { InviteOutcome::Cancelled } else { InviteOutcome::Expired };
                        let _ = writer.write(&plain(o)).await;
                        return;
                    }
                }
            }
            () = reader.gone() => return,
            _ = stop.stopped() => return,
        }
    }
    // a join used the invite: its outcome is the answer, for as long as that join may run
    tokio::select! {
        o = &mut waiting => {
            let line = match o {
                Some(o) => outcome_line(o),
                None => plain(InviteOutcome::Burned),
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

/// The subject a bound invite names, from a key pair and a name (code join).
pub(crate) fn subject_of(sign_pub: &str, noise: &[u8; 32], name: &str) -> Subject {
    Subject {
        sign_pub: sign_pub.into(),
        noise_pub: b64::encode(noise),
        name: name.into(),
    }
}
