//! An established session: Noise transport records over a relay, tunnel or direct link (Go `session.Secure`), with
//! the plaintext counters the session meter reads (`rekey.go`'s `Usage`), and the [`Cut`] the admission gate
//! closes it with.
//!
//! Sends are serialized under one async lock, from the encryption to the link's send, so records leave in nonce order
//! (Go holds `sendMu` across `conn.Send`); a send abandoned after its record took a nonce poisons the session (the
//! peer could never decrypt the next record), closing it 4400. A record that fails to decrypt closes the link 4400. The
//! counters count every record's plaintext, the key confirmation included, and stay after the close.
//!
//! A [`Cut`] ends the session's local I/O synchronously: once cut, every send and receive, including one already
//! waiting, fails with the cut's code at once, and the wire close follows on the runtime the session was made on. The
//! gate's close callbacks hold only the cut and the link, never the session, so a session holding its own place at the
//! gate ([`Secure::attach`]) is freed (and its place released) when its last handle drops; a session dropped without
//! a close closes its link 1000.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/session/session.go:208-270` and `rekey.go:32-75`.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Link, LinkError, close_code};
use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::noise::{CipherState, MAX_PLAINTEXT, NoiseSession, SessionPayload};
use tokio::runtime::Handle;
use tokio::sync::Mutex;

use super::live::Held;

/// One session's record counts; bytes are plaintext lengths (Go `session.Usage`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub rx_packets: u64,
}

/// The live counters behind [`Usage`].
#[derive(Debug, Default)]
pub struct Counters {
    tx_bytes: AtomicU64,
    rx_bytes: AtomicU64,
    tx_packets: AtomicU64,
    rx_packets: AtomicU64,
}

impl Counters {
    fn note(&self, out: bool, n: usize) {
        let n = n as u64;
        if out {
            self.tx_bytes.fetch_add(n, Ordering::Relaxed);
            self.tx_packets.fetch_add(1, Ordering::Relaxed);
        } else {
            self.rx_bytes.fetch_add(n, Ordering::Relaxed);
            self.rx_packets.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The counts so far (`SnapshotUsage`).
    pub fn snapshot(&self) -> Usage {
        Usage {
            tx_bytes: self.tx_bytes.load(Ordering::Relaxed),
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            tx_packets: self.tx_packets.load(Ordering::Relaxed),
            rx_packets: self.rx_packets.load(Ordering::Relaxed),
        }
    }
}

/// The end of a link's local I/O, shared by its handshake, its session and the gate's close callbacks.
pub struct Cut {
    code: AtomicU16,
    cancel: Cancel,
    conn: BoxConn,
    rt: Option<Handle>,
    /// The link's one close, run by a task of its own: every closer of the session awaits the same write, so a close
    /// that lost the race still returns only once the frame is out, and a closer that gives up waiting (a cancelled
    /// splice) never cuts the frame short (`crate::runtime::closes`).
    closed: std::sync::OnceLock<
        futures_util::future::Shared<futures_util::future::BoxFuture<'static, ()>>,
    >,
}

impl std::fmt::Debug for Cut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cut")
            .field("code", &self.code())
            .finish_non_exhaustive()
    }
}

impl Cut {
    /// A cut for `conn`, closing it on the current runtime.
    pub(crate) fn new(conn: BoxConn) -> Arc<Self> {
        Arc::new(Self {
            code: AtomicU16::new(0),
            cancel: Cancel::new(),
            conn,
            rt: Handle::try_current().ok(),
            closed: std::sync::OnceLock::new(),
        })
    }

    /// Ends local I/O with `code` now (the first code wins); true for the first cut.
    pub fn cut_local(&self, code: u16) -> bool {
        let first = self
            .code
            .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        self.cancel.cancel();
        first
    }

    /// Ends local I/O with `code` now and closes the link on the session's runtime.
    pub fn cut(&self, code: u16) {
        self.cut_counted(code, None);
    }

    /// [`Self::cut`] that holds `guard` until the close frame is written (the admission gate's closes, so a halt of the
    /// uplinks that follows the same view change waits for them; `crate::runtime::closes`).
    pub fn cut_counted(&self, code: u16, guard: Option<crate::runtime::closes::WireCloseGuard>) {
        if self.cut_local(code)
            && let Some(rt) = &self.rt
        {
            let close = self.close_future(code);
            rt.spawn(async move {
                close.await;
                drop(guard);
            });
        }
    }

