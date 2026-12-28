//! The reference phone responder a phone transport talks to over loopback, a port of Go `pen/internal/phoneoracle`
//! `Responder` as `pen/internal/interoptest` ran it. It answers client sockets on `/v1/client/<node>` and
//! `/v1/direct/<node>` (and `/slow/v1/client/<node>` after 350 ms) by running the node's side of the handshake on the
//! socket itself, so a phone reaches it both as a relay URL and as a direct candidate.
//!
//! A service session is admitted by name: `refuse-unlisted` and `refuse-unregistered` are explained refusals (contract
//! v1.8 / v1.15), `refuse-unknown` an explained `policy_block`, `refuse-plain` an unexplained one; any other name is
//! admitted. An admitted session on the direct-address stream answers the listener's address; any other is spliced to an
//! inner WebSocket that echoes each message, answers the text `SEND_Z1:<x>` with the binary `Z1<x>` and the text
//! `CLOSE_CLEAN` with a normal close.
//!
//! The handshake is `goat2_pen_proto::responder`, the code every Rust node runs. Its bytes are held against Go's by
//! `goat2-pen-proto`'s vectors and recorded Go handshakes.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{KIND_SESSION, NoiseSession, PqMode, SessionPayload};
use goat2_pen_proto::responder::route::STREAM_ADDRS;
use goat2_pen_proto::responder::{
    Admit, Close, Confirm, Established, HANDSHAKE_TIMEOUT, ResponderPolicy, read_message1,
    timeout_close,
};
use goat2_pen_proto::stream::{PenStreamState, StreamError, StreamRecord};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};

/// Go's `ws.SetReadLimit`.
const READ_LIMIT: usize = 16 << 20;
const SLOW: Duration = Duration::from_millis(350);
/// One DATA record's payload.
const CHUNK: usize = 32 << 10;
/// The pipe to the inner WebSocket holds what a phone may send before it reads the echo.
const PIPE: usize = 2 * READ_LIMIT;

type Ws = WebSocketStream<TcpStream>;

/// A running responder with a fresh identity; it stops on drop, and every session with it.
pub struct Responder {
    pub addr: String,
    pub node_id: String,
    pub noise_pub: [u8; 32],
    runtime: Option<tokio::runtime::Runtime>,
}

struct Node {
    id: PenIdentity,
    policy: ResponderPolicy,
    addr: SocketAddr,
}

impl Responder {
    /// Starts on a free loopback port. It listens before this returns.
    pub fn start(channel: ChannelTag, pq: PqMode) -> Self {
        let id = PenIdentity::generate().expect("a node identity");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("pen-responder")
            .enable_all()
            .build()
            .expect("a runtime");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("the listener's address");
        let node = Arc::new(Node {
            policy: ResponderPolicy {
                channel,
                node_id: id.node_id(),
                pq,
            },
            id,
            addr,
        });
        let (node_id, noise_pub) = (node.id.node_id(), *node.id.noise_pub());
        runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).expect("a listener");
            while let Ok((conn, _)) = listener.accept().await {
                let node = node.clone();
                tokio::spawn(async move { node.accept(conn).await });
            }
        });
        Self {
            addr: addr.to_string(),
            node_id,
            noise_pub,
            runtime: Some(runtime),
        }
    }

    /// The responder as a relay.
    pub fn relay_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The responder as a relay whose client sockets open 350 ms late.
    pub fn slow_relay_url(&self) -> String {
        format!("http://{}/slow", self.addr)
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        // never blocks, so a test's own runtime may drop it
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

/// Go's `admitService`; every other handshake kind is refused.
fn admit(kind: u8, payload: &SessionPayload) -> Admit {
    let explain = |reason: &str| Admit::Explain {
        reason: reason.to_owned(),
    };
    if kind != KIND_SESSION {
        return Admit::Refuse { code: 0 };
    }
    match payload.name.as_deref().unwrap_or_default() {
        "refuse-unlisted" => explain("unlisted"),
        "refuse-unregistered" => explain("unregistered"),
        "refuse-unknown" => explain("policy_block"),
        "refuse-plain" => Admit::Refuse { code: 0 },
        _ => Admit::Accept { psk: None },
    }
}

impl Node {
    async fn accept(&self, conn: TcpStream) {
        // discipline-allow: suppression-reason tungstenite's Callback trait fixes this closure's error type
        #[allow(clippy::result_large_err)]
        let route = |r: &Request, answer: Response| -> Result<Response, ErrorResponse> {
            let path = r.uri().path();
            let known = ["/v1/client/", "/v1/direct/", "/slow/v1/client/"];
            if known.iter().any(|k| path.starts_with(k)) {
                return Ok(answer);
            }
            let mut refused = ErrorResponse::new(None);
            *refused.status_mut() = StatusCode::NOT_FOUND;
            Err(refused)
        };
        let config = WebSocketConfig::default()
            .max_message_size(Some(READ_LIMIT))
            .max_frame_size(Some(READ_LIMIT));
        // Go delays before it answers the upgrade
        let mut head = [0u8; 9];
        while matches!(conn.peek(&mut head).await, Ok(n) if (1..head.len()).contains(&n)) {
            // discipline-allow: test-fixed-sleep the rest of a request line that came in pieces; the peer ends the wait
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        if head.starts_with(b"GET /slow") {
            tokio::time::sleep(SLOW).await;
        }
        let Ok(ws) =
            tokio_tungstenite::accept_hdr_async_with_config(conn, route, Some(config)).await
        else {
            return;
        };
        self.serve(ws).await;
    }

    async fn serve(&self, mut ws: Ws) {
        let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, self.handshake(&mut ws));
        let established = match handshake
            .await
            .unwrap_or_else(|_| Err(Some(timeout_close())))
        {
            Ok(e) => e,
            Err(Some(refused)) => {
                if let Some(m2) = refused.message2 {
                    let _ = ws.send(Message::binary(m2)).await;
                }
                return close(&mut ws, refused.code).await;
            }
            Err(None) => return,
        };
        let mut session = established.session;
        if established.payload.stream == STREAM_ADDRS {
            let line = format!("{{\"v\":1,\"addrs\":[\"{}\"]}}\n", self.addr);
            if let Ok(record) = session.send.encrypt_record(line.as_bytes()) {
                let _ = ws.send(Message::binary(record)).await;
            }
            return close(&mut ws, close_code::NORMAL).await;
        }
        let (ours, theirs) = tokio::io::duplex(PIPE);
        let echo = tokio::spawn(serve_inner(theirs));
        let code = splice(&mut ws, &mut session, ours).await;
        close(&mut ws, code).await;
        echo.abort();
    }

    /// The node's half of the handshake; None when the link went away.
    async fn handshake(&self, ws: &mut Ws) -> Result<Box<Established>, Option<Close>> {
        let m1 = next(ws).await.ok_or(None)?;
        let m1 = read_message1(&self.policy, &self.id, &m1).map_err(Some)?;
        let decision = admit(m1.kind(), m1.payload());
        let answer = m1.answer(&self.id, decision).map_err(Some)?;
        ws.send(Message::binary(answer.message2))
            .await
            .map_err(|_| None)?;
        let mut confirming = answer.confirming;
        loop {
            let record = next(ws).await.ok_or(None)?;
            match confirming.on_record(&record) {
                Confirm::More(c) => confirming = *c,
                Confirm::Established(e) => return Ok(e),
                Confirm::Close(c) => return Err(Some(c)),
            }
        }
    }
}

/// The next binary message; None once the link ended.
async fn next(ws: &mut Ws) -> Option<Vec<u8>> {
    loop {
        match ws.next().await? {
            Ok(Message::Binary(b)) => return Some(b.to_vec()),
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            _ => return None,
        }
    }
}

async fn close(ws: &mut Ws, code: u16) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: "".into(),
    };
    if ws.close(Some(frame)).await.is_ok() {
        // the peer's close, bounded, so the code is not lost to a reset
        let drain = async { while let Some(Ok(_)) = ws.next().await {} };
        let _ = tokio::time::timeout(Duration::from_secs(5), drain).await;
    }
}

