//! The Pen 2 node's control socket: owner-only, one JSON request line, answer lines
//! (pen/internal/daemon/control.go; CONTRACT "Registration", "Traffic counters").
//!
//! New in GOAT 2 (v1 GOAT registered no service: docs/internals/pen.md:131-132 @ 916b5ccc1b2). The
//! register flow follows v1 Pen's own holder, `pen service register` (pen/internal/cli/svcregister.go),
//! and the report outcomes follow its reporter (pen/internal/cli/traffic.go).

use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::home::{NodeError, PenNode};
use super::impl_select::{
    IMPL_CHECK_LINE, IMPL_MISMATCH_GO, PenImpl, impl_selection, marked_rust, refused_unverified,
};
use super::key::{ServiceKey, valid_service_name};

/// A control answer line is small; a longer one is a broken node.
const ANSWER_CAP: u64 = 64 * 1024;
/// CONTRACT "Traffic counters": connecting, writing and the answer within 1 s.
const REPORT_DEADLINE: Duration = Duration::from_secs(1);
/// Connecting and the register answer (Pen's own control calls use 2 s to connect, control.go dialTimeout).
const REGISTER_DEADLINE: Duration = Duration::from_secs(5);
/// How long the implementation check may take on a Rust-selected connection (Pen's own control dial uses 2 s).
pub const IMPL_CHECK_DEADLINE: Duration = Duration::from_secs(2);
/// A Rust daemon's compact status is under 4 KiB; a line longer than this cannot be one.
const IMPL_CHECK_CAP: usize = 64 * 1024;

/// Errors never carry the node's raw answer: a line that echoed a request could hold the key.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error(transparent)]
    Node(#[from] NodeError),
    #[error("no Pen 2 node answers at {0} (start it with its up command)")]
    NoNode(String),
    #[error("the Pen 2 control socket is not supported on this OS yet")]
    Unsupported,
    #[error("the node refused: {0}")]
    Refused(String),
    #[error("the node answered something unexpected: {0}")]
    Unexpected(&'static str),
    #[error("the node did not answer in time")]
    Timeout,
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    #[error("control socket: {0}")]
    Io(#[from] std::io::Error),
    /// `GOAT_PEN_IMPL=rust` and the daemon that answered the check is not Rust (Go answers `status` without `impl`
    /// and closes). Nothing but the check line was sent.
    #[error("{IMPL_MISMATCH_GO}")]
    ImplMismatch,
    /// `GOAT_PEN_IMPL=rust` and the check got no answer in time. Nothing but the check line was sent.
    #[error("pen impl rust requested: the daemon did not answer the implementation check in time")]
    ImplUnverified,
    /// A Rust daemon refused a side effect asked for on a connection that did not pass its check (`impl_unverified`),
    /// or marked a reply that a default-path host must not act on. It ran nothing.
    #[error(
        "the Pen 2 node is goat2-pen-rust and refuses a client that did not pass its implementation check"
    )]
    ImplRefused,
}

/// What a daemon's `status` said: a Rust daemon's compact answer to the check, or a probe's reading of any node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeStatus {
    pub version: Option<String>,
    pub pid: Option<u32>,
    pub features: Option<Vec<String>>,
}

/// The implementation check, on the connection that will carry the real request: writes
/// [IMPL_CHECK_LINE](super::IMPL_CHECK_LINE), reads one line within `deadline` and passes only a JSON object with
/// `"impl":"rust"`. A Go daemon (no `impl`, or any other value), a line over 64 KiB and bytes after the line's LF are
/// [ControlError::ImplMismatch]; no answer in time is [ControlError::ImplUnverified]. The cap counts the LF and is
/// checked before anything is parsed; bytes already queued behind the line (read with it, or waiting on the socket the
/// moment it ends) are a mismatch, so the connection carries nothing but the request the Rust daemon waits for.
pub async fn check_impl<S>(stream: &mut S, deadline: Duration) -> Result<NodeStatus, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncReadExt as _;
    let check = async {
        stream.write_all(IMPL_CHECK_LINE).await?;
        let mut line = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            // the cap counts the LF (Go's control line limit): a line that filled it without one is refused before
            // anything more is read
            if line.len() >= IMPL_CHECK_CAP {
                return Err(ControlError::ImplMismatch);
            }
            let room = (IMPL_CHECK_CAP - line.len()).min(buf.len());
            let n = stream.read(&mut buf[..room]).await?;
            if n == 0 {
                return Err(if line.is_empty() {
                    ControlError::Unexpected("closed before answering the implementation check")
                } else {
                    ControlError::ImplMismatch
                });
            }
            line.extend_from_slice(&buf[..n]);
            if let Some(lf) = line.iter().position(|&c| c == b'\n') {
                // a Rust daemon answers the check and then waits for the request: anything more is not one
                if lf + 1 != line.len() || bytes_waiting(stream).await? {
                    return Err(ControlError::ImplMismatch);
                }
                line.truncate(lf);
                return parse_rust_status(&line);
            }
        }
    };
    tokio::time::timeout(deadline, check)
        .await
        .map_err(|_| ControlError::ImplUnverified)?
}

