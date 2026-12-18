//! The joiner's way to the other machine: its direct listener (`/v1/node` read within 5 s, then a client socket
//! there), a MagicDNS name resolved only at the tailnet's resolver and dialed pinned to the checked tailnet addresses,
//! or else its rendezvous on the relays.
//!
//! Ports `pen/internal/daemon/codejoin.go:545-625` (`codeJoinOpen`, `codeJoinDirect`).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use goat2_pen_discovery::magicdns::{self, Dialer, Family, split_host_port};
use goat2_pen_net::conn::BoxConn;
use goat2_pen_net::socket::{BoxIo, DialFn, dial_direct, dial_direct_via};
use goat2_pen_proto::control::godecode::{GoDecode as _, GoStruct, decode_struct};
use goat2_pen_proto::control::gojson::{self, Value};
use goat2_pen_proto::identity::{decode_b64url, encode_b64url, valid_node_id};
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::rendezvous;
use super::validate;
use crate::account::Account;

/// The bound on the `/v1/node` read and on the TCP dial under it (`codejoin.go:582,593`).
pub(crate) const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
/// The largest `/v1/node` answer read (`codejoin.go:607-608`).
const MAX_DISCOVERY: usize = 4096;

/// Where the joiner reaches the other machine: the link, its node id and Noise key, and the path (`direct` or
/// `relay`).
pub(crate) struct Opened {
    pub(crate) conn: BoxConn,
    pub(crate) node: String,
    pub(crate) noise: [u8; 32],
    pub(crate) path: &'static str,
}

/// A failed direct attempt; `not_tailnet` is `errors.Is(err, magicdns.ErrNotTailnet)`.
#[derive(Debug)]
pub(crate) struct DirectError {
    pub(crate) msg: String,
    pub(crate) not_tailnet: bool,
}

impl From<String> for DirectError {
    fn from(msg: String) -> Self {
        DirectError {
            msg,
            not_tailnet: false,
        }
    }
}

/// `codeJoinOpen`: the direct listener at `target`, else (`rendezvous` set) the other machine's rendezvous.
pub(crate) async fn code_join_open(
    acct: &Account,
    target: &str,
    rendezvous: &str,
) -> Result<Opened, String> {
    let err = match code_join_direct(acct, target).await {
        Ok((conn, node, noise)) => {
            return Ok(Opened {
                conn,
                node,
                noise,
                path: "direct",
            });
        }
        Err(e) => e,
    };
    // A MagicDNS answer outside the tailnet is a rebinding attempt or a broken tailnet: the join ends there.
    if rendezvous.is_empty() || acct.core.stop_signal().is_stopped() || err.not_tailnet {
        return Err(err.msg);
    }
    acct.core.log(&format!(
        "code join: {target} did not answer directly ({}); trying its rendezvous on the relays",
        err.msg
    ));
    match rendezvous::code_join_via_relay(acct, rendezvous).await {
        Ok((conn, node, noise)) => Ok(Opened {
            conn,
            node,
            noise,
            path: "relay",
        }),
        Err(rerr) => Err(format!(
            "the other machine did not answer directly ({}) or through a relay ({rerr})",
            err.msg
        )),
    }
}

/// `/v1/node`'s answer as Go decodes it.
#[derive(Default)]
struct NodeInfo {
    node: String,
    noise_pub: String,
}

impl GoStruct for NodeInfo {
    const FIELDS: &'static [&'static str] = &["node", "noisePub"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), gojson::Error> {
        match index {
            0 => self.node.go_decode(value),
            _ => self.noise_pub.go_decode(value),
        }
    }
}

/// How the `/v1/node` read reaches `target`.
enum TcpDial {
    /// A checked IP literal and port.
    Checked,
    /// A MagicDNS name, pinned to the addresses one lookup gave.
    Pinned(Arc<magicdns::Pinned>),
}

impl TcpDial {
    async fn dial(&self, acct: &Account, target: &str) -> Result<TcpStream, String> {
        match self {
            TcpDial::Checked => {
                let allow = acct.opts.codes.allow_loopback_code_join;
                let checked = validate::address(target, allow).map_err(str::to_owned)?;
                tokio::time::timeout(DISCOVERY_TIMEOUT, TcpStream::connect(checked.as_str()))
                    .await
                    .map_err(|_| format!("dial tcp {checked}: i/o timeout"))?
                    .map_err(|e| format!("dial tcp {checked}: {e}"))
            }
            TcpDial::Pinned(p) => p.dial("tcp", target).await.map_err(|e| e.to_string()),
        }
    }
}

