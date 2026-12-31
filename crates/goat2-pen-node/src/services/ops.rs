//! The ops on a registration (contract "Ops on the registration"): `service.clients`, `service.clients.vouch`,
//! `service.invite` and `service.invite.cancel`, decoded by `goat2_pen_proto::control::holder::parse_op` and
//! applied to the registration under the book's lock, each answer reserved in the holder's order.
//!
//! What belongs to other lanes is kept to its seam: a dropped client's sessions and handshakes (and their push
//! revocation) are lane P2-H's, reached through [`super::clients_port::ClientEvents`] once the new list is visible, and
//! the `clients` answer is written only after they closed (`clientops.go:369-383`); an account deletion in progress is
//! P2-G's (read through the same hook); a service invite's direct candidates are P2-F's
//! ([`super::DirectCandidates`], none without a direct listener).
//!
//! An account deletion refuses a non-empty `service.clients` and `service.invite` (`clientops.go:315,458`). Go reads
//! `isAccountDeleting` once, when the op is parsed; here it is read then (so the refusal comes in Go's order among the
//! parse refusals) and again under the book's lock when the op is decided, together with the book's epoch read before
//! the parse, which both sweeps of the deletion raise (`account.go:2364-2407`). So an op that waited (an invite's
//! direct candidate lookup) while the deletion swept the book is refused with Go's text instead of publishing a list
//! or a pairing PSK the sweeps already cleared ([`super::book::Book::with_no_deletion_since`]).
//!
//! Owner: lane P2-E (services). Ports `handleOp`, `opVouch`, `opClients`, `notClientKeyLocked`, `setClients`,
//! `opInvite` and `opCancel` (`pen/internal/daemon/clientops.go:228-519`).

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_pen_proto::control::holder::{
    BROWSER_SERVICE, CLIENTS_SERVICE, CancelledWas, HolderClient, HolderContext, HolderOp,
    INVITE_BUDGET, ParsedOp, REFUSED_ACCOUNT_DELETING, REFUSED_CLIENT_MEMBER,
    REFUSED_CLIENT_REVOKED, REFUSED_CLIENT_SELF, REFUSED_GEN_NOT_APPLIED, REFUSED_GEN_NOT_RISING,
    REFUSED_INVITE_HELD, REFUSED_INVITE_WINDOW, REFUSED_REPLACED, REFUSED_SIGN_MEMBER,
    REFUSED_SIGN_REVOKED, REFUSED_SIGN_SELF, clients_line, invite_cancelled_line, invite_line,
    invite_window_ok, parse_op, refusal_line, vouched_line,
};
use goat2_pen_proto::mesh::view::View;

use super::book::{Invite, Reg, RegState};
use super::holder::Entry;
use super::lane::Services;
use crate::runtime::Core;

/// The ids of `old`'s clients whose keys `list` no longer names, sorted (`setClients`' `droppedIDs`).
fn dropped_ids(old: &BTreeMap<String, HolderClient>, list: &[HolderClient]) -> Vec<String> {
    let mut ids: Vec<String> = old
        .iter()
        .filter(|(k, c)| !c.id.is_empty() && !list.iter().any(|n| &n.noise_pub == *k))
        .map(|(_, c)| c.id.clone())
        .collect();
    ids.sort();
    ids
}

