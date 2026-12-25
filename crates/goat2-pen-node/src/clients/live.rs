//! The client and pairing sessions this lane serves, and their handshakes (`clients.go:18-120,365-470,624-669`).
//!
//! A session is closed by exactly one owner: the first party to claim it ([`ClientLive::close`]) picks the close code
//! and cuts the session (P2-D's [`crate::sessions::Secure::cut`]); the session's serve task then drops the local
//! connection, returns the phone slot, leaves the book and signals [`ClientLive::closed`]. Whoever needs a session gone
//! claims it (or finds it claimed) and waits for that signal with no lock held, so a list drop, a registration's end,
//! a revoke or a temporary web revocation returns only once every session it named is closed.
//!
//! Every registered session also holds a place at the admission gate ([`crate::runtime::Core::admit`]): a view that
//! makes its key a member or a revoked member closes it 4401 synchronously (pairing sessions excepted, as Go's
//! `viewChanged`), and the D7a fail-closed state or the shutdown closes it 4404.
//!
//! A handshake is tracked from admission (before message 2) until its session is registered or refused, or the
//! handshake fails: a registration's end or a list drop closes the unconfirmed ones 4401 and waits for the confirmed
//! ones.
//!
//! Owner: lane P2-H (phones and browsers).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_net::conn::{BoxConn, Link as _};
use goat2_pen_proto::control::answers::TempWebSession;
use goat2_pen_proto::wire::close_code;
use tokio::sync::watch;

use super::activity::{ClientActivity, PhoneClock};
use super::slots::SlotOwner;
use crate::sessions::Secure;

/// What admitted a client session.
#[derive(Debug, Clone)]
pub enum Kind {
    /// A key on the goat2 registration's list.
    Listed,
    /// A service-pair handshake on this live invite instance (`instance` is the registration's handle for it).
    Pairing { invite: String, instance: u64 },
    /// A same-account browser with a verified login assertion (its derived client id).
    Account { client_id: String },
    /// A temporary web session a phone-signed grant admitted.
    TempWeb(Box<TempWebSession>),
}

/// One registered client or pairing session.
pub struct ClientLive {
    number: AtomicU64,
    pub remote: String,
    pub reg: String,
    pub kind: Kind,
    /// The account reset generation it was admitted under (`Clients::account_reset` ends every older account and
    /// temporary web admission).
    pub epoch: u64,
    pub session: Arc<Secure>,
    /// Whether its phone is still there.
    pub activity: ClientActivity,
    claimed: AtomicU16,
    done: watch::Sender<bool>,
}

impl std::fmt::Debug for ClientLive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientLive")
            .field("number", &self.number())
            .field("reg", &self.reg)
            .finish_non_exhaustive()
    }
}

impl ClientLive {
    pub(crate) fn new(
        remote: String,
        reg: String,
        kind: Kind,
        epoch: u64,
        session: Arc<Secure>,
        clock: PhoneClock,
    ) -> Arc<Self> {
        Arc::new(ClientLive {
            activity: ClientActivity::new(clock),
            epoch,
            number: AtomicU64::new(0),
            remote,
            reg,
            kind,
            session,
            claimed: AtomicU16::new(0),
            done: watch::channel(false).0,
        })
    }

    /// Its registration number (0 until registered).
    pub fn number(&self) -> u64 {
        self.number.load(Ordering::SeqCst)
    }

    /// A pairing session.
    pub fn is_pairing(&self) -> bool {
        matches!(self.kind, Kind::Pairing { .. })
    }

    /// Admitted by the account (a same-account browser or a temporary web grant).
    pub fn by_account(&self) -> bool {
        matches!(self.kind, Kind::Account { .. } | Kind::TempWeb(_))
    }

    /// A temporary web session.
    pub fn temp_web(&self) -> Option<&TempWebSession> {
        match &self.kind {
            Kind::TempWeb(s) => Some(s),
            _ => None,
        }
    }

    /// Makes the caller the owner of the close with `code` if nobody is (`claimLocked`).
    pub fn claim(&self, code: u16) -> bool {
        self.claimed
            .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// The code its owner closed it with.
    pub fn claimed(&self) -> Option<u16> {
        match self.claimed.load(Ordering::SeqCst) {
            0 => None,
            c => Some(c),
        }
    }

    /// `closeLive`: closes it with `code` unless another owner already does (then that owner's code stands); true
    /// when this call claimed it. Never blocks.
    pub fn close(&self, code: u16) -> bool {
        let won = self.claim(code);
        if won {
            self.session.cut().cut(code);
        }
        won
    }

    /// Completes once its serve task finished (local connection closed, slot returned, out of the book).
    pub async fn closed(&self) {
        let mut rx = self.done.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }

    pub(crate) fn finish(&self) {
        self.done.send_replace(true);
    }
}

impl SlotOwner for Arc<ClientLive> {
    fn number(&self) -> u64 {
        ClientLive::number(self)
    }
    fn pairing(&self) -> bool {
        self.is_pairing()
    }
    fn closing(&self) -> bool {
        self.claimed().is_some() || self.session.cut().code().is_some()
    }
    fn silence(&self) -> (std::time::Duration, bool) {
        self.activity.silence()
    }
}

/// What a pick of handshakes sees.
pub(crate) struct HandshakeInfo<'a> {
    pub reg: &'a str,
    pub key: &'a str,
    pub pairing: bool,
    /// Admitted by the account (an assertion or a temporary web grant).
    pub account: bool,
}