/// True when the stream has bytes (or its end) ready right now; polls once and never waits.
async fn bytes_waiting<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<bool> {
    let mut one = [0u8; 1];
    std::future::poll_fn(|cx| {
        let mut buf = tokio::io::ReadBuf::new(&mut one);
        match std::pin::Pin::new(&mut *stream).poll_read(cx, &mut buf) {
            std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(Ok(true)),
            std::task::Poll::Ready(Err(e)) => std::task::Poll::Ready(Err(e)),
            std::task::Poll::Pending => std::task::Poll::Ready(Ok(false)),
        }
    })
    .await
}

fn parse_rust_status(line: &[u8]) -> Result<NodeStatus, ControlError> {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_slice::<serde_json::Value>(line) else {
        return Err(ControlError::ImplMismatch);
    };
    if o.get("impl").and_then(|v| v.as_str()) != Some(PenImpl::Rust.as_str()) {
        return Err(ControlError::ImplMismatch);
    }
    Ok(NodeStatus {
        version: o
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        pid: o
            .get("pid")
            .and_then(|p| p.as_u64())
            .and_then(|p| u32::try_from(p).ok()),
        features: o
            .get("features")
            .and_then(|f| serde_json::from_value::<Vec<String>>(f.clone()).ok()),
    })
}

/// Connects to the node's control socket for this process's selection ([super::impl_selection]). With the default
/// (Go) the socket is returned as it was before the switch existed, and the caller's request goes out alone. With
/// `GOAT_PEN_IMPL=rust` the returned connection already passed [check_impl], so a Go daemon has received nothing but
/// the check line and never sees the caller's request.
pub async fn connect(node: &PenNode) -> Result<ControlStream, ControlError> {
    connect_with(node, impl_selection().requested)
        .await
        .map(|(stream, _)| stream)
}

/// [connect] for an explicit implementation; with Rust, the compact status the check read (the supervisor's probe
/// uses it as its status and sends no second one).
pub async fn connect_with(
    node: &PenNode,
    implementation: PenImpl,
) -> Result<(ControlStream, Option<NodeStatus>), ControlError> {
    let mut stream = open_socket(node).await?;
    match implementation {
        PenImpl::Go => Ok((stream, None)),
        PenImpl::Rust => {
            let status = check_impl(&mut stream, IMPL_CHECK_DEADLINE).await?;
            Ok((stream, Some(status)))
        }
    }
}

#[cfg(unix)]
pub type ControlStream = tokio::net::UnixStream;

/// Connects to the node's control socket after checking the folder belongs to the node's channel.
#[cfg(unix)]
async fn open_socket(node: &PenNode) -> Result<ControlStream, ControlError> {
    node.check_channel()?;
    let p = node.socket_path();
    tokio::net::UnixStream::connect(&p)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                ControlError::NoNode(p.display().to_string())
            }
            _ => ControlError::Io(e),
        })
}

#[cfg(windows)]
pub type ControlStream = windows::ControlStream;

#[cfg(not(any(unix, windows)))]
pub type ControlStream = tokio::io::DuplexStream;

#[cfg(windows)]
#[path = "control_windows.rs"]
mod windows;

/// Connects to the node's control socket after checking the folder belongs to the node's channel and that the
/// socket file admits this user alone (Pen's state.OwnerOnly). Pen on Windows listens on an AF_UNIX socket as on
/// Unix (pen/internal/daemon/control.go:146-157); tokio has none there, so control_windows.rs bridges a blocking
/// one. A socket others can reach is refused as PermissionDenied before anything is sent.
#[cfg(windows)]
async fn open_socket(node: &PenNode) -> Result<ControlStream, ControlError> {
    use std::io::ErrorKind;
    node.check_channel()?;
    let p = node.socket_path();
    let no_node = || ControlError::NoNode(p.display().to_string());
    match windows::owner_only(&p) {
        Ok(true) => {}
        Ok(false) => {
            return Err(ControlError::Io(std::io::Error::new(
                ErrorKind::PermissionDenied,
                format!("{} admits more than this user", p.display()),
            )));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(no_node()),
        Err(e) => return Err(ControlError::Io(e)),
    }
    windows::connect(&p).await.map_err(|e| match e.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => no_node(),
        _ => ControlError::Io(e),
    })
}

