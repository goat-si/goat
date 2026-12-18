//! Pure invite-book transitions for the P2-G integration.
//!
//! The caller must hold the membership book lock while reading the clock, applying a transition,
//! persisting the resulting book, and publishing signals. For status, take the mesh store lock
//! before the book lock (`pen/internal/mesh/invitestatus.go:31-34`). Do not hold either across await.

use goat2_pen_proto::mesh::bound::{Subject, valid_mint_id};
use goat2_pen_store::offers::{INVITE_ABSENT, INVITE_CANCELLED, INVITE_EXPIRED, Invite, Offers};

const MAX_BOUND: usize = 256;
const MAX_BOUND_AND_FENCES: usize = 512;

/// One atomic transaction. The implementer must commit before publishing changes or signals,
/// and discard all changes on error. A retired book must follow Go's `commitLocked` semantics.
pub(crate) trait BoundBook {
    fn transact<T>(
        &self,
        f: impl FnOnce(&mut Offers, bool, i64) -> Result<(T, bool), String>,
    ) -> Result<T, String>;
}

fn find<'a>(offers: &'a Offers, id: &str, mint: &str) -> Option<&'a Invite> {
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

fn bound_count(offers: &Offers) -> usize {
    offers.by_id.iter().filter(|x| x.subject.is_some()).count()
}

fn terminal(x: &Invite, now: i64) -> Invite {
    Invite {
        id: x.id.clone(),
        subject: x.subject.clone(),
        mint_id: x.mint_id.clone(),
        state: INVITE_CANCELLED.into(),
        at: now,
        ..Invite::default()
    }
}

/// `CreateBoundNotify`, `pen/internal/mesh/bound.go:94-128`: caller generates the id and secret
/// before the lock, attaches a signal under the lock and publishes neither until the commit succeeds.
pub(crate) fn create_bound(
    offers: &mut Offers,
    retired: bool,
    now: i64,
    invite: Invite,
    subject: Subject,
) -> Result<(), String> {
    subject.valid().map_err(|e| e.to_string())?;
    if !invite.mint_id.is_empty() && !valid_mint_id(&invite.mint_id) {
        return Err("mintId is not 1 to 64 letters, digits, '-', '_', '.' or ':'".into());
    }
    if retired {
        return Err(
            "this node's mesh changed while the invite was made; run goat2-pen invite again".into(),
        );
    }
    if invite.expires_at <= now {
        return Err("the invite would expire before it is made".into());
    }
    if !invite.mint_id.is_empty()
        && let Some(old) = find(offers, "", &invite.mint_id)
    {
        return Err(if old.id.is_empty() {
            "this mintId was cancelled before its invite was made"
        } else {
            "this mintId already made an invite"
        }
        .into());
    }
    let count = bound_count(offers);
    if count >= MAX_BOUND || count + offers.fences.len() >= MAX_BOUND_AND_FENCES {
        return Err("too many bound invites kept; acknowledge settled ones first".into());
    }
    let mut x = invite;
    x.subject = Some(subject);
    if let Some(old) = offers.by_id.iter_mut().find(|old| old.id == x.id) {
        *old = x;
    } else {
        offers.by_id.push(x);
    }
    Ok(())
}

/// `Cancel`, `pen/internal/mesh/invites.go:370-401`. The bool says a commit is required;
/// the caller signals the removed/settled invite only after that commit succeeds.
pub(crate) fn cancel(
    offers: &mut Offers,
    id: &str,
    mint: &str,
    now: i64,
) -> Result<(String, bool), String> {
    let Some(x) = find(offers, id, mint).cloned() else {
        if mint.is_empty() {
            return Ok((INVITE_ABSENT.into(), false));
        }
        if offers.fences.len() + bound_count(offers) >= MAX_BOUND_AND_FENCES {
            return Err(
                "too many bound invites and cancels kept; acknowledge settled ones first".into(),
            );
        }
        offers.fences.push(Invite {
            mint_id: mint.into(),
            state: INVITE_CANCELLED.into(),
            at: now,
            ..Invite::default()
        });
        return Ok((INVITE_CANCELLED.into(), true));
    };
    if !x.state.is_empty() {
        return Ok((x.state, false));
    }
    if x.expires_at <= now {
        return Ok((INVITE_EXPIRED.into(), true));
    }
    if x.subject.is_none() {
        offers.by_id.retain(|v| v.id != x.id);
    } else if let Some(slot) = offers.by_id.iter_mut().find(|v| v.id == x.id) {
        *slot = terminal(&x, now);
    }
    Ok((INVITE_CANCELLED.into(), true))
}

/// `Ack`, `pen/internal/mesh/invites.go:433-455`; an expired invite can be acknowledged directly.
pub(crate) fn ack(
    offers: &mut Offers,
    id: &str,
    mint: &str,
    now: i64,
) -> Result<(String, bool), String> {
    let Some(x) = find(offers, id, mint).cloned() else {
        return Ok((INVITE_ABSENT.into(), false));
    };
    if x.state.is_empty() && x.expires_at > now {
        return Err("the invite is live; cancel it first".into());
    }
    if x.id.is_empty() {
        offers.fences.retain(|v| v.mint_id != x.mint_id);
    } else {
        offers.by_id.retain(|v| v.id != x.id);
    }
    Ok(("acked".into(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_refuses_mint_until_acknowledged() {
        let mut offers = Offers::default();
        assert_eq!(
            cancel(&mut offers, "", "mint", 10).unwrap(),
            ("cancelled".into(), true)
        );
        assert_eq!(
            cancel(&mut offers, "", "mint", 11).unwrap(),
            ("cancelled".into(), false)
        );
        assert_eq!(
            ack(&mut offers, "", "mint", 12).unwrap(),
            ("acked".into(), true)
        );
        assert_eq!(
            ack(&mut offers, "", "mint", 13).unwrap(),
            ("absent".into(), false)
        );
    }

    #[test]
    fn cancel_live_bound_and_ack_expired() {
        let mut offers = Offers::default();
        offers.by_id.push(Invite {
            id: "a".into(),
            mint_id: "m".into(),
            subject: Some(Subject::default()),
            secret: Some(vec![1]),
            expires_at: 100,
            ..Invite::default()
        });
        assert_eq!(
            ack(&mut offers, "a", "", 99).unwrap_err(),
            "the invite is live; cancel it first"
        );
        assert_eq!(
            cancel(&mut offers, "a", "", 99).unwrap(),
            ("cancelled".into(), true)
        );
        assert!(offers.by_id[0].secret.is_none());
        assert_eq!(offers.by_id[0].at, 99);
        assert_eq!(
            ack(&mut offers, "", "m", 100).unwrap(),
            ("acked".into(), true)
        );
        offers.by_id.push(Invite {
            id: "b".into(),
            expires_at: 100,
            ..Invite::default()
        });
        assert_eq!(
            cancel(&mut offers, "b", "", 100).unwrap(),
            ("expired".into(), true)
        );
        assert_eq!(
            ack(&mut offers, "b", "", 100).unwrap(),
            ("acked".into(), true)
        );
    }
}
