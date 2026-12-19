//! The session meter: every confirmed session's plaintext counters while it runs, and the last 64 closed ones, for
//! `status.sessions` (Go's `meterBook`).
//!
//! A session is labelled when it confirms: its handshake hash as the id, the account of the view (`sub`), and the peer
//! as a member's node id or, for a key that is not a member, its Noise key. The counters are read live, so `status`
//! sees a session's bytes while it runs; its last reading is kept with `closed` once it ends.
//!
//! Every tracked session is also noted in the book of sessions a node revocation may close ([`MemberBook`], Go's
//! `d.sessions` that `kickLiveSessionsByNodeID` walks).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/sessionmeter.go`.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use goat2_pen_proto::control::reply::SessionMeter;
use goat2_pen_proto::mesh::view::View;

use super::members::MemberBook;
use super::secure::{Counters, Secure};
use crate::runtime::ports::SessionSource;

/// Closed sessions kept (`sessionmeter.go:65-67`).
pub const KEPT_CLOSED: usize = 64;

#[derive(Default)]
struct Book {
    next: u64,
    live: BTreeMap<u64, (SessionMeter, Arc<Counters>)>,
    done: VecDeque<SessionMeter>,
}

/// Every session's meter.
#[derive(Default)]
pub struct MeterBook {
    book: Mutex<Book>,
    members: MemberBook,
}

impl std::fmt::Debug for MeterBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeterBook").finish_non_exhaustive()
    }
}

/// A tracked session; dropping it flushes the meter (Go's deferred `flushSession`).
pub struct Tracked {
    book: Arc<MeterBook>,
    key: u64,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.book.flush(self.key);
    }
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

fn fill(label: &mut SessionMeter, c: &Counters) {
    let u = c.snapshot();
    label.tx_bytes = u.tx_bytes;
    label.rx_bytes = u.rx_bytes;
    label.tx_packets = u.tx_packets;
    label.rx_packets = u.rx_packets;
}

impl MeterBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The sessions a node revocation may close (accepted ones are noted by [`Self::track`]).
    pub fn members(&self) -> &MemberBook {
        &self.members
    }

    /// Starts metering `session`, labelled from `view` (`trackSession`), and notes it in [`Self::members`].
    pub fn track(self: &Arc<Self>, view: &View, session: &Arc<Secure>) -> Tracked {
        self.members.note(session);
        let remote = session.remote_b64();
        let label = SessionMeter {
            account_id: view
                .account
                .as_ref()
                .map(|a| a.sub.clone())
                .unwrap_or_default(),
            peer_id: view
                .member_by_noise(&remote)
                .map_or(remote, |m| m.node_id.clone()),
            session_id: hex(session.handshake_hash()),
            ..SessionMeter::default()
        };
        let mut b = self.lock();
        b.next += 1;
        let key = b.next;
        b.live.insert(key, (label, session.counters()));
        Tracked {
            book: Arc::clone(self),
            key,
        }
    }

    fn flush(&self, key: u64) {
        let mut b = self.lock();
        let Some((mut label, counters)) = b.live.remove(&key) else {
            return;
        };
        fill(&mut label, &counters);
        label.closed = true;
        b.done.push_back(label);
        while b.done.len() > KEPT_CLOSED {
            b.done.pop_front();
        }
    }

    /// The live sessions (in the order they confirmed) and then the closed ones (`sessionMeters`).
    pub fn meters(&self) -> Vec<SessionMeter> {
        let b = self.lock();
        let mut out = Vec::with_capacity(b.live.len() + b.done.len());
        for (label, counters) in b.live.values() {
            let mut l = label.clone();
            fill(&mut l, counters);
            out.push(l);
        }
        out.extend(b.done.iter().cloned());
        out
    }
}

impl SessionSource for MeterBook {
    fn meters(&self) -> Vec<SessionMeter> {
        MeterBook::meters(self)
    }
}