#[cfg(not(any(unix, windows)))]
async fn open_socket(node: &PenNode) -> Result<ControlStream, ControlError> {
    node.check_channel()?;
    Err(ControlError::Unsupported)
}

async fn read_answer<R: tokio::io::AsyncBufRead + Unpin>(
    r: &mut R,
) -> Result<Option<serde_json::Value>, ControlError> {
    use tokio::io::AsyncReadExt as _;
    let mut line = Vec::new();
    let n = r.take(ANSWER_CAP + 1).read_until(b'\n', &mut line).await?;
    if n == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(ControlError::Unexpected(
            "an answer without LF or over 64 KiB",
        ));
    }
    let v: serde_json::Value = serde_json::from_slice(&line)
        .map_err(|_| ControlError::Unexpected("an answer that is not JSON"))?;
    // a Rust daemon's refusal of a side effect from a client that did not pass its check: typed, so callers hold off
    if refused_unverified(&v) {
        return Err(ControlError::ImplRefused);
    }
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(ControlError::Refused(e.to_owned()));
    }
    Ok(Some(v))
}

/// Counted DATA bytes over relay paths in the local Pen node's rolling window, by current peer.
/// Pen's counters are in-memory, bucketed and best effort; a missing capability or invalid reading is an error.
pub async fn relay_bytes_24h(
    node: &PenNode,
) -> Result<std::collections::BTreeMap<String, u64>, ControlError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let stream = connect(node).await?;
        relay_bytes_on(stream).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

async fn relay_bytes_on<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: S,
) -> Result<std::collections::BTreeMap<String, u64>, ControlError> {
    use tokio::io::AsyncReadExt as _;
    const CAP: u64 = 4 * 1024 * 1024;
    const MAX: u64 = (1 << 53) - 1;
    let bad = || ControlError::Unexpected("invalid traffic reading");
    let mut reader = BufReader::new(stream);
    reader.get_mut().write_all(b"{\"op\":\"ls\"}\n").await?;
    let mut line = Vec::new();
    reader.take(CAP + 1).read_until(b'\n', &mut line).await?;
    if line.len() as u64 > CAP || line.last() != Some(&b'\n') {
        return Err(bad());
    }
    let value: serde_json::Value = serde_json::from_slice(&line).map_err(|_| bad())?;
    if value.get("trafficReading").and_then(|v| v.as_u64()) != Some(1) {
        return Err(ControlError::Unsupported);
    }
    let members = value
        .get("members")
        .and_then(|v| v.as_array())
        .ok_or_else(bad)?;
    let mut result = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for member in members {
        let id = member
            .get("nodeId")
            .and_then(|v| v.as_str())
            .filter(|id| is_client_id(id))
            .ok_or_else(bad)?;
        if !seen.insert(id) {
            return Err(bad());
        }
        let is_self = member
            .get("self")
            .and_then(|v| v.as_bool())
            .ok_or_else(bad)?;
        let mut total = 0u64;
        if let Some(traffic) = member.get("traffic24h") {
            let member_count = |name| {
                traffic
                    .get(name)
                    .and_then(|v| v.as_u64())
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)
            };
            let expected_in = member_count("in")?;
            let expected_out = member_count("out")?;
            let (mut sum_in, mut sum_out) = (0u64, 0u64);
            let mut paths = std::collections::BTreeSet::new();
            let relays = traffic
                .get("relays")
                .and_then(|v| v.as_array())
                .ok_or_else(bad)?;
            for relay in relays {
                let path = relay.get("url").and_then(|v| v.as_str()).ok_or_else(bad)?;
                if !paths.insert(path) {
                    return Err(bad());
                }
                let count = |name| {
                    relay
                        .get(name)
                        .and_then(|v| v.as_u64())
                        .filter(|n| *n <= MAX)
                        .ok_or_else(bad)
                };
                let incoming = count("in")?;
                let outgoing = count("out")?;
                sum_in = sum_in
                    .checked_add(incoming)
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)?;
                sum_out = sum_out
                    .checked_add(outgoing)
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)?;
                if path != "direct" {
                    total = total
                        .checked_add(incoming)
                        .and_then(|v| v.checked_add(outgoing))
                        .filter(|v| *v <= MAX)
                        .ok_or_else(bad)?;
                }
            }
            if sum_in != expected_in || sum_out != expected_out {
                return Err(bad());
            }
        }
        if !is_self {
            result.insert(id.to_owned(), total);
        }
    }
    Ok(result)
}

