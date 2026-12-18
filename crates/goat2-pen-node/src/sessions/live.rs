//! Sessions and links held at the admission gate ([`Core::admit`]), so a revoke, the D7a fail-closed state or the
//! shutdown closes them at once, from inside the core's sweep, instead of waiting for a bus event.
//!
//! Three holds, one per lifetime:
//!
//! - a link from the moment it is accepted until its handshake ends ([`gate_link`]): kept by every view, so only the
//!   fail-closed state and the shutdown close it (4404). A link that arrives once the node failed closed or stops is
//!   closed before message 1 is read;
//! - a member's session ([`hold_member`], Go's `register`): kept while the view has the peer as a member (or the
//!   session is deferred), closed 4401 when a view drops it; a dialed one (P2-E's forwards) also while this node is a
//!   member, as Go's `l.dial && !selfOK`;
//! - any other confirmed session keeps its link's hold.
//!
//! The close runs on a spawned task, since the gate calls it synchronously after releasing its lock. Every hold is
//! released when the session ends by itself.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/daemon.go:1280-1361` (`viewChanged`, `register`,
//! `unregister`) for sessions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_pen_net::conn::{BoxConn, Link, close_code};

use super::secure::Secure;
use crate::runtime::{AdmitError, CloseWhy, Core, Live, LiveKey};

/// The close code a gate's close carries to a session: 4401 when the view no longer admits it, 4404 when the node
/// fails closed or stops (the peer is still a member; this node just went away).
pub fn close_code_of(why: &CloseWhy) -> u16 {
    match why {
        CloseWhy::NotMember => close_code::NOT_ADMITTED,
        CloseWhy::FailClosed(_) | CloseWhy::Shutdown => close_code::OFFLINE,
    }
}

fn spawn_close(link: Arc<dyn Link>, code: u16) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move { link.close(code).await });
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

/// Holds an accepted link until its handshake ends.
pub(crate) fn gate_link(core: &Arc<Core>, conn: &BoxConn) -> Result<Held, AdmitError> {
    let link: Arc<dyn Link> = conn.clone();
    let key = core.admit(Live {
        keep: Box::new(|_| true),
        close: Box::new(move |why| spawn_close(link, close_code_of(&why))),
    })?;
    Ok(Held {
        core: Arc::clone(core),
        key,
    })
}

/// Holds a member's session: Go's `register` (`accept.go:197-204`). Refused with [`AdmitError::NotMember`] when the
/// peer stopped being a member between message 1 and the confirmation; the caller then closes 4401. `dialed`
/// sessions are also closed when this node stops being a member.
pub fn hold_member(
    core: &Arc<Core>,
    session: &Arc<Secure>,
    dialed: bool,
    deferred: &Arc<AtomicBool>,
) -> Result<Held, AdmitError> {
    let peer = session.remote_b64();
    let me = core.keys().noise_pub.clone();
    let deferred = Arc::clone(deferred);
    let link: Arc<dyn Link> = session.clone();
    let key = core.admit(Live {
        keep: Box::new(move |v| {
            deferred.load(Ordering::SeqCst)
                || (v.member_by_noise(&peer).is_some()
                    && (!dialed || v.member_by_noise(&me).is_some()))
        }),
        close: Box::new(move |why| spawn_close(link, close_code_of(&why))),
    })?;
    Ok(Held {
        core: Arc::clone(core),
        key,
    })
}
