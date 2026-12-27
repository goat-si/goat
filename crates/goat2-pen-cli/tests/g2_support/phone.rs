//! Gate G2b phones (Phase 0 blueprint "Gate G2b": phone admission by the node, `pen/internal/daemon/accept.go:109-183`,
//! `clients.go:258-261`): a Rust phone that runs the phone's Noise initiator (`goat2-pen-proto`'s `InitiatorHandshake`, the
//! code `goat2-mobile-transport` re-exports) over a real client socket of the Go relay (`goat2_pen_net::socket::dial`,
//! Go's `relay.Dial`), and the Go reference phone: P1-A's Go initiator built with the `go build -overlay` file of
//! `crates/goat2-pen-node/tests/p2h_support.rs` (its Noise key fixed through `phoneoracle.IdentityFromNoiseKey`, the account
//! phone exchange through `phoneoracle.ExchangeAccountPhoneAdmit`; no file under `pen/` changes), whose framed stdio is
//! bridged onto a relay client socket here. Every child proves it started (its ready line) before a deadline is armed
//! and is killed and reaped on drop.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;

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
pub fn new_phone() -> ([u8; 32], PenIdentity) {
    let k = PenIdentity::generate().unwrap();
    let mut priv_ = [0u8; 32];
    // a fresh random key: the generated identity's sign seed is random bytes the test does not otherwise use
    priv_.copy_from_slice(&k.sign_pub()[..]);
    priv_[0] ^= 0x5a;
    (priv_, PenIdentity::from_phone_noise_key(priv_).unwrap())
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

const OVERLAY: &str = r#"package main

import (
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

func init() {
	if os.Getenv("P2H_PHONE") == "" {
		return
	}
	os.Exit(p2hPhone())
}

func p2hPhone() int {
	var s spec
	if err := json.Unmarshal([]byte(os.Getenv("P2H_CASE")), &s); err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	priv, _ := hex.DecodeString(os.Getenv("P2H_NOISE_PRIV"))
	id, err := phoneoracle.IdentityFromNoiseKey(priv)
	if err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	noisePub, err := ident.DecodeKey(s.NoisePub)
	if err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	mode, _ := session.ParsePQMode(s.PQ)
	session.SetPQMode(mode)
	fmt.Fprintf(os.Stderr, "initiator-ready %s\n", base64.RawURLEncoding.EncodeToString(id.NoisePub))
	conn := newPipeConn(os.Stdin, os.Stdout)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	out := map[string]any{}
	if os.Getenv("P2H_PHONE") == "admit" {
		label := phoneoracle.AdmitLabel(os.Getenv("P2H_LABEL"))
		assertion, err := phoneoracle.AdmitAssertion(os.Getenv("P2H_ASSERTION"))
		var sec *session.Secure
		if err == nil {
			var p *session.Pending
			p, err = session.InitiateHandshake(ctx, conn, session.KindAccount, s.NodeID, noisePub, id, nil, phoneoracle.AccountPhonePayload(label))
			if err == nil {
				sec, err = p.Confirm()
			}
		}
		var rep *phoneoracle.AdmitReply
		if err == nil {
			out["handshakeHash"] = hex.EncodeToString(sec.HandshakeHash)
			rep, err = phoneoracle.ExchangeAccountPhoneAdmit(ctx, sec, assertion, label, phoneoracle.AdmitPlatform(os.Getenv("P2H_PLATFORM")))
			sec.Close(1000)
		}
		if err != nil {
			out["error"] = err.Error()
			out["code"] = relay.CodeOf(err)
		} else {
			out["ok"] = true
			out["requestId"] = rep.RequestID
			out["pairCode"] = rep.Code
			out["machineName"] = rep.MachineName
			out["nodeId"] = rep.NodeID
			out["noisePub"] = rep.NoisePub
			out["expiresAt"] = rep.ExpiresAt
		}
	} else {
		var payload any = s.Payload
		if len(s.RawPayload) > 0 {
			payload = s.RawPayload
		}
		var psk []byte
		if s.PSK != "" {
			psk, _ = hex.DecodeString(s.PSK)
		}
		r := handshake(ctx, conn, s, noisePub, id, psk, payload)
		b, _ := json.Marshal(r)
		json.Unmarshal(b, &out)
	}
	b, _ := json.Marshal(out)
	fmt.Fprintf(os.Stderr, "initiator-result %s\n", b)
	return 0
}
"#;

/// The Go initiator with the P2-H overlay, built once per test binary.
pub fn go_phone_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen");
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("g2b-go");
        std::fs::create_dir_all(&dir).unwrap();
        let lock = std::fs::File::create(dir.join("phone.lock")).unwrap();
        lock.lock().unwrap(); // released when `lock` closes
        let src = dir.join("zz_g2b_phone.go");
        std::fs::write(&src, OVERLAY).unwrap();
        let target = root
            .canonicalize()
            .unwrap()
            .join("conformance-vectors/host/cmd/initiator/zz_g2b_phone.go");
        let overlay = dir.join("phone_overlay.json");
        std::fs::write(
            &overlay,
            serde_json::json!({"Replace": {target.to_str().unwrap(): src.to_str().unwrap()}})
                .to_string(),
        )
        .unwrap();
        let out = dir.join("g2b-go-phone");
        let staging = dir.join(".g2b-go-phone.building");
        let mut build = Command::new("go");
        goat2_engine_api::process::scrub_host_runtime_env(&mut build);
        let ok = build
            .env("GOTOOLCHAIN", "local")
            .current_dir(&root)
            .arg("build")
            .arg(format!("-overlay={}", overlay.display()))
            .arg("-o")
            .arg(&staging)
            .arg("./conformance-vectors/host/cmd/initiator")
            .status()
            .expect("go is required")
            .success();
        assert!(ok, "go build of the Go phone failed");
        std::fs::rename(&staging, &out).unwrap();
        drop(lock);
        out
    })
}