/// What happens to a held registration after it was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationEvent {
    /// A newer registration of the same name took it over (`{"t":"replaced","id":R}`).
    Replaced { id: String },
    /// The live service invite answered its 4th pairing message 1 (CONTRACT "Service invites").
    InviteExhausted { id: String },
    /// A pairing confirmed and burned the live service invite.
    InviteBurned { id: String },
    /// The node closed the connection (it stopped, or a write to this holder failed).
    Closed,
    /// Any other line (v1.3 answers to ops on the registration), passed through.
    Line(serde_json::Value),
}

/// A service name held on the node. It lives exactly as long as this value: dropping it closes the
/// connection and the node removes registration `id` and nothing else (CONTRACT "Registration").
pub struct Registration {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub events: mpsc::Receiver<RegistrationEvent>,
    ops: tokio::sync::Mutex<Ops>,
    task: tokio::task::JoinHandle<()>,
}

/// The holder's side of the ops on a registration (CONTRACT "Ops on the registration"): one op at a time, each
/// answered in order. An op whose answer did not come in time leaves the registration broken (a late answer would
/// be read as the next op's), so every later op fails until the caller registers again.
struct Ops {
    write: Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
    answers: mpsc::Receiver<serde_json::Value>,
    broken: bool,
}

/// An op on a registration did not apply. Never carries the line or the node's text: an op line can hold a psk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpError {
    #[error("the node refused the op")]
    Refused,
    #[error("the node answered the op unexpectedly")]
    Unexpected,
    #[error("the node did not answer the op in time")]
    Timeout,
    #[error("the registration ended")]
    Closed,
    #[error("invalid op: {0}")]
    Invalid(&'static str),
}

/// What service.invite.cancel found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteWas {
    Live,
    Burned,
    Absent,
}

/// An op's answer within this deadline (the node answers at once; its own writes to the holder give up after 5 s).
const OP_DEADLINE: Duration = Duration::from_secs(5);
/// Pen's limits for the ops (CONTRACT "Ops on the registration").
const MAX_CLIENTS: usize = 8;
const MAX_GEN: u64 = (1 << 53) - 1;

/// The most direct candidates an invite answer carries (pen/internal/directaddrs MaxAddrs).
const MAX_DIRECT_CANDIDATES: usize = 16;

/// The invite answer's `direct` member: its canonical `ip:port` strings in order, at most 16; nothing when it is
/// missing (a node older than 1.7) or not an array.
fn direct_candidates(v: Option<&serde_json::Value>) -> Vec<String> {
    let Some(list) = v.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|e| e.as_str())
        .filter(|s| {
            s.parse::<std::net::SocketAddr>()
                .is_ok_and(|a| a.to_string() == *s && a.port() != 0)
        })
        .take(MAX_DIRECT_CANDIDATES)
        .map(str::to_owned)
        .collect()
}

fn is_client_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}
fn is_invite_id(s: &str) -> bool {
    use base64::Engine as _;
    let e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    s.len() == 16
        && e.decode(s)
            .is_ok_and(|b| b.len() == 12 && e.encode(&b) == s)
}

impl Registration {
    /// One op: write its line, read the next answer, accept it only if `check` does. The registration is marked
    /// broken before the write and cleared only once a matching answer was read, so an op whose caller gave up after
    /// its line went out (a dropped future, an outer timeout), that timed out, or that got another op's answer leaves
    /// it broken: a late answer is never read as a later op's (cc-03 review of 59980607fed, P2). A refusal of this
    /// op is an answer too: nothing changed and the registration stays usable.
    async fn op<T>(
        &self,
        name: &str,
        line: serde_json::Value,
        check: impl FnOnce(&serde_json::Value) -> Option<T>,
    ) -> Result<T, OpError> {
        let mut ops = self.ops.lock().await;
        if ops.broken {
            return Err(OpError::Closed);
        }
        let mut bytes =
            serde_json::to_vec(&line).map_err(|_| OpError::Invalid("the op does not serialize"))?;
        bytes.push(b'\n');
        ops.broken = true;
        let Ops { write, answers, .. } = &mut *ops;
        let answer = tokio::time::timeout(OP_DEADLINE, async {
            write.write_all(&bytes).await.map_err(|_| OpError::Closed)?;
            answers.recv().await.ok_or(OpError::Closed)
        })
        .await
        .map_err(|_| OpError::Timeout)??;
        let t = answer.get("t").and_then(|t| t.as_str());
        if t == Some("refused") {
            let op = answer.get("op").and_then(|o| o.as_str());
            // A node that does not know the op (older than the op's version) refuses it naming no op; the node
            // answers every op in order and nothing is sent once broken, so that refusal is this op's answer.
            let unknown = op.is_none_or(str::is_empty)
                && answer.get("reason").and_then(|r| r.as_str()) == Some("unknown op");
            if op == Some(name) || unknown {
                ops.broken = false;
                return Err(OpError::Refused);
            }
            return Err(OpError::Unexpected);
        }
        let value = check(&answer).ok_or(OpError::Unexpected)?;
        ops.broken = false;
        Ok(value)
    }
}

