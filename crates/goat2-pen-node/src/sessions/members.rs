//! The live member sessions a node revocation closes (`kickLiveSessionsByNodeID`,
//! `pen/internal/daemon/revocation.go:602-629`).
//!
//! Go's `d.sessions` holds every registered session: the member sessions `handleOpen` registers (`accept.go:213`),
//! the `service.dial` streams (`servicedial.go:220`) and the clients. Here every accepted session is noted when the
//! session meter starts tracking it, and every dialed one [`super::Sessions::open_member`] holds; only the ones that hold
//! their place at the gate as a member's ([`super::live::hold_member`] marks them) count, so a client, an account or a
//! push session is never kicked. A deferred session (membership keeps it open until its peer learned its push was
//! taken) is skipped, as Go skips `l.deferred`.
//!
//! Owner: lane P2-D (sessions), added by the P2-2b integration for lane P2-H's `MemberSessions` port.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};

use goat2_pen_net::conn::close_code;

use super::secure::Secure;

/// The sessions a node revocation may close, held weakly (a session's last handle still frees it).
#[derive(Debug, Default)]
pub struct MemberBook(Mutex<Vec<Weak<Secure>>>);

impl MemberBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Weak<Secure>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes `session`; it counts once it is held as a member's session. Sessions already gone are forgotten here.
    pub(crate) fn note(&self, session: &Arc<Secure>) {
        let mut book = self.lock();
        book.retain(|w| w.strong_count() > 0);
        book.push(Arc::downgrade(session));
    }

    /// `kickLiveSessionsByNodeID`: closes with 4401 every live member session of `node_id` that is not deferred and
    /// not already closing, and returns how many it closed. Each close is synchronous ([`super::secure::Cut::cut`]):
    /// once this returns, nothing more is sent or received on them.
    pub fn kick(&self, node_id: &str) -> usize {
        let doomed: Vec<Arc<Secure>> = {
            let mut book = self.lock();
            book.retain(|w| w.strong_count() > 0);
            book.iter()
                .filter_map(Weak::upgrade)
                .filter(|s| {
                    s.cut().code().is_none()
                        && s.member_mark().is_some_and(|m| {
                            m.node_id == node_id && !m.deferred.load(Ordering::SeqCst)
                        })
                })
                .collect()
        };
        for s in &doomed {
            s.cut().cut(close_code::NOT_ADMITTED);
        }
        doomed.len()
    }

    /// Noted sessions still alive.
    pub fn len(&self) -> usize {
        self.lock().iter().filter(|w| w.strong_count() > 0).count()
    }

    /// Whether no noted session is alive.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