const CLOSE_MARK: u32 = 0xFFFF_FFFF;

/// Kills and reaps the Go phone child on drop.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the Go reference phone in `mode` ("client" or "admit") with Noise key `noise_priv` for `case` (P1-A's case
/// JSON), its stdio bridged to a client socket of `relay` to the case's node: the phone's result JSON.
pub fn go_phone(
    relay: &str,
    mode: &str,
    noise_priv: &[u8; 32],
    case: &Value,
    env: &[(&str, &str)],
    after_confirm: impl FnOnce(),
) -> Value {
    let tmp = tempfile::Builder::new()
        .prefix("g2b-phone-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut cmd = Command::new(go_phone_bin());
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let hex: String = noise_priv.iter().map(|b| format!("{b:02x}")).collect();
    cmd.env_clear()
        .env("HOME", tmp.path())
        .env("P2H_PHONE", mode)
        .env("P2H_NOISE_PRIV", hex)
        .env("P2H_CASE", case.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = Reaped(cmd.spawn().expect("spawn the Go phone"));
    let mut stdin = child.0.stdin.take().unwrap();
    let mut stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    let ready = lines.recv_timeout(WAIT).expect("the Go phone's ready line");
    assert!(ready.starts_with("initiator-ready "), "{ready}");
    let rt = runtime();
    let node_id = case["nodeId"].as_str().unwrap_or_default().to_owned();
    let conn = rt.block_on(async {
        tokio::time::timeout(
            WAIT,
            dial(&NetEnv::system(), relay, &node_id, &DialOptions::default()),
        )
        .await
    });
    let conn = match conn {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => return serde_json::json!({"dial": e.code()}),
        Err(_) => return serde_json::json!({"dial": "timeout"}),
    };
    // relay -> phone
    let down = conn.clone();
    rt.spawn(async move {
        loop {
            match down.recv().await {
                Ok(f) => {
                    let n = u32::try_from(f.len()).unwrap();
                    if stdin
                        .write_all(&n.to_be_bytes())
                        .and_then(|()| stdin.write_all(&f))
                        .and_then(|()| stdin.flush())
                        .is_err()
                    {
                        return;
                    }
                }
                Err(e) => {
                    let _ = stdin.write_all(&CLOSE_MARK.to_be_bytes());
                    let _ = stdin.write_all(&e.code().to_be_bytes());
                    let _ = stdin.flush();
                    return;
                }
            }
        }
    });
    // phone -> relay
    let up = conn.clone();
    let handle = rt.handle().clone();
    // Dropped when the thread ends: everything the phone wrote is on the relay socket.
    let (forwarding, forwarded) = mpsc::channel::<u16>();
    std::thread::spawn(move || {
        loop {
            let mut head = [0u8; 4];
            if stdout.read_exact(&mut head).is_err() {
                return;
            }
            let n = u32::from_be_bytes(head);
            if n == CLOSE_MARK {
                let mut code = [0u8; 2];
                let code = stdout
                    .read_exact(&mut code)
                    .map_or(1006, |()| u16::from_be_bytes(code));
                let _ = forwarding.send(code);
                return;
            }
            let mut body = vec![0u8; n as usize];
            if stdout.read_exact(&mut body).is_err() {
                return;
            }
            if handle.block_on(up.send(&body)).is_err() {
                return;
            }
        }
    });
    loop {
        let line = lines
            .recv_timeout(WAIT)
            .expect("the Go phone's result line");
        if let Some(json) = line.strip_prefix("initiator-result ") {
            // The result comes on stderr and may overtake the phone's last frames on stdout (its key confirmation and
            // its close): the runtime that sends them ends after them, or the node never sees the phone confirmed.
            let result: Value = serde_json::from_str(json).unwrap();
            let close = match forwarded.recv_timeout(WAIT) {
                Ok(code) => Some(code),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
                Err(e) => panic!("the Go phone's last frames were not forwarded: {e}"),
            };
            if result["ok"] == true {
                after_confirm();
            }
            if let Some(code) = close {
                rt.block_on(conn.close(code));
            }
            drop(child);
            rt.shutdown_background();
            return result;
        }
    }
}

/// P1-A's case JSON for a node.
pub fn case(
    node_id: &str,
    noise_pub: &str,
    kind: u8,
    payload: Value,
    psk: Option<[u8; 32]>,
) -> Value {
    let psk: String = psk
        .map(|p| p.iter().map(|b| format!("{b:02x}")).collect())
        .unwrap_or_default();
    serde_json::json!({
        "nodeId": node_id, "noisePub": noise_pub, "kind": kind, "pq": "prefer", "records": 0,
        "psk": psk, "payload": payload,
    })
}
