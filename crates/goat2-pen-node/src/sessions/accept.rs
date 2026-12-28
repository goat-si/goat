//! One accepted link, from message 1 to the end of its session (`handleOpen`): the admission gate, the responder
//! handshake with Go's admission order, the session meter, and the dispatch of the confirmed session to TCP (here) or
//! to the desk of the lane that serves its path.
//!
//! The link is held at the gate from the moment it is accepted, so a node that fails closed or stops cuts it even
//! mid-handshake, and a link accepted after that is closed before message 1 is read. A member's session then holds its
//! own place, which a view that drops the peer cuts with 4401: the peer may also have been revoked between message 1
//! and its confirmation, and is then closed 4401 at once (`accept.go:194-200`). Nothing is admitted from a message 1
//! whose payload is not canonical (`respond::canonical`): it closes 4400. A payload carrying a `tempWebGrant` reaches
//! admission only when Go reads its line into the same payload (`respond::go_reading`), and then as canonical, so the
//! clients desk's decision on the grant stands (P2-H decision 6).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/accept.go:33-236`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use goat2_pen_net::conn::{BoxConn, Link, close_code};
use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::noise::KIND_ACCOUNT;
use goat2_pen_proto::responder::route::{Facts, MemberStream, Route, route};
use goat2_pen_proto::responder::{Admit, Message1, ResponderPolicy};

use super::Sessions;
use super::desk::{Desk, DeskPath, Offer, Served, Ticket, default_decision};
use super::live::{gate_link, hold_member, refused_code};
use super::respond::respond;
use super::secure::{Cut, Secure};
use super::tcp::serve_tcp;
use crate::runtime::Core;

/// What an admitted session goes on to.
enum Plan {
    Tcp {
        port: u16,
    },
    Desk {
        path: DeskPath,
        desk: Arc<dyn Desk>,
        ticket: Option<Ticket>,
    },
}

const REFUSE: Admit = Admit::Refuse { code: 0 };

/// The admission decision after message 1, in Go's order (`route` is `handleOpen`'s closure and `Daemon.admit`); a
/// non-canonical payload is never admitted.
fn decide(
    sx: &Sessions,
    core: &Arc<Core>,
    conn: &BoxConn,
    m1: &Message1,
    canonical: bool,
) -> (Admit, Option<Plan>) {
    match decide_route(sx, core, conn, m1, canonical) {
        (Admit::Accept { .. }, _) if !canonical => (
            Admit::Refuse {
                code: close_code::CRYPTO,
            },
            None,
        ),
        d => d,
    }
}

fn decide_route(
    sx: &Sessions,
    core: &Arc<Core>,
    conn: &BoxConn,
    m1: &Message1,
    canonical: bool,
) -> (Admit, Option<Plan>) {
    let view = core.view();
    let key = encode_b64url(m1.remote_static());
    let member = view.member_by_noise(&key);
    let signals = sx.signals();
    let facts = Facts {
        rendezvous: false,
        member: member.is_some(),
        member_revoked: member
            .is_some_and(|m| signals.iter().any(|s| s.member_revoked(&m.node_id))),
        listed_anywhere: m1.kind() == KIND_ACCOUNT
            && signals.iter().any(|s| s.listed_anywhere(&key)),
        joining_out: signals.iter().any(|s| s.joining_out()),
    };
    let route = route(m1.kind(), m1.payload(), facts);
    if let Route::Member(MemberStream::Tcp { port }) = route {
        return (Admit::Accept { psk: None }, Some(Plan::Tcp { port }));
    }
    let Some(path) = DeskPath::of(&route) else {
        return (REFUSE, None);
    };
    let offer = Offer {
        kind: m1.kind(),
        remote: m1.remote_static(),
        payload: m1.payload(),
        route: &route,
        conn,
        canonical,
    };
    match sx.desk(path) {
        Some(desk) => {
            let (admit, ticket) = desk.admit(core, &offer).split();
            let plan =
                matches!(admit, Admit::Accept { .. }).then_some(Plan::Desk { path, desk, ticket });
            (admit, plan)
        }
        None => match default_decision(path, &view, &offer).split() {
            // A default never admits: every path it answers is served by a lane that is not installed.
            (Admit::Accept { .. }, _) => (REFUSE, None),
            (admit, _) => (admit, None),
        },
    }
}

/// Holds a member's session at the gate and marks the peer seen; a refusal closes it (4401 when the view dropped the
/// peer, 4404 when the node failed closed or stops).
async fn hold(
    sx: &Sessions,
    core: &Arc<Core>,
    session: &Arc<Secure>,
    deferred: &Arc<AtomicBool>,
) -> bool {
    match hold_member(core, session, false, deferred) {
        Ok(()) => {
            let relay = session.relay();
            let remote = session.remote_b64();
            sx.offline_memory().forget_peer(&remote);
            core.standby().backoff().clear(&remote);
            core.mark_seen(&remote, true, &relay);
            for s in sx.signals() {
                s.member_session_on(&relay);
            }
            true
        }
        Err(e) => {
            session.close(refused_code(&e)).await;
            false
        }
    }
}

/// Serves one accepted link.
pub(crate) async fn handle_open(sx: Arc<Sessions>, core: Arc<Core>, conn: BoxConn) {
    let cut = Cut::new(conn.clone());
    let (Some(id), Ok(gate)) = (sx.identity(), gate_link(&core, &cut)) else {
        conn.close(close_code::OFFLINE).await;
        return;
    };
    let policy = ResponderPolicy {
        channel: core.channel(),
        node_id: core.keys().node_id.clone(),
        pq: core.settings().pq_mode,
    };
    let mut plan = None;
    let res = respond(&cut, &conn, &policy, &id, |m1, canonical| {
        let (admit, p) = decide(&sx, &core, &conn, m1, canonical);
        plan = p;
        admit
    })
    .await;
    // A failed handshake drops the plan, and with it the desk's ticket (what it reserved).
    let (Ok(session), Some(plan)) = (res, plan) else {
        return;
    };
    let session = Arc::new(session);
    let _meter = sx.meters().track(&core.view(), &session);
    if !(session.kind() == KIND_ACCOUNT && session.payload().stream == "account") {
        // A key this node admits on its own terms: a direct listener gives the handshake token back.
        conn.authenticated();
    }
    let relay = session.relay();
    let deferred = Arc::new(AtomicBool::new(false));
    match plan {
        Plan::Tcp { port } => {
            if !hold(&sx, &core, &session, &deferred).await {
                return;
            }
            drop(gate);
            if session.cut().code().is_some() {
                return;
            }
            serve_tcp(&core, sx.traffic(), session, port, &relay).await;
        }
        Plan::Desk { path, desk, ticket } => {
            if path.member() {
                if !hold(&sx, &core, &session, &deferred).await {
                    return;
                }
                drop(gate);
            } else {
                // The link's place stays with the session, however long a desk keeps it.
                session.attach(gate);
            }
            // Cut since the handshake (a revoke, the fail-closed state): the desk never sees it.
            if session.cut().code().is_some() {
                return;
            }
            let served = Served {
                session,
                ticket,
                relay,
                deferred,
            };
            desk.serve(Arc::clone(&core), served).await;
        }
    }
}