/// Acts on one op line; the queue entry of its answer (none once the queue failed).
pub(crate) async fn handle(
    svc: &Services,
    core: &Arc<Core>,
    reg: &Arc<Reg>,
    line: &[u8],
) -> Option<Arc<Entry>> {
    let events = svc.client_events();
    let deleting = || events.as_ref().is_some_and(|e| e.account_deleting());
    // Before the op is parsed: a sweep of an account deletion after this refuses the op when it is decided.
    let epoch = svc.book.epoch();
    let ctx = HolderContext {
        goat2: reg.name == CLIENTS_SERVICE,
        browser: reg.name == BROWSER_SERVICE,
        account_deleting: deleting(),
    };
    let ParsedOp { op, extra } = match parse_op(line, ctx) {
        Ok(p) => p,
        Err(refusal) => return reg.queue.push(refusal),
    };
    let name = op.name();
    let refuse = |reason: &str| reg.queue.push(refusal_line(name, &extra, reason));
    match op {
        HolderOp::Vouch { generation } => svc.book.with(reg, |current, rs| {
            if !current || rs.generation == 0 || generation != rs.generation {
                return refuse(REFUSED_GEN_NOT_APPLIED);
            }
            rs.vouched = rs.generation;
            reg.queue.push(vouched_line(generation))
        }),
        HolderOp::Clients {
            generation,
            clients,
        } => {
            // The view is read under the hub's lock, which every publication of a view takes, and held through the
            // swap (Go reads it under d.mu, which the member sweep also holds), so no view admitting one of these keys
            // as a member is published between the check and the swap. Lock order: hub, then the book. An empty list
            // is applied during a deletion too (`clientops.go:315`).
            let applied = {
                let hub = core.hub.lock();
                let view = Arc::clone(&hub.last_view);
                let apply = |current: bool, rs: &mut RegState| {
                    if let Some(reason) = not_client_key(core, &view, &clients) {
                        return Err(Some(reason));
                    }
                    if !current {
                        return Err(Some(REFUSED_REPLACED));
                    }
                    if generation <= rs.generation {
                        return Err(Some(REFUSED_GEN_NOT_RISING));
                    }
                    let e = reg.queue.reserve().ok_or(None)?;
                    // A browser is no push device, so its id never reaches the phones' push revocation.
                    let dropped = if ctx.goat2 {
                        dropped_ids(&rs.clients, &clients)
                    } else {
                        Vec::new()
                    };
                    rs.generation = generation;
                    rs.clients = clients
                        .iter()
                        .map(|c| (c.noise_pub.clone(), c.clone()))
                        .collect::<BTreeMap<_, _>>();
                    rs.clients_by_id = clients.iter().map(|c| (c.id.clone(), c.clone())).collect();
                    Ok((e, dropped))
                };
                let applied = if clients.is_empty() {
                    svc.book.with(reg, apply)
                } else {
                    svc.book
                        .with_no_deletion_since(reg, epoch, deleting, apply)
                        .unwrap_or(Err(Some(REFUSED_ACCOUNT_DELETING)))
                };
                drop(hub);
                applied
            };
            match applied {
                Ok((e, dropped)) => {
                    // The new list is visible: lane P2-H closes what it dropped, and the answer waits for that.
                    if let Some(ev) = &events {
                        ev.clients_changed(&reg.id, &clients, &dropped).await;
                    }
                    e.fill(clients_line(generation));
                    Some(e)
                }
                Err(Some(reason)) => refuse(reason),
                Err(None) => None,
            }
        }
        HolderOp::Invite {
            id,
            psk,
            expires_at_ms,
        } => {
            let direct = match &svc.direct_candidates {
                Some(f) => f(Arc::clone(core)).await,
                None => Vec::new(),
            };
            let now_ns = i128::from(core.now_ms()) * 1_000_000;
            svc.book
                .with_no_deletion_since(reg, epoch, deleting, |current, rs| {
                    if !invite_window_ok(expires_at_ms, now_ns) {
                        return refuse(REFUSED_INVITE_WINDOW);
                    }
                    if !current {
                        return refuse(REFUSED_REPLACED);
                    }
                    if rs.invite.as_ref().is_some_and(|i| i.id == id) {
                        return refuse(REFUSED_INVITE_HELD);
                    }
                    let e = reg.queue.push(invite_line(&id, &direct));
                    if e.is_some() {
                        rs.invite = Some(Invite {
                            instance: svc.book.next_instance(),
                            id,
                            psk,
                            expires_ms: expires_at_ms,
                            budget: INVITE_BUDGET,
                            burned: false,
                        });
                    }
                    e
                })
                .unwrap_or_else(|| refuse(REFUSED_ACCOUNT_DELETING))
        }
        HolderOp::Cancel { id } => {
            let now = core.now_ms();
            svc.book.with(reg, |_, rs| {
                let mut was = CancelledWas::Absent;
                if rs.invite.as_ref().is_some_and(|i| i.id == id)
                    && let Some(i) = rs.invite.take()
                {
                    if i.burned {
                        was = CancelledWas::Burned;
                    } else if now < i.expires_ms {
                        was = CancelledWas::Live;
                    }
                }
                reg.queue.push(invite_cancelled_line(&id, was))
            })
        }
    }
}

/// `notClientKeyLocked`: why a listed key cannot be a client: this node's key, a member's, or a revoked member's.
fn not_client_key(core: &Core, v: &View, list: &[HolderClient]) -> Option<&'static str> {
    let keys = core.keys();
    for c in list {
        if c.noise_pub == keys.noise_pub {
            return Some(REFUSED_CLIENT_SELF);
        }
        if v.member_by_noise(&c.noise_pub).is_some() {
            return Some(REFUSED_CLIENT_MEMBER);
        }
        if v.revoked.values().any(|m| m.noise_pub == c.noise_pub) {
            return Some(REFUSED_CLIENT_REVOKED);
        }
        if !c.sign_pub.is_empty() {
            if c.sign_pub == keys.sign_pub {
                return Some(REFUSED_SIGN_SELF);
            }
            if v.members.contains_key(&c.sign_pub) {
                return Some(REFUSED_SIGN_MEMBER);
            }
            if v.revoked.contains_key(&c.sign_pub) {
                return Some(REFUSED_SIGN_REVOKED);
            }
        }
    }
    None
}
