//! One accepted link, from message 1 to the end of its session (`handleOpen`): the admission gate, the responder
//! handshake with Go's admission order, the session meter, and the dispatch of the confirmed session to TCP (here) or
//! to the desk of the lane that serves its path.
//!
//! The link is held at the gate from the moment it is accepted, so a node that fails closed or stops closes it even
//! mid-handshake, and a link accepted after that is closed before message 1 is read. A member's session then holds its
//! own place, which a view that drops the peer closes with 4401: the peer may also have been revoked between message 1
//! and its confirmation, and is then closed 4401 at once (`accept.go:194-200`).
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
use super::live::{Held, gate_link, hold_member};
use super::respond::respond;
use super::secure::Secure;
use super::tcp::serve_tcp;
use crate::runtime::{AdmitError, Core};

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

/// The admission decision after message 1, in Go's order (`route` is `handleOpen`'s closure and `Daemon.admit`).
fn decide(sx: &Sessions, core: &Arc<Core>, conn: &BoxConn, m1: &Message1) -> (Admit, Option<Plan>) {
    let view = core.view();
    let key = encode_b64url(m1.remote_static());
    let member = view.member_by_noise(&key);
    let signals = sx.signals();
    let facts = Facts {
        rendezvous: false,
        member: member.is_some(),
        member_revoked: match (member, &signals) {
            (Some(m), Some(s)) => s.member_revoked(&m.node_id),
            _ => false,
        },
        listed_anywhere: m1.kind() == KIND_ACCOUNT
            && signals.as_ref().is_some_and(|s| s.listed_anywhere(&key)),
        joining_out: signals.as_ref().is_some_and(|s| s.joining_out()),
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
) -> Option<Held> {
    match hold_member(core, session, false, deferred) {
        Ok(h) => {
            let relay = session.relay();
            core.mark_seen(&session.remote_b64(), true, &relay);
            if let Some(s) = sx.signals() {
                s.member_session_on(&relay);
            }
            Some(h)
        }
        Err(e) => {
            let code = match e {
                AdmitError::NotMember => close_code::NOT_ADMITTED,
                AdmitError::FailClosed(_) | AdmitError::Stopping => close_code::OFFLINE,
            };
            session.close(code).await;
            None
        }
    }
}

/// Serves one accepted link.
pub(crate) async fn handle_open(sx: Arc<Sessions>, core: Arc<Core>, conn: BoxConn) {
    let (Some(id), Ok(gate)) = (sx.identity(), gate_link(&core, &conn)) else {
        conn.close(close_code::OFFLINE).await;
        return;
    };
    let policy = ResponderPolicy {
        channel: core.channel(),
        node_id: core.keys().node_id.clone(),
        pq: core.settings().pq_mode,
    };
    let mut plan = None;
    let res = respond(&conn, &policy, &id, |m1| {
        let (admit, p) = decide(&sx, &core, &conn, m1);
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
            let Some(_held) = hold(&sx, &core, &session, &deferred).await else {
                return;
            };
            drop(gate);
            serve_tcp(&core, sx.traffic(), session, port, &relay).await;
        }
        Plan::Desk { path, desk, ticket } => {
            let mut _held = None;
            let mut _gate = Some(gate);
            if path.member() {
                let Some(h) = hold(&sx, &core, &session, &deferred).await else {
                    return;
                };
                _held = Some(h);
                _gate = None;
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