struct Handshake {
    reg: String,
    key: String,
    pairing: bool,
    account: bool,
    confirmed: bool,
    conn: BoxConn,
    done: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<u64, Arc<ClientLive>>,
    next: u64,
    handshakes: HashMap<u64, Handshake>,
    next_hs: u64,
}

/// The book of sessions and handshakes.
#[derive(Default)]
pub struct LiveBook(Mutex<State>);

impl std::fmt::Debug for LiveBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveBook")
            .field("sessions", &self.len())
            .finish()
    }
}

/// Unconfirmed handshakes to close and every matching handshake to wait for.
pub(crate) type HandshakeWaits = (Vec<BoxConn>, Vec<watch::Receiver<bool>>);

impl LiveBook {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Registered sessions now.
    pub fn len(&self) -> usize {
        self.lock().sessions.len()
    }

    /// Whether no session is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A snapshot of the registered sessions.
    pub fn sessions(&self) -> Vec<Arc<ClientLive>> {
        self.lock().sessions.values().cloned().collect()
    }

    /// `trackLocked`: records an admitted handshake; its id.
    pub(crate) fn track(
        &self,
        reg: &str,
        key: &str,
        pairing: bool,
        account: bool,
        conn: BoxConn,
    ) -> u64 {
        let mut st = self.lock();
        st.next_hs += 1;
        let id = st.next_hs;
        st.handshakes.insert(
            id,
            Handshake {
                reg: reg.to_owned(),
                key: key.to_owned(),
                pairing,
                account,
                confirmed: false,
                conn,
                done: watch::channel(false).0,
            },
        );
        id
    }

    /// `confirmHandshake`.
    pub(crate) fn confirm(&self, id: u64) {
        if let Some(h) = self.lock().handshakes.get_mut(&id) {
            h.confirmed = true;
        }
    }

    /// `leaveHandshake` (a second call does nothing).
    pub(crate) fn leave(&self, id: u64) {
        let h = self.lock().handshakes.remove(&id);
        if let Some(h) = h {
            h.done.send_replace(true);
        }
    }

    /// `handshakesLocked` for the handshakes `pick` chooses.
    pub(crate) fn handshakes(&self, pick: impl Fn(&HandshakeInfo<'_>) -> bool) -> HandshakeWaits {
        let st = self.lock();
        let mut unconfirmed = Vec::new();
        let mut waits = Vec::new();
        let picked = st.handshakes.values().filter(|h| {
            pick(&HandshakeInfo {
                reg: &h.reg,
                key: &h.key,
                pairing: h.pairing,
                account: h.account,
            })
        });
        for h in picked {
            if !h.confirmed {
                unconfirmed.push(h.conn.clone());
            }
            waits.push(h.done.subscribe());
        }
        (unconfirmed, waits)
    }

    /// Registers `l` with the next number (`registerClient`'s publication). The caller then checks it is still
    /// admitted, and [`Self::remove`]s it when not.
    pub(crate) fn insert(&self, l: &Arc<ClientLive>) {
        let mut st = self.lock();
        st.next += 1;
        let n = st.next;
        l.number.store(n, Ordering::SeqCst);
        st.sessions.insert(n, Arc::clone(l));
    }

    pub(crate) fn remove(&self, l: &ClientLive) {
        self.lock().sessions.remove(&l.number());
    }

    /// `selectLocked`: claims (4401) the sessions `pick` chooses; every match, to wait for.
    pub(crate) fn select(&self, pick: impl Fn(&ClientLive) -> bool) -> Vec<Arc<ClientLive>> {
        let matched: Vec<Arc<ClientLive>> = self
            .lock()
            .sessions
            .values()
            .filter(|l| pick(l))
            .cloned()
            .collect();
        for l in &matched {
            l.close(close_code::NOT_ADMITTED);
        }
        matched
    }
}

/// `closeAndWait` for what [`LiveBook::select`] chose.
pub(crate) async fn wait_closed(matched: &[Arc<ClientLive>]) {
    for l in matched {
        l.closed().await;
    }
}

/// `closeHandshakes`: closes unconfirmed handshakes 4401 and waits for every one to finish.
pub(crate) async fn close_handshakes(waits: HandshakeWaits) {
    let (unconfirmed, done) = waits;
    for c in unconfirmed {
        c.close(close_code::NOT_ADMITTED).await;
    }
    for mut d in done {
        let _ = d.wait_for(|v| *v).await;
    }
}