    /// The link's close with `code` (the first closer's code is the one sent), shared by every closer.
    fn close_future(&self, code: u16) -> impl std::future::Future<Output = ()> + Send + 'static {
        use futures_util::FutureExt as _;
        self.closed
            .get_or_init(|| {
                let conn = self.conn.clone();
                let close = async move { conn.close(code).await };
                let f: futures_util::future::BoxFuture<'static, ()> =
                    match self.rt.clone().or_else(|| Handle::try_current().ok()) {
                        Some(rt) => {
                            let task = rt.spawn(close);
                            Box::pin(async move {
                                let _ = task.await;
                            })
                        }
                        None => Box::pin(close),
                    };
                f.shared()
            })
            .clone()
    }

    /// Closes the link (once); returns when the close is done, whoever started it.
    pub(crate) async fn close_conn(&self, code: u16) {
        self.close_future(code).await;
    }

    /// The code it was cut with.
    pub fn code(&self) -> Option<u16> {
        match self.code.load(Ordering::SeqCst) {
            0 => None,
            c => Some(c),
        }
    }

    /// Completes once it is cut.
    pub async fn cut_done(&self) {
        self.cancel.cancelled().await;
    }

    fn err(&self) -> Option<LinkError> {
        self.code().map(LinkError::closed)
    }
}

/// Poisons the session when a send is dropped after its record took a nonce and before the link took the record.
struct SendGuard<'a>(Option<&'a Cut>);

impl Drop for SendGuard<'_> {
    fn drop(&mut self) {
        if let Some(cut) = self.0 {
            cut.cut(close_code::CRYPTO);
        }
    }
}

/// An established session.
pub struct Secure {
    conn: BoxConn,
    cut: Arc<Cut>,
    send: Mutex<CipherState>,
    recv: Mutex<CipherState>,
    remote_static: [u8; 32],
    kind: u8,
    payload: SessionPayload,
    handshake_hash: [u8; 32],
    hybrid: bool,
    usage: Arc<Counters>,
    held: StdMutex<Option<Held>>,
    /// Set once the session holds its place at the gate as a member's ([`super::live::hold_member`]).
    member: OnceLock<MemberMark>,
}

/// A member session's peer and its deferred flag, as `kickLiveSessionsByNodeID` reads them
/// (`pen/internal/daemon/revocation.go:602-629`: `l.deferred`, `v.MemberByNoise(l.remote).NodeID`).
#[derive(Debug)]
pub(crate) struct MemberMark {
    /// The member's node id when it was held (a Noise key names one member for good).
    pub node_id: String,
    /// Go's `live.deferred`: membership keeps the session open until its peer learned its push was taken.
    pub deferred: Arc<AtomicBool>,
}

impl std::fmt::Debug for Secure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secure")
            .field("kind", &self.kind)
            .field("stream", &self.payload.stream)
            .field("hybrid", &self.hybrid)
            .finish_non_exhaustive()
    }
}

impl Secure {
    /// A session on `cut`'s link with the handshake's ciphers. `out` and `confirmation` are what the key confirmation
    /// already counted: its direction and the plaintext length of each record, as Go's `Send` and `Recv` count them.
    pub(crate) fn new(
        cut: Arc<Cut>,
        session: NoiseSession,
        payload: SessionPayload,
        out: bool,
        confirmation: &[usize],
    ) -> Self {
        let usage = Arc::new(Counters::default());
        for n in confirmation {
            usage.note(out, *n);
        }
        Self {
            conn: cut.conn.clone(),
            cut,
            send: Mutex::new(session.send),
            recv: Mutex::new(session.recv),
            remote_static: session.remote_static,
            kind: session.kind,
            payload,
            handshake_hash: session.handshake_hash,
            hybrid: session.hybrid,
            usage,
            held: StdMutex::new(None),
            member: OnceLock::new(),
        }
    }

    /// The peer's Noise static key.
    pub fn remote_static(&self) -> &[u8; 32] {
        &self.remote_static
    }

    /// The peer's Noise static key, base64url (the view's spelling).
    pub fn remote_b64(&self) -> String {
        encode_b64url(&self.remote_static)
    }