/// One listed phone entry pushed to Pen `service.clients` with an optional immutable pinned
/// Ed25519 approval signing key (`sign_pub`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceClientEntry {
    pub id: String,
    pub noise_pub: String,
    pub sign_pub: Option<String>,
}

impl Registration {
    /// service.clients: replaces the whole list of phones this registration admits. `generation` (the line's gen) must
    /// exceed every gen this registration applied; clients are (list id, Noise key) pairs, at most 8. Answered only
    /// after the node closed every session of a key the list dropped.
    pub async fn set_clients(
        &self,
        generation: u64,
        clients: &[(String, String)],
    ) -> Result<(), OpError> {
        let entries: Vec<ServiceClientEntry> = clients
            .iter()
            .map(|(id, noise_pub)| ServiceClientEntry {
                id: id.clone(),
                noise_pub: noise_pub.clone(),
                sign_pub: None,
            })
            .collect();
        self.set_clients_with_pins(generation, &entries).await
    }

    /// service.clients with optional pinned Ed25519 approval `signPub` per listed phone.
    pub async fn set_clients_with_pins(
        &self,
        generation: u64,
        clients: &[ServiceClientEntry],
    ) -> Result<(), OpError> {
        if !(1..=MAX_GEN).contains(&generation) {
            return Err(OpError::Invalid("gen"));
        }
        if clients.len() > MAX_CLIENTS
            || !clients.iter().all(|c| {
                is_client_id(&c.id)
                    && super::key::decode_key32(&c.noise_pub).is_some()
                    && c.sign_pub
                        .as_deref()
                        .is_none_or(|s| super::key::decode_key32(s).is_some())
            })
        {
            return Err(OpError::Invalid("clients"));
        }
        let list: Vec<_> = clients
            .iter()
            .map(|c| match &c.sign_pub {
                Some(sign_pub) => {
                    serde_json::json!({"id": c.id, "noisePub": c.noise_pub, "signPub": sign_pub})
                }
                None => serde_json::json!({"id": c.id, "noisePub": c.noise_pub}),
            })
            .collect();
        self.op(
            "service.clients",
            serde_json::json!({"op": "service.clients", "gen": generation, "clients": list}),
            |v| {
                (v.get("t").and_then(|t| t.as_str()) == Some("clients")
                    && v.get("gen").and_then(|g| g.as_u64()) == Some(generation))
                .then_some(())
            },
        )
        .await
    }

    /// service.clients.vouch (Pen v1.8): this program's word that the list it applied as `generation` is its own list
    /// of phones, so the node may tell a phone that list does not name that it is no longer listed. Send it only for a
    /// list read from this program's own store. A node older than 1.8 refuses it (OpError::Refused) and changes
    /// nothing; the registration stays usable.
    pub async fn vouch_clients(&self, generation: u64) -> Result<(), OpError> {
        if !(1..=MAX_GEN).contains(&generation) {
            return Err(OpError::Invalid("gen"));
        }
        self.op(
            "service.clients.vouch",
            serde_json::json!({"op": "service.clients.vouch", "gen": generation}),
            |v| {
                (v.get("t").and_then(|t| t.as_str()) == Some("vouched")
                    && v.get("gen").and_then(|g| g.as_u64()) == Some(generation))
                .then_some(())
            },
        )
        .await
    }

    /// service.invite: this registration's one live invite (a new one replaces it). `expires_at_ms` is milliseconds
    /// since the epoch, at most 10 minutes ahead of the node's clock. The answer's `direct` (v1.7) is what the node's
    /// addrs stream would answer now; it comes back as given minus anything that is not canonical `ip:port`, and is
    /// empty from a node older than 1.7.
    pub async fn invite(
        &self,
        id: &str,
        psk: &[u8; 32],
        expires_at_ms: u64,
    ) -> Result<Vec<String>, OpError> {
        if !is_invite_id(id) {
            return Err(OpError::Invalid("invite id"));
        }
        if !(1..=MAX_GEN).contains(&expires_at_ms) {
            return Err(OpError::Invalid("expiry"));
        }
        self.op(
            "service.invite",
            serde_json::json!({"op": "service.invite", "id": id, "psk": super::key::encode_key32(psk), "expiresAt": expires_at_ms}),
            |v| {
                (v.get("t").and_then(|t| t.as_str()) == Some("invite")
                    && v.get("id").and_then(|i| i.as_str()) == Some(id))
                .then(|| direct_candidates(v.get("direct")))
            },
        )
        .await
    }

