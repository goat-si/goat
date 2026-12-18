//! An established session: Noise transport records over a relay, tunnel or direct link (Go `session.Secure`), with
//! the plaintext counters the session meter reads (`rekey.go`'s `Usage`).
//!
//! Sends are serialized under one async lock, from the encryption to the link's send, so records leave in nonce order
//! (Go holds `sendMu` across `conn.Send`). A record that fails to decrypt closes the link 4400. The counters count
//! every record's plaintext, the key confirmation included, and stay after the close so the last read is the total.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/session/session.go:208-270` and `rekey.go:32-75`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{BoxConn, Link, LinkError, close_code};
use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::noise::{CipherState, MAX_PLAINTEXT, NoiseSession, SessionPayload};
use tokio::sync::Mutex;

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

/// An established session.
pub struct Secure {
    conn: BoxConn,
    send: Mutex<CipherState>,
    recv: Mutex<CipherState>,
    remote_static: [u8; 32],
    kind: u8,
    payload: SessionPayload,
    handshake_hash: [u8; 32],
    hybrid: bool,
    usage: Arc<Counters>,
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
    /// A session on `conn` with the handshake's ciphers. `out` and `confirmation` are what the key confirmation
    /// already counted: its direction and the plaintext length of each record, as Go's `Send` and `Recv` count them.
    pub(crate) fn new(
        conn: BoxConn,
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
            conn,
            send: Mutex::new(session.send),
            recv: Mutex::new(session.recv),
            remote_static: session.remote_static,
            kind: session.kind,
            payload,
            handshake_hash: session.handshake_hash,
            hybrid: session.hybrid,
            usage,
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
}

impl Link for Secure {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if p.len() > MAX_PLAINTEXT {
                return Err(LinkError::Failed("session: record over 65519 bytes".into()));
            }
            let mut send = self.send.lock().await;
            let ct = send
                .encrypt_record(p)
                .map_err(|e| LinkError::Failed(e.to_string()))?;
            let r = self.conn.send(&ct).await;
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
            let ct = self.conn.recv().await?;
            let pt = recv.decrypt_record(&ct);
            drop(recv);
            match pt {
                Ok(pt) => {
                    self.usage.note(false, pt.len());
                    Ok(pt)
                }
                Err(_) => {
                    self.conn.close(close_code::CRYPTO).await;
                    Err(LinkError::closed(close_code::CRYPTO))
                }
            }
        })
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.conn.close(code)
    }
}