    /// The session kind (0x01, 0x03, 0x04).
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// Message 1's payload (both ends know it: the initiator wrote it).
    pub fn payload(&self) -> &SessionPayload {
        &self.payload
    }

    /// The Noise handshake hash after message 2, the same at both ends.
    pub fn handshake_hash(&self) -> &[u8; 32] {
        &self.handshake_hash
    }

    /// Whether the records run on the hybrid X25519 + ML-KEM-768 keys.
    pub fn hybrid(&self) -> bool {
        self.hybrid
    }

    /// The link under the session.
    pub fn conn(&self) -> &BoxConn {
        &self.conn
    }

    /// The session's cut (the gate's close callbacks hold it).
    pub fn cut(&self) -> &Arc<Cut> {
        &self.cut
    }

    /// The path label: the relay URL, `direct`, or "" for a link with none (Go `relayOf`).
    pub fn relay(&self) -> String {
        self.conn.relay().unwrap_or_default()
    }

    /// The record counts so far.
    pub fn usage(&self) -> Usage {
        self.usage.snapshot()
    }

    /// The live counters (the session meter keeps them past the session).
    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.usage)
    }

    /// Keeps `held` (its place at the gate) for as long as the session lives.
    pub(crate) fn attach(&self, held: Held) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = Some(held);
    }

    /// Marks the session as member `node_id`'s, held at the gate (only the first mark counts).
    pub(crate) fn mark_member(&self, node_id: String, deferred: Arc<AtomicBool>) {
        let _ = self.member.set(MemberMark { node_id, deferred });
    }

    /// The member mark, once held as a member's session.
    pub(crate) fn member_mark(&self) -> Option<&MemberMark> {
        self.member.get()
    }
}

impl Drop for Secure {
    fn drop(&mut self) {
        self.cut.cut(close_code::NORMAL);
    }
}

impl Link for Secure {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if p.len() > MAX_PLAINTEXT {
                return Err(LinkError::Failed("session: record over 65519 bytes".into()));
            }
            if let Some(e) = self.cut.err() {
                return Err(e);
            }
            let mut send = self.send.lock().await;
            if let Some(e) = self.cut.err() {
                return Err(e);
            }
            let ct = send
                .encrypt_record(p)
                .map_err(|e| LinkError::Failed(e.to_string()))?;
            let mut guard = SendGuard(Some(&self.cut));
            // The cut wins over a send that could still complete: once cut, nothing more leaves this side.
            let r = tokio::select! {
                biased;
                () = self.cut.cut_done() => Err(self.cut.err().unwrap_or(LinkError::LocalClosed)),
                r = self.conn.send(&ct) => r.map_err(|e| self.cut.err().unwrap_or(e)),
            };
            guard.0 = None;
            drop(send);
            if r.is_ok() {
                self.usage.note(true, p.len());
            }
            r
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async move {
            // Held across the link's receive, so two readers never decrypt out of order; the receive is cancel safe
            // and nothing awaits between it and the decryption.
            let mut recv = self.recv.lock().await;
            let ct = tokio::select! {
                biased;
                () = self.cut.cut_done() => {
                    return Err(self.cut.err().unwrap_or(LinkError::LocalClosed));
                }
                r = self.conn.recv() => r.map_err(|e| self.cut.err().unwrap_or(e))?,
            };
            if let Some(e) = self.cut.err() {
                return Err(e);
            }
            let pt = recv.decrypt_record(&ct);
            drop(recv);
            match pt {
                Ok(pt) => {
                    self.usage.note(false, pt.len());
                    Ok(pt)
                }
                Err(_) => {
                    // A cut that won first (a revoke racing this record) keeps its code.
                    let code = if self.cut.cut_local(close_code::CRYPTO) {
                        close_code::CRYPTO
                    } else {
                        self.cut.code().unwrap_or(close_code::CRYPTO)
                    };
                    self.cut.close_conn(code).await;
                    Err(LinkError::closed(code))
                }
            }
        })
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // The first cut's code is the one the link closes with.
            let code = if self.cut.cut_local(code) {
                code
            } else {
                self.cut.code().unwrap_or(code)
            };
            self.cut.close_conn(code).await;
        })
    }
}
