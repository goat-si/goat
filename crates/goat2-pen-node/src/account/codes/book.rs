//! The bound-invite transitions of the invite book as pure functions over `goat2_pen_store::offers::Offers`: each one
//! runs inside [`super::port::BoundBook::transact`], which holds the book's lock, reads the clock under it, and commits
//! (or saves) what the transition returns before anything is answered or signalled.
//!
//! Ports `pen/internal/mesh/bound.go:79-128` (`CreateBound`, `CreateBoundNotify`), `invites.go:147` (`expired`),
//! `:362-454` (`terminal`, `Cancel`, `findLocked`, `boundLocked`, `Ack`), `:456-495` (`CancelAllLive`),
//! `:211-245` (`WaitExpiry` for a bound invite's wait) and the book half of `invitestatus.go:28-44` (`StatusOf`).
//!
//! Secrets (`invites.go:458-493`, Go clears a cancelled invite's secret once the commit succeeded): the store's
//! `Invite.secret` is a plain `Vec`, so every copy this part makes is wiped before it is dropped ([`Owned`],
//! [`wipe_invite`]): the entries a transition removes or replaces in its `next` book, the entries it looks up, and the
//! invite a create hands back. The book's own copies are the port's: see [`super::port`] for the commit contract.
//!
//! Owner: lane P2-G (account), part `codes`.

use goat2_pen_proto::mesh::bound::{Subject, valid_mint_id};
use goat2_pen_store::offers::{
    INVITE_ABSENT, INVITE_BURNED, INVITE_CANCELLED, INVITE_EXPIRED, Invite, Offers,
};
use zeroize::Zeroize as _;

use super::port::{Change, EndHook, Txn};

/// Zeroes an invite's secret in place and drops it.
pub(crate) fn wipe_invite(x: &mut Invite) {
    if let Some(mut s) = x.secret.take() {
        s.zeroize();
    }
}

/// Zeroes every secret a book copy holds (a `next` book a failed commit leaves, or the book a commit replaced).
pub(crate) fn wipe_offers(o: &mut Offers) {
    o.by_id.iter_mut().for_each(wipe_invite);
    o.fences.iter_mut().for_each(wipe_invite);
}

/// An invite this part owns, its secret wiped on drop.
pub(crate) struct Owned(pub(crate) Invite);

impl Drop for Owned {
    fn drop(&mut self) {
        wipe_invite(&mut self.0);
    }
}

impl std::ops::Deref for Owned {
    type Target = Invite;
    fn deref(&self) -> &Invite {
        &self.0
    }
}

/// `find(...).cloned()` held as [`Owned`].
fn found(offers: &Offers, id: &str, mint: &str) -> Option<Owned> {
    find(offers, id, mint).cloned().map(Owned)
}

/// Drops the entries `gone` picks from `list`, wiping each one's secret first.
fn remove_wiped(list: &mut Vec<Invite>, gone: impl Fn(&Invite) -> bool) {
    list.retain_mut(|e| {
        if gone(e) {
            wipe_invite(e);
            false
        } else {
            true
        }
    });
}

/// Replaces `slot` with `x`, wiping the secret it held.
fn replace_wiped(slot: &mut Invite, x: Invite) {
    wipe_invite(slot);
    *slot = x;
}

/// `maxBound`: a create is refused at this many bound entries (`invites.go:96-99`).
pub(crate) const MAX_BOUND: usize = 256;
/// `maxBoundAndFences`: a create or a fence is refused at this many bound entries and fences together.
pub(crate) const MAX_BOUND_AND_FENCES: usize = 512;

/// `errInviteRetired` (`invites.go:270`).
pub(crate) const ERR_RETIRED: &str =
    "this node's mesh changed while the invite was made; run goat2-pen invite again";
/// `ErrMintUsed` (`bound.go:75`).
pub(crate) const ERR_MINT_USED: &str = "this mintId already made an invite";
/// `ErrMintCancelled` (`bound.go:76`).
pub(crate) const ERR_MINT_CANCELLED: &str = "this mintId was cancelled before its invite was made";
/// `CreateBoundNotify`'s refusal of a malformed mint id (`bound.go:92-94`).
pub(crate) const ERR_MINT_INVALID: &str =
    "mintId is not 1 to 64 letters, digits, '-', '_', '.' or ':'";
/// `CreateBoundNotify`'s refusal of a passed expiry (`bound.go:106-108`).
pub(crate) const ERR_EXPIRES_FIRST: &str = "the invite would expire before it is made";
/// `CreateBoundNotify`'s cap (`bound.go:116-118`).
pub(crate) const ERR_TOO_MANY: &str = "too many bound invites kept; acknowledge settled ones first";
/// `Cancel`'s cap on fences (`invites.go:380-382`).
pub(crate) const ERR_TOO_MANY_FENCES: &str =
    "too many bound invites and cancels kept; acknowledge settled ones first";
