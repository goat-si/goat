//! A phone that runs the Noise initiator over a live relay client socket.

//! Gate G2b phones (Phase 0 blueprint "Gate G2b": phone admission by the node, `pen/internal/daemon/accept.go:109-183`,
//! `clients.go:258-261`): a Rust phone that runs the phone's Noise initiator (`goat2-pen-proto`'s `InitiatorHandshake`, the
//! code `goat2-mobile-transport` re-exports) over a real client socket of the Go relay (`goat2_pen_net::socket::dial`,
//! Go's `relay.Dial`), and the Go reference phone: P1-A's Go initiator built with the `go build -overlay` file of
//! `crates/goat2-pen-node/tests/p2h_support.rs` (its Noise key fixed through `phoneoracle.IdentityFromNoiseKey`, the account
//! phone exchange through `phoneoracle.ExchangeAccountPhoneAdmit`; no file under `pen/` changes), whose framed stdio is
//! bridged onto a relay client socket here. Every child proves it started (its ready line) before a deadline is armed
//! and is killed and reaped on drop.

use goat2_pen_net::conn::{BoxConn, Link as _};
use goat2_pen_net::socket::{DialOptions, NetEnv, dial};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{CipherState, InitiatorHandshake, NoiseError, PqMode, SessionPayload};
use goat2_pen_proto::stream::StreamRecord;
use goat2_pen_proto::wire::ChannelTag;
use serde_json::Value;

use super::WAIT;

/// How the node refused a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Closed with this code (0: no close in time).
    Code(u16),
    /// An explained refusal in message 2.
    Explained(String),
    /// Message 2 did not verify (a wrong PSK).
    BadMessage2,
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// A phone's key pair from a fresh Noise key (the phone identity rule, Go `phoneoracle.IdentityFromNoiseKey`).
pub fn new_phone() -> PenIdentity {
    let k = PenIdentity::generate().unwrap();
    let mut priv_ = [0u8; 32];
    // a fresh random key: the generated identity's sign seed is random bytes the test does not otherwise use
    priv_.copy_from_slice(&k.sign_pub()[..]);
    priv_[0] ^= 0x5a;
    PenIdentity::from_phone_noise_key(priv_).unwrap()
}

/// One phone session over the relay.
pub struct RustPhone {
    rt: tokio::runtime::Runtime,
    conn: BoxConn,
    send: CipherState,
    recv: CipherState,
    pub handshake_hash: [u8; 32],
}

impl RustPhone {
    /// Dials `node_id` through `relay` and runs the handshake of `kind` with `payload`.
    pub fn open(
        relay: &str,
        node_id: &str,
        node_noise: [u8; 32],
        phone: &PenIdentity,
        kind: u8,
        payload: &Value,
        psk: Option<[u8; 32]>,
    ) -> Result<RustPhone, Refused> {
        let rt = runtime();
        let payload: SessionPayload = serde_json::from_value(payload.clone()).unwrap();
        let (conn, s) = rt.block_on(async {
            let conn = tokio::time::timeout(
                WAIT,
                dial(&NetEnv::system(), relay, node_id, &DialOptions::default()),
            )
            .await
            .map_err(|_| Refused::Code(0))?
            .map_err(|e| Refused::Code(e.code()))?;
            let (hs, m1) = InitiatorHandshake::start(
                ChannelTag::Release,
                kind,
                node_id,
                node_noise,
                phone,
                psk,
                &payload,
                PqMode::Prefer,
                true,
            )
            .unwrap();
            conn.send(&m1).await.map_err(|e| Refused::Code(e.code()))?;
            let m2 = tokio::time::timeout(WAIT, conn.recv())
                .await
                .map_err(|_| Refused::Code(0))?
                .map_err(|e| Refused::Code(e.code()))?;
            let pending = match hs.read_message2(&m2) {
                Ok(p) => p,
                Err(NoiseError::ExplainedRefusal { reason }) => {
                    return Err(Refused::Explained(reason));
                }
                Err(_) => return Err(Refused::BadMessage2),
            };
            let (records, s) = pending.confirm().unwrap();
            for r in records {
                conn.send(&r).await.map_err(|e| Refused::Code(e.code()))?;
            }
            Ok((conn, s))
        })?;
        Ok(RustPhone {
            rt,
            conn,
            send: s.send,
            recv: s.recv,
            handshake_hash: s.handshake_hash,
        })
    }

    /// One Pen stream DATA record.
    pub fn send_data(&mut self, p: &[u8]) -> Result<(), u16> {
        let ct = self
            .send
            .encrypt_record(&StreamRecord::Data(p.to_vec()).encode().unwrap())
            .unwrap();
        self.rt.block_on(self.conn.send(&ct)).map_err(|e| e.code())
    }

    /// One raw record (bounded by [`WAIT`]); the close code when the session ended (0: nothing in time).
    pub fn recv_raw(&mut self) -> Result<Vec<u8>, u16> {
        let ct = self
            .rt
            .block_on(async { tokio::time::timeout(WAIT, self.conn.recv()).await })
            .map_err(|_| 0u16)?
            .map_err(|e| e.code())?;
        self.recv.decrypt_record(&ct).map_err(|_| 0u16)
    }

    /// The next stream bytes (CREDIT records skipped, FIN as no bytes).
    pub fn recv_data(&mut self) -> Result<Vec<u8>, u16> {
        loop {
            match StreamRecord::decode(&self.recv_raw()?) {
                Ok(StreamRecord::Data(d)) => return Ok(d),
                Ok(StreamRecord::Fin) => return Ok(Vec::new()),
                Ok(StreamRecord::Credit(_)) => {}
                Err(_) => return Err(0),
            }
        }
    }

    /// Writes `p` and reads the same number of bytes back (the program echoes).
    pub fn echo(&mut self, p: &[u8]) -> Result<Vec<u8>, u16> {
        self.send_data(p)?;
        let mut got = Vec::new();
        while got.len() < p.len() {
            let d = self.recv_data()?;
            if d.is_empty() {
                break;
            }
            got.extend(d);
        }
        Ok(got)
    }

    /// The code the node closes the session with (records before it are skipped; 0: no close in time).
    pub fn closed(&mut self) -> u16 {
        loop {
            match self.recv_raw() {
                Ok(_) => {}
                Err(code) => return code,
            }
        }
    }

    /// Closes the session with `code`.
    pub fn close(&mut self, code: u16) {
        self.rt.block_on(self.conn.close(code));
    }
}
