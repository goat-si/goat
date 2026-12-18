//! Sessions and links held at the admission gate ([`Core::admit`]), so a revoke, the D7a fail-closed state or the
//! shutdown ends them at once, from inside the core's sweep, instead of waiting for a bus event.
//!
//! Four holds, one per lifetime:
//!
//! - an accepted link from the moment it is accepted until its handshake ends ([`gate_link`]): kept by every view, so
//!   only the fail-closed state and the shutdown end it (4404). A link that arrives once the node failed closed or stops
//!   is closed before message 1 is read;
//! - a member's session ([`hold_member`], Go's `register`): kept while the view has the peer as a member (or the
//!   session is deferred), ended 4401 when a view drops it; a dialed one also while this node is a member, as Go's
//!   `l.dial && !selfOK`. The session keeps the hold ([`Secure::attach`]) and releases it when its last handle drops;
//! - an outgoing race ([`gate_dial`]), from before the first dial until the session holds its own place: a node that
//!   failed closed or stops never dials, and a race the gate ends is cancelled before its confirmation;
//! - any other confirmed session keeps its link's hold.
//!
//! The gate calls a close synchronously after releasing its lock. The close cuts the session's local I/O at once
//! ([`Cut`]: every send and receive fails from then on, a desk's included) and closes the link on the runtime the
//! session was made on. A close callback holds the cut and never the session, so nothing keeps a session alive.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/daemon.go:1280-1361` (`viewChanged`, `register`,
//! `unregister`) for sessions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::close_code;

use super::secure::{Cut, Secure};
use crate::runtime::{AdmitError, CloseWhy, Core, Live, LiveKey};

/// The close code a gate's close carries to a session: 4401 when the view no longer admits it, 4404 when the node
/// fails closed or stops (the peer is still a member; this node just went away).
pub fn close_code_of(why: &CloseWhy) -> u16 {
    match why {
        CloseWhy::NotMember => close_code::NOT_ADMITTED,
        CloseWhy::FailClosed(_) | CloseWhy::Shutdown => close_code::OFFLINE,
    }
}

/// The close code for a refused registration.
pub fn refused_code(e: &AdmitError) -> u16 {
    match e {
        AdmitError::NotMember => close_code::NOT_ADMITTED,
        AdmitError::FailClosed(_) | AdmitError::Stopping => close_code::OFFLINE,
    }
}

/// A hold at the gate, released on drop (Go's deferred `unregister`).
pub struct Held {
    core: Arc<Core>,
    key: LiveKey,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held").field("key", &self.key).finish()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.core.release(self.key);
    }
}

fn admit(core: &Arc<Core>, live: Live) -> Result<Held, AdmitError> {
    let key = core.admit(live)?;
    Ok(Held {
        core: Arc::clone(core),
        key,
    })
}

/// Holds an accepted link until its handshake ends.
pub(crate) fn gate_link(core: &Arc<Core>, cut: &Arc<Cut>) -> Result<Held, AdmitError> {
    let cut = Arc::clone(cut);
    let closes = Arc::clone(core.wire_closes());
    admit(
        core,
        Live {
            keep: Box::new(|_| true),
            close: Box::new(move |why| cut.cut_counted(close_code_of(&why), Some(closes.begin()))),
        },
    )
}

fn keeps(
    peer: String,
    me: String,
    dialed: bool,
) -> impl Fn(&goat2_pen_proto::mesh::view::View) -> bool {
    move |v| v.member_by_noise(&peer).is_some() && (!dialed || v.member_by_noise(&me).is_some())
}

/// Holds an outgoing race to the member `peer` (Noise key, base64url): the gate ends it by cancelling `race`. With
/// `need_self` it also ends when this node stops being a member.
pub(crate) fn gate_dial(
    core: &Arc<Core>,
    peer: &str,
    race: &Cancel,
    need_self: bool,
) -> Result<Held, AdmitError> {
    let keep = keeps(peer.to_owned(), core.keys().noise_pub.clone(), need_self);
    let race = race.clone();
    admit(
        core,
        Live {
            keep: Box::new(keep),
            close: Box::new(move |_| race.cancel()),
        },
    )
}

/// Holds a member's session (Go's `register`, `accept.go:197-204`) for as long as the session lives. Refused with
/// [`AdmitError::NotMember`] when the peer stopped being a member between message 1 and the confirmation; the caller
/// then closes it 4401 ([`refused_code`]). `dialed` sessions also end when this node stops being a member. A held
/// session is marked with its member's node id and deferred flag, so a node revocation
/// ([`super::members::MemberBook::kick`]) finds it.
pub fn hold_member(
    core: &Arc<Core>,
    session: &Secure,
    dialed: bool,
    deferred: &Arc<AtomicBool>,
) -> Result<(), AdmitError> {
    let keep = keeps(session.remote_b64(), core.keys().noise_pub.clone(), dialed);
    let flag = Arc::clone(deferred);
    let deferred = Arc::clone(deferred);
    let cut = Arc::clone(session.cut());
    let closes = Arc::clone(core.wire_closes());
    let held = admit(
        core,
        Live {
            keep: Box::new(move |v| deferred.load(Ordering::SeqCst) || keep(v)),
            close: Box::new(move |why| cut.cut_counted(close_code_of(&why), Some(closes.begin()))),
        },
    )?;
    if let Some(m) = core.view().member_by_noise(&session.remote_b64()) {
        session.mark_member(m.node_id.clone(), flag);
    }
    session.attach(held);
    Ok(())
}