/// `Ack`'s refusal of a live invite (`invites.go:441-443`).
pub(crate) const ERR_LIVE: &str = "the invite is live; cancel it first";
/// `Ack`'s answer.
pub(crate) const ACKED: &str = "acked";

/// `expired` (`invites.go:147`): a live entry whose expiry has come.
pub(crate) fn expired(x: &Invite, now: i64) -> bool {
    x.state.is_empty() && x.expires_at <= now
}

/// `terminal` (`invites.go:362-364`): the entry a bound invite keeps once it ended; no secret, no expiry.
pub(crate) fn terminal(x: &Invite, state: &str, at: i64, nonce: &str) -> Invite {
    Invite {
        id: x.id.clone(),
        subject: x.subject.clone(),
        mint_id: x.mint_id.clone(),
        state: state.into(),
        nonce: nonce.into(),
        at,
        ..Invite::default()
    }
}

/// `findLocked` (`invites.go:403-419`): the entry named by `id`, or by `mint` among the entries and then the fences.
pub(crate) fn find<'a>(offers: &'a Offers, id: &str, mint: &str) -> Option<&'a Invite> {
    if !id.is_empty() {
        return offers.by_id.iter().find(|x| x.id == id);
    }
    if mint.is_empty() {
        return None;
    }
    offers
        .by_id
        .iter()
        .find(|x| x.mint_id == mint)
        .or_else(|| offers.fences.iter().find(|x| x.mint_id == mint))
}

/// `boundLocked` (`invites.go:421-429`).
fn bound_count(offers: &Offers) -> usize {
    offers.by_id.iter().filter(|x| x.subject.is_some()).count()
}

fn upsert(list: &mut Vec<Invite>, x: Invite, same: impl Fn(&Invite) -> bool) {
    match list.iter_mut().find(|e| same(e)) {
        Some(slot) => replace_wiped(slot, x),
        None => list.push(x),
    }
}

/// The checks `CreateBoundNotify` makes before it takes the lock (`bound.go:89-94`).
pub(crate) fn check_bound(sub: &Subject, mint: &str) -> Result<(), String> {
    sub.valid().map_err(|e| e.0)?;
    if !mint.is_empty() && !valid_mint_id(mint) {
        return Err(ERR_MINT_INVALID.into());
    }
    Ok(())
}

/// `CreateBoundNotify` under the lock (`bound.go:100-127`): `x` is the new invite (id, secret, expiry, subject and mint
/// id made before the lock); `attach` is the maker's end hook, attached with the commit.
pub(crate) fn create_bound(
    t: &Txn<'_>,
    x: &Invite,
    attach: Option<EndHook>,
) -> Result<Change, String> {
    if t.retired {
        return Err(ERR_RETIRED.into());
    }
    if x.expires_at <= t.now {
        return Err(ERR_EXPIRES_FIRST.into());
    }
    if !x.mint_id.is_empty()
        && let Some(prior) = find(t.offers, "", &x.mint_id)
    {
        return Err(if prior.id.is_empty() {
            ERR_MINT_CANCELLED
        } else {
            ERR_MINT_USED
        }
        .into());
    }
    let n = bound_count(t.offers);
    if n >= MAX_BOUND || n + t.offers.fences.len() >= MAX_BOUND_AND_FENCES {
        return Err(ERR_TOO_MANY.into());
    }
    let mut next = t.offers.clone();
    upsert(&mut next.by_id, x.clone(), |e| e.id == x.id);
    Ok(Change::Commit {
        next,
        attach: attach.map(|h| (x.id.clone(), h)),
        cancelled: Vec::new(),
    })
}

/// `Cancel` (`invites.go:366-401`): the state the invite is in and the change to make. A mint id that names nothing
/// yet is fenced; a live invite becomes a cancelled entry (bound) or is dropped (ordinary), and its maker's signals fire
/// after the commit.
pub(crate) fn cancel(t: &Txn<'_>, id: &str, mint: &str) -> Result<(String, Change), String> {
    let Some(x) = found(t.offers, id, mint) else {
        if mint.is_empty() {
            return Ok((INVITE_ABSENT.into(), Change::Keep));
        }
        if t.offers.fences.len() + bound_count(t.offers) >= MAX_BOUND_AND_FENCES {
            return Err(ERR_TOO_MANY_FENCES.into());
        }
        let mut next = t.offers.clone();
        let fence = Invite {
            mint_id: mint.into(),
            state: INVITE_CANCELLED.into(),
            at: t.now,
            ..Invite::default()
        };
        upsert(&mut next.fences, fence, |e| e.mint_id == mint);
        // Go looks up the zero invite's signals here: none.
        return Ok((INVITE_CANCELLED.into(), commit(next, Vec::new())));
    };
    if !x.state.is_empty() {
        return Ok((x.state.clone(), Change::Keep));
    }
    if expired(&x, t.now) {
        return Ok((INVITE_EXPIRED.into(), Change::Save));
    }
    let mut next = t.offers.clone();
    if x.subject.is_none() {
        remove_wiped(&mut next.by_id, |e| e.id == x.id);
    } else if let Some(slot) = next.by_id.iter_mut().find(|e| e.id == x.id) {
        replace_wiped(slot, terminal(&x, INVITE_CANCELLED, t.now, ""));
    }
    Ok((INVITE_CANCELLED.into(), commit(next, vec![x.id.clone()])))
}