    /// service.invite.cancel: forgets the invite if this registration holds it.
    pub async fn cancel_invite(&self, id: &str) -> Result<InviteWas, OpError> {
        if !is_invite_id(id) {
            return Err(OpError::Invalid("invite id"));
        }
        self.op(
            "service.invite.cancel",
            serde_json::json!({"op": "service.invite.cancel", "id": id}),
            |v| {
                if v.get("t").and_then(|t| t.as_str()) != Some("invite-cancelled")
                    || v.get("id").and_then(|i| i.as_str()) != Some(id)
                {
                    return None;
                }
                match v.get("was").and_then(|w| w.as_str()) {
                    Some("live") => Some(InviteWas::Live),
                    Some("burned") => Some(InviteWas::Burned),
                    Some("absent") => Some(InviteWas::Absent),
                    _ => None,
                }
            },
        )
        .await
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Serialize)]
struct RegisterRequest<'a> {
    op: &'static str,
    name: &'a str,
    port: u16,
    key: String,
}

/// Registers `name` for the loopback `port` with key K. Replaces any current holder of the name.
pub async fn register(
    node: &PenNode,
    name: &str,
    port: u16,
    key: &ServiceKey,
) -> Result<Registration, ControlError> {
    if !valid_service_name(name) {
        return Err(ControlError::Invalid("service name"));
    }
    if port == 0 {
        return Err(ControlError::Invalid("port"));
    }
    let implementation = impl_selection().requested;
    let stream = tokio::time::timeout(REGISTER_DEADLINE, connect_with(node, implementation))
        .await
        .map_err(|_| ControlError::Timeout)??
        .0;
    register_on_as(stream, name, port, key, implementation).await
}

/// [register] over any stream that reaches a node control socket (tests use an in-memory one).
pub async fn register_on<S>(
    stream: S,
    name: &str,
    port: u16,
    key: &ServiceKey,
) -> Result<Registration, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    register_on_as(stream, name, port, key, impl_selection().requested).await
}

/// [register_on] for an explicit implementation. On the default (Go) path a `t=registered` answer that carries the
/// Rust marker is refused ([ControlError::ImplRefused]) and the connection is dropped, which ends that registration.
pub async fn register_on_as<S>(
    stream: S,
    name: &str,
    port: u16,
    key: &ServiceKey,
    implementation: PenImpl,
) -> Result<Registration, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (read, mut write) = tokio::io::split(stream);
    let mut r = BufReader::new(read);
    let mut req = serde_json::to_vec(&RegisterRequest {
        op: "service.register",
        name,
        port,
        key: key.text(),
    })
    .map_err(|e| ControlError::Io(std::io::Error::other(e)))?;
    req.push(b'\n');
    let answer = tokio::time::timeout(REGISTER_DEADLINE, async {
        write.write_all(&req).await?;
        read_answer(&mut r).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
    // A refusal's text comes from the node; never let it carry the key (review of 255739cc871, finding 2).
    .map_err(|e| match e {
        ControlError::Refused(m) => ControlError::Refused(m.replace(&key.text(), "<key>")),
        e => e,
    })?
    .ok_or(ControlError::Unexpected("closed before answering"))?;
    if implementation == PenImpl::Go && marked_rust(&answer) {
        return Err(ControlError::ImplRefused);
    }
    let ok = answer.get("t").and_then(|t| t.as_str()) == Some("registered")
        && answer.get("name").and_then(|n| n.as_str()) == Some(name)
        && answer.get("port").and_then(|p| p.as_u64()) == Some(u64::from(port));
    let Some(id) = answer
        .get("id")
        .and_then(|i| i.as_str())
        .filter(|_| ok)
        .map(str::to_owned)
    else {
        return Err(ControlError::Unexpected(
            "not a registration of this name and port",
        ));
    };
    let (tx, events) = mpsc::channel(16);
    // answers to ops go to the op in flight (the node answers every op, in order); everything else is an event
    let (answers_tx, answers) = mpsc::channel(4);
    let task = tokio::spawn(async move {
        loop {
            let ev = match read_answer(&mut r).await {
                Ok(None) | Err(ControlError::Io(_)) => RegistrationEvent::Closed,
                Ok(Some(v)) => {
                    let t = v.get("t").and_then(|t| t.as_str()).unwrap_or_default();
                    let id = || {
                        v.get("id")
                            .and_then(|i| i.as_str())
                            .unwrap_or_default()
                            .to_owned()
                    };
                    match t {
                        "clients" | "vouched" | "invite" | "invite-cancelled" | "refused" => {
                            if answers_tx.send(v).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        "replaced" => RegistrationEvent::Replaced { id: id() },
                        "invite-exhausted" => RegistrationEvent::InviteExhausted { id: id() },
                        "invite-burned" => RegistrationEvent::InviteBurned { id: id() },
                        _ => RegistrationEvent::Line(v),
                    }
                }
                Err(e) => RegistrationEvent::Line(serde_json::json!({ "error": e.to_string() })),
            };
            let end = matches!(
                ev,
                RegistrationEvent::Closed | RegistrationEvent::Replaced { .. }
            );
            if tx.send(ev).await.is_err() || end {
                return;
            }
        }
    });
    Ok(Registration {
        id,
        name: name.to_owned(),
        port,
        events,
        ops: tokio::sync::Mutex::new(Ops {
            write: Box::new(write),
            answers,
            broken: false,
        }),
        task,
    })
}

/// One `traffic.report`: the bytes of one session since its last settled report.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TrafficReport {
    pub node: String,
    pub relay: String,
    #[serde(rename = "in")]
    pub bytes_in: u64,
    #[serde(rename = "out")]
    pub bytes_out: u64,
}

#[derive(Serialize)]
struct TrafficRequest<'a> {
    op: &'static str,
    #[serde(flatten)]
    report: &'a TrafficReport,
}