/// `codeJoinDirect`: `/v1/node` at `target`'s direct listener, then a client socket there.
pub(crate) async fn code_join_direct(
    acct: &Account,
    target: &str,
) -> Result<(BoxConn, String, [u8; 32]), DirectError> {
    let env = acct.opts.codes.net.clone();
    let mut ws_dial: Option<DialFn> = None;
    let tcp = match split_host_port(target) {
        Ok((name, port)) => {
            let md: Dialer = acct.opts.codes.magicdns.clone().unwrap_or_default();
            let addrs = md
                .resolve(&name, Family::Any)
                .await
                .map_err(|e| DirectError {
                    not_tailnet: matches!(e, magicdns::Error::NotTailnet(_)),
                    msg: format!("MagicDNS lookup of {name}: {e}"),
                })?;
            let pinned = Arc::new(md.pinned(&name, port, &addrs));
            let p = Arc::clone(&pinned);
            ws_dial = Some(Arc::new(move |addr: String| {
                let p = Arc::clone(&p);
                Box::pin(async move {
                    p.dial("tcp", &addr)
                        .await
                        .map(|s| Box::new(s) as BoxIo)
                        .map_err(std::io::Error::other)
                })
            }));
            TcpDial::Pinned(pinned)
        }
        Err(_) => TcpDial::Checked,
    };
    let url = format!("http://{target}/v1/node");
    let read = async {
        let tcp = tcp
            .dial(acct, target)
            .await
            .map_err(|e| format!("Get \"{url}\": {e}"))?;
        node_of(tcp, target, &url).await
    };
    let raw = tokio::time::timeout(DISCOVERY_TIMEOUT, read)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "Get \"{url}\": context deadline exceeded (Client.Timeout exceeded while awaiting headers)"
            ))
        })?;
    let mut info = NodeInfo::default();
    let decoded = raw.and_then(|raw| {
        gojson::parse(&raw)
            .and_then(|v| decode_struct(&mut info, &v))
            .ok()
    });
    if decoded.is_none() || !valid_node_id(&info.node) {
        return Err("invalid node discovery response".to_owned().into());
    }
    let noise: [u8; 32] = match decode_b64url(&info.noise_pub) {
        Ok(b) if encode_b64url(&b) == info.noise_pub => b
            .try_into()
            .map_err(|_| DirectError::from("invalid node discovery key".to_owned()))?,
        _ => return Err("invalid node discovery key".to_owned().into()),
    };
    let ws = format!("ws://{target}");
    let conn = match ws_dial {
        Some(d) => dial_direct_via(&env, &ws, &info.node, d).await,
        None => dial_direct(&env, &ws, &info.node).await,
    }
    .map_err(|e| e.to_string())?;
    Ok((conn, info.node, noise))
}

/// One GET of `/v1/node` on `tcp` (no proxy, no redirect): the body of a 200 answer of at most 4096 bytes, `None` for
/// any other answer.
async fn node_of(tcp: TcpStream, target: &str, url: &str) -> Result<Option<Vec<u8>>, String> {
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
        .await
        .map_err(|e| format!("Get \"{url}\": {e}"))?;
    let conn = tokio::spawn(conn);
    let req = hyper::Request::get("/v1/node")
        .header(hyper::header::HOST, target)
        .header(hyper::header::USER_AGENT, "Go-http-client/1.1")
        .body(Empty::<Bytes>::new())
        .map_err(|e| e.to_string())?;
    let resp = send.send_request(req).await;
    let out = match resp {
        Err(e) => Err(format!("Get \"{url}\": {e}")),
        Ok(resp) => {
            let status = resp.status();
            if status.is_redirection() && resp.headers().contains_key(hyper::header::LOCATION) {
                Err(format!("Get \"{url}\": redirect refused"))
            } else {
                let body = Limited::new(resp.into_body(), MAX_DISCOVERY)
                    .collect()
                    .await;
                Ok(match body {
                    Ok(b) if status == hyper::StatusCode::OK => Some(b.to_bytes().to_vec()),
                    _ => None,
                })
            }
        }
    };
    conn.abort();
    out
}