fn commit(next: Offers, cancelled: Vec<String>) -> Change {
    Change::Commit {
        next,
        attach: None,
        cancelled,
    }
}

/// `Ack` (`invites.go:431-454`): forgets a terminal entry or fence; a live one is refused.
pub(crate) fn ack(t: &Txn<'_>, id: &str, mint: &str) -> Result<(String, Change), String> {
    let Some(x) = found(t.offers, id, mint) else {
        return Ok((INVITE_ABSENT.into(), Change::Keep));
    };
    if x.state.is_empty() && !expired(&x, t.now) {
        return Err(ERR_LIVE.into());
    }
    let mut next = t.offers.clone();
    if x.id.is_empty() {
        remove_wiped(&mut next.fences, |e| e.mint_id == x.mint_id);
    } else {
        remove_wiped(&mut next.by_id, |e| e.id == x.id);
    }
    Ok((ACKED.into(), commit(next, Vec::new())))
}

/// `CancelAllLive` (`invites.go:456-495`): every live invite cancelled (bound ones kept as cancelled entries), with
/// the count; nothing is written when none was live.
pub(crate) fn cancel_all_live(t: &Txn<'_>) -> (usize, Change) {
    let mut next = t.offers.clone();
    let mut cancelled = Vec::new();
    for x in &t.offers.by_id {
        if !x.state.is_empty() || expired(x, t.now) {
            continue;
        }
        cancelled.push(x.id.clone());
        if x.subject.is_none() {
            remove_wiped(&mut next.by_id, |e| e.id == x.id);
        } else if let Some(slot) = next.by_id.iter_mut().find(|e| e.id == x.id) {
            replace_wiped(slot, terminal(x, INVITE_CANCELLED, t.now, ""));
        }
    }
    if cancelled.is_empty() {
        wipe_offers(&mut next);
        return (0, Change::Keep);
    }
    (cancelled.len(), commit(next, cancelled))
}

/// What the book holds for one reference, as `StatusOf` reads it under the book's lock (`invitestatus.go:31-41`): the
/// entry (without its secret) after an expired bound invite is settled (an expired entry at its expiry), and whether
/// the settling write must happen first.
pub(crate) fn status_entry(t: &Txn<'_>, id: &str, mint: &str) -> (Option<Invite>, Change) {
    let Some(x) = find(t.offers, id, mint) else {
        return (None, Change::Keep);
    };
    if x.subject.is_some() && expired(x, t.now) {
        // commitLocked turns it into this entry; it stays findable by its id and mint id
        let settled = terminal(x, INVITE_EXPIRED, x.expires_at, "");
        return (Some(settled), Change::Save);
    }
    let copy = Invite {
        id: x.id.clone(),
        secret: None,
        expires_at: x.expires_at,
        subject: x.subject.clone(),
        mint_id: x.mint_id.clone(),
        state: x.state.clone(),
        nonce: x.nonce.clone(),
        at: x.at,
    };
    (Some(copy), Change::Keep)
}

/// A bound invite's wait when its timer fires (`WaitExpiry`, `invites.go:211-245`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WaitState {
    /// Not expired by the node's clock yet: this many milliseconds are left.
    Live(i64),
    /// Burned, cancelled or expired (the store's state names).
    Ended(String),
}

/// `WaitExpiry`: `ended` is what the maker's signals already say. An expiry is saved before it is answered.
pub(crate) fn wait_expiry(
    t: &Txn<'_>,
    id: &str,
    ended: Option<&'static str>,
) -> (WaitState, Change) {
    if let Some(s) = ended {
        return (WaitState::Ended(s.into()), Change::Keep);
    }
    match t.offers.by_id.iter().find(|x| x.id == id) {
        None => (WaitState::Ended(INVITE_EXPIRED.into()), Change::Save),
        Some(x) if !x.state.is_empty() => (WaitState::Ended(x.state.clone()), Change::Keep),
        Some(x) if !expired(x, t.now) => (WaitState::Live(x.expires_at - t.now), Change::Keep),
        Some(_) => (WaitState::Ended(INVITE_EXPIRED.into()), Change::Save),
    }
}

/// Whether `state` is a burned one (for a waiter).
pub(crate) fn is_burned(state: &str) -> bool {
    state == INVITE_BURNED
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;