/// Why a report did not settle, and so what to do with its bytes (CONTRACT "Traffic counters";
/// pen/internal/cli/traffic.go keeps the first kind for a later report and drops the second).
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    /// The node certainly did not count it: the line never reached it whole, or it refused the report.
    /// Keep the bytes for a later report.
    #[error("not counted: {0}")]
    NotCounted(ControlError),
    /// The whole line was written but no proper answer came in time: it may have been counted, so its
    /// bytes are never sent again.
    #[error("maybe counted: {0}")]
    MaybeCounted(ControlError),
}

/// Sends one report within 1 s.
pub async fn report_traffic(node: &PenNode, report: &TrafficReport) -> Result<(), ReportError> {
    const MAX: u64 = (1 << 53) - 1;
    if report.bytes_in > MAX || report.bytes_out > MAX || report.relay.len() > 512 {
        return Err(ReportError::NotCounted(ControlError::Invalid(
            "traffic report out of range",
        )));
    }
    let deadline = Instant::now() + REPORT_DEADLINE;
    let stream = match tokio::time::timeout_at(deadline, connect(node)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(ReportError::NotCounted(e)),
        Err(_) => return Err(ReportError::NotCounted(ControlError::Timeout)),
    };
    report_on(stream, report, deadline).await
}

pub(crate) async fn report_on<S>(
    stream: S,
    report: &TrafficReport,
    deadline: Instant,
) -> Result<(), ReportError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let mut req = serde_json::to_vec(&TrafficRequest {
        op: "traffic.report",
        report,
    })
    .map_err(|e| ReportError::NotCounted(ControlError::Io(std::io::Error::other(e))))?;
    req.push(b'\n');
    match tokio::time::timeout_at(deadline, r.get_mut().write_all(&req)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(ReportError::NotCounted(ControlError::Io(e))),
        Err(_) => return Err(ReportError::NotCounted(ControlError::Timeout)),
    }
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) if v.get("t").and_then(|t| t.as_str()) == Some("counted") => Ok(()),
        Ok(Err(ControlError::Refused(e))) => Err(ReportError::NotCounted(ControlError::Refused(e))),
        // a Rust daemon's refusal of an unverified client comes before it counts anything
        Ok(Err(ControlError::ImplRefused)) => {
            Err(ReportError::NotCounted(ControlError::ImplRefused))
        }
        Ok(Ok(Some(_))) => Err(ReportError::MaybeCounted(ControlError::Unexpected(
            "an answer other than counted",
        ))),
        Ok(Ok(None)) => Err(ReportError::MaybeCounted(ControlError::Unexpected(
            "closed before answering",
        ))),
        Ok(Err(e)) => Err(ReportError::MaybeCounted(e)),
        Err(_) => Err(ReportError::MaybeCounted(ControlError::Timeout)),
    }
}

/// Deadline of one direct.set: the listener's close waits for its live direct sessions to end.
const DIRECT_SET_DEADLINE: Duration = Duration::from_secs(15);

/// What op direct.set answered: the listener's state ("off", "failed" or its first address),
/// any bind/tailnet error detail Pen reported, and the mode in force (None from a node older than v1.16).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectSetAnswer {
    pub direct: String,
    pub direct_error: Option<String>,
    pub mode: Option<goat2_contracts::DirectMode>,
}