/// Carries Pen stream records between the session and `inner` until both directions ended: the close code.
async fn splice(ws: &mut Ws, session: &mut NoiseSession, inner: DuplexStream) -> u16 {
    let mut state = PenStreamState::default();
    let (mut from_inner, mut to_inner) = tokio::io::split(inner);
    let mut buf = vec![0u8; CHUNK];
    loop {
        let window = state.available_send_window().min(CHUNK);
        let record = tokio::select! {
            frame = next(ws) => {
                let Some(frame) = frame else { return close_code::OFFLINE };
                let taken = match session.recv.decrypt_record(&frame) {
                    Ok(plain) => state.on_recv_record(&plain),
                    Err(e) => return e.close_code(),
                };
                let taken = match taken {
                    Ok(t) => t,
                    Err(e) => return StreamError::close_code(&e),
                };
                let mut credit = taken.credit_to_send;
                if let Some(data) = taken.data {
                    if to_inner.write_all(&data).await.is_err() {
                        return close_code::OFFLINE;
                    }
                    credit = state.on_consumed(data.len());
                }
                if taken.peer_fin {
                    let _ = to_inner.shutdown().await;
                }
                credit.map(StreamRecord::Credit)
            }
            n = from_inner.read(&mut buf[..window]), if window > 0 && !state.sent_fin() => {
                match n {
                    Ok(n) if n > 0 => {
                        if state.on_send_data(n).is_err() {
                            return close_code::OFFLINE;
                        }
                        Some(StreamRecord::Data(buf[..n].to_vec()))
                    }
                    _ => {
                        state.on_send_fin();
                        Some(StreamRecord::Fin)
                    }
                }
            }
        };
        if let Some(record) = record {
            let sealed = record
                .encode()
                .ok()
                .and_then(|r| session.send.encrypt_record(&r).ok());
            let Some(sealed) = sealed else {
                return close_code::CRYPTO;
            };
            if ws.send(Message::binary(sealed)).await.is_err() {
                return close_code::OFFLINE;
            }
        }
        if state.sent_fin() && state.peer_fin() {
            return close_code::NORMAL;
        }
    }
}

/// Go's `serveInnerWS`.
async fn serve_inner(conn: DuplexStream) {
    let config = WebSocketConfig::default().max_message_size(Some(READ_LIMIT));
    let Ok(mut ws) = tokio_tungstenite::accept_async_with_config(conn, Some(config)).await else {
        return;
    };
    while let Some(Ok(message)) = ws.next().await {
        let answer = match &message {
            Message::Text(t) if t.as_str() == "CLOSE_CLEAN" => {
                let frame = CloseFrame {
                    code: CloseCode::Normal,
                    reason: "bye".into(),
                };
                let _ = ws.close(Some(frame)).await;
                while let Some(Ok(_)) = ws.next().await {}
                return;
            }
            Message::Text(t) => match t.as_str().strip_prefix("SEND_Z1:") {
                Some(rest) => Message::binary([b"Z1", rest.as_bytes()].concat()),
                None => message,
            },
            Message::Binary(_) => message,
            _ => continue,
        };
        if ws.send(answer).await.is_err() {
            return;
        }
    }
}
