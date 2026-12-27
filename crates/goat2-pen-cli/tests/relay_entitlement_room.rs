//! The issuer-to-relay seam through the command line: `relay serve --entitlement-room` takes the uplink of an entitlement signed
//! for that room and refuses one the same issuer signed for another. Ports Go's `TestRelayServeIssuerRoomIsolation`
//! (`pen/internal/cli/relaycmd_test.go`), which goat2-host's seam tests ran.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};

const ROOM_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const ROOM_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const ISSUER: [u8; 32] = [7; 32];
/// How long the relay may take to listen, and to answer one request.
const WAIT: Duration = Duration::from_secs(45);

struct Relay {
    child: Child,
    addr: String,
}

impl Relay {
    /// `goat2-pen-rust relay serve` that trusts the issuer's key `k` and requires an entitlement, with `more` flags.
    fn start(more: &[&str]) -> Relay {
        let key = PenIdentity::from_seeds(ISSUER, [8; 32]).unwrap();
        let key = format!("k={}", encode_b64url(key.sign_pub()));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-pen-rust"));
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let child = cmd
            .args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
            .args(["--require-entitlement", "--entitlement-key", &key])
            .args(more)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // owned (and reaped on drop) before anything below can panic
        let mut relay = Relay {
            child,
            addr: String::new(),
        };
        let stdout = relay.child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(WAIT).expect("the relay listens in time");
        relay.addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        relay
    }

    /// The status of `node`'s uplink upgrade with an entitlement for `room` (None: without one).
    fn uplink(&self, node: &str, room: Option<&str>) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let bearer = room.map_or_else(String::new, |room| {
            let claims = Entitlement {
                account_id: "account".into(),
                node_id: node.into(),
                room: room.into(),
                relay_allowed: true,
                expires_at: now.as_secs() as i64 + 3600,
                ..Entitlement::default()
            };
            let token = sign_entitlement(&ISSUER, "k", &claims).unwrap();
            format!("Authorization: Bearer {token}\r\n")
        });
        let mut socket = TcpStream::connect(&self.addr).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let request = format!(
            "GET /v1/node/{node} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{bearer}\r\n",
            self.addr
        );
        socket.write_all(request.as_bytes()).unwrap();
        let mut status = [0u8; "HTTP/1.1 101".len()];
        socket.read_exact(&mut status).unwrap();
        String::from_utf8_lossy(&status[9..]).into_owned()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_configured_entitlement_room_is_compared_to_the_signed_room() {
    let node = PenIdentity::generate().unwrap().node_id();
    let relay = Relay::start(&["--entitlement-room", ROOM_A]);
    for (room, want) in [
        (Some(ROOM_A), "101"),
        (Some(ROOM_B), "403"),
        (Some(""), "403"),
        (None, "403"),
    ] {
        assert_eq!(relay.uplink(&node, room), want, "room {room:?}");
    }
    // without --entitlement-room the relay serves every room its issuer signs for
    let relay = Relay::start(&[]);
    for (room, want) in [(Some(ROOM_A), "101"), (Some(ROOM_B), "101"), (None, "403")] {
        assert_eq!(relay.uplink(&node, room), want, "any room, {room:?}");
    }
}