/// Op direct.set (CONTRACT "Direct listener", switch v1.12, modes v1.16): puts the node's direct listeners in mode
/// (off, tailnet or lan) and answers their state. The line carries the v1.12 "lan" beside "mode" (true only for lan),
/// so a node older than v1.16, which ignores "mode", goes relay only for tailnet and never opens a wildcard listener
/// it was not asked for. A node older than v1.12 refuses the op as unknown.
pub async fn set_direct(
    node: &PenNode,
    mode: goat2_contracts::DirectMode,
) -> Result<DirectSetAnswer, ControlError> {
    let deadline = Instant::now() + DIRECT_SET_DEADLINE;
    let stream = tokio::time::timeout_at(deadline, connect(node))
        .await
        .map_err(|_| ControlError::Timeout)??;
    set_direct_on(stream, mode, deadline).await
}

pub(crate) async fn set_direct_on<S>(
    stream: S,
    mode: goat2_contracts::DirectMode,
    deadline: Instant,
) -> Result<DirectSetAnswer, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let lan = mode == goat2_contracts::DirectMode::Lan;
    let mut req = serde_json::to_vec(
        &serde_json::json!({"op": "direct.set", "mode": mode.as_str(), "lan": lan}),
    )
    .map_err(|e| ControlError::Io(std::io::Error::other(e)))?;
    req.push(b'\n');
    tokio::time::timeout_at(deadline, r.get_mut().write_all(&req))
        .await
        .map_err(|_| ControlError::Timeout)?
        .map_err(ControlError::Io)?;
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) => {
            let direct =
                v.get("direct")
                    .and_then(|d| d.as_str())
                    .ok_or(ControlError::Unexpected(
                        "a direct.set answer without direct",
                    ))?;
            let direct_error = v
                .get("directError")
                .and_then(|e| e.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let mode = v
                .get("directMode")
                .and_then(|m| m.as_str())
                .and_then(goat2_contracts::DirectMode::parse);
            Ok(DirectSetAnswer {
                direct: direct.to_owned(),
                direct_error,
                mode,
            })
        }
        Ok(Ok(None)) => Err(ControlError::Unexpected("closed before answering")),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ControlError::Timeout),
    }
}

/// Deadline of one join.code.relay: Pen waits up to 5 s for a new rendezvous's first uplink.
const CODE_JOIN_RELAY_DEADLINE: Duration = Duration::from_secs(12);

/// Op join.code.relay (CONTRACT "Code join", through a relay, v1.17): opens or renews this node's code join rendezvous
/// for label, or closes it with None. Answers whether it is open and whether one of its uplinks was up. A node older
/// than v1.17 refuses the op as unknown.
pub async fn set_code_join_relay(
    node: &PenNode,
    label: Option<&str>,
) -> Result<(bool, bool), ControlError> {
    let deadline = Instant::now() + CODE_JOIN_RELAY_DEADLINE;
    let stream = tokio::time::timeout_at(deadline, connect(node))
        .await
        .map_err(|_| ControlError::Timeout)??;
    set_code_join_relay_on(stream, label, deadline).await
}

pub(crate) async fn set_code_join_relay_on<S>(
    stream: S,
    label: Option<&str>,
    deadline: Instant,
) -> Result<(bool, bool), ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let mut req = serde_json::to_vec(
        &serde_json::json!({"op": "join.code.relay", "label": label.unwrap_or("")}),
    )
    .map_err(|e| ControlError::Io(std::io::Error::other(e)))?;
    req.push(b'\n');
    tokio::time::timeout_at(deadline, r.get_mut().write_all(&req))
        .await
        .map_err(|_| ControlError::Timeout)?
        .map_err(ControlError::Io)?;
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) if v.get("t").and_then(|t| t.as_str()) == Some("code-join-relay") => Ok((
            v.get("open").and_then(|o| o.as_bool()).unwrap_or(false),
            v.get("up").and_then(|o| o.as_bool()).unwrap_or(false),
        )),
        Ok(Ok(Some(_))) => Err(ControlError::Unexpected(
            "a join.code.relay answer of another type",
        )),
        Ok(Ok(None)) => Err(ControlError::Unexpected("closed before answering")),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ControlError::Timeout),
    }
}
/// A stand-in node's answer to a list op it takes, for tests of programs that register: `{"t":"clients","gen":..}` for
/// service.clients and `{"t":"vouched","gen":..}` for service.clients.vouch (Pen v1.8), with the op's gen.
pub fn taken_list_answer(op: &serde_json::Value) -> serde_json::Value {
    let t = if op["op"] == "service.clients.vouch" {
        "vouched"
    } else {
        "clients"
    };
    serde_json::json!({"t": t, "gen": op["gen"]})
}

#[cfg(test)]
#[path = "control_impl_tests.rs"]
mod impl_tests;
#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
#[cfg(all(test, windows))]
#[path = "control_windows_tests.rs"]
mod windows_tests;
