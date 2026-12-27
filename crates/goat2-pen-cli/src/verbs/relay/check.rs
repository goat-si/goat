//! `relay check [--timeout 30s] [--min-cert-days 14] <relay URL>`: prove a relay end to end: `/healthz` answers, its
//! certificate has time left, and this machine's check node can uplink and exchange 64 KiB each way with a client through
//! it. It is a client of the relay (`goat2-pen-net`'s uplink and client socket), so it checks Go and Rust relays alike.
//!
//! The check node is one per machine, kept in `relay-check/` under the node's folder: never the machine's own node, whose
//! uplink it would replace (4409), and never a fresh one per run, since relays keep a little state per node id.
//!
//! Ports: `pen/internal/cli/relaycheck.go`. One difference: Go's HTTP client follows a redirect of `/healthz`, and this one
//! fails the check with the redirect's status (a relay answers there itself).

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, LinkError, close_code};
use goat2_pen_net::socket::{DialOptions, NetEnv, dial};
use goat2_pen_net::uplink::{Uplink, UplinkOptions};
use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::identity::{PenIdentity, fill_random};
use goat2_pen_proto::tokens::invite::relay_origin;
use goat2_pen_store::Home;
use goat2_pen_store::lock::LockGuard;
use http_body_util::{BodyExt as _, Empty};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout_at;

use super::Io;
use super::goflag::{FlagSet, Parse};
use crate::verbs::common::sanitize;

#[cfg(test)]
mod tests;

/// `checkChunk` and `checkChunks`: the 64 KiB the check moves each way.
const CHUNK: usize = 4 << 10;
const CHUNKS: usize = 16;
/// The `--timeout` default, as Go prints it.
const DEFAULT_TIMEOUT: &str = "30s";
/// How much of a `/healthz` answer is read.
const HEALTH_CAP: usize = 4096;
const DAY_SECS: i64 = 24 * 60 * 60;
/// The longest a check may be told to run, so a deadline always fits the clock.
const MAX_TIMEOUT: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// Go's text for a deadline that passed.
const DEADLINE: &str = "context deadline exceeded";

pub(super) fn run(args: &[String], io: &mut Io<'_>) -> i32 {
    run_with(args, io, NetEnv::system)
}

/// `runRelayCheck` over `net` (the tests give it a private CA).
fn run_with(args: &[String], io: &mut Io<'_>, net: impl FnOnce() -> NetEnv) -> i32 {
    let mut fs = FlagSet::new("relay check");
    fs.duration("timeout", DEFAULT_TIMEOUT, "give up after this long");
    fs.int(
        "min-cert-days",
        14,
        "fail when the TLS certificate expires sooner",
    );
    let relay = match fs.parse(args, io.err) {
        Parse::Ok(rest) if rest.len() == 1 => rest[0].trim_end_matches('/').to_owned(),
        Parse::Ok(_) | Parse::Help | Parse::Err(_) => {
            let _ = writeln!(
                io.err,
                "usage: goat2-pen relay check [--timeout 30s] [--min-cert-days 14] <relay URL>"
            );
            return 2;
        }
    };
    if let Err(e) = relay_origin(&relay) {
        let _ = writeln!(io.err, "goat2-pen relay check: {e}");
        return 2;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return io.fail(e),
    };
    let (timeout, min_days) = (fs.time("timeout").min(MAX_TIMEOUT), fs.num("min-cert-days"));
    let code = rt.block_on(check(&relay, timeout, min_days, &net(), io));
    // sockets that are still closing go with the runtime
    rt.shutdown_background();
    code
}

async fn check(
    relay: &str,
    timeout: Duration,
    min_days: i64,
    net: &NetEnv,
    io: &mut Io<'_>,
) -> i32 {
    let deadline = tokio::time::Instant::now() + timeout;
    let start = Instant::now();
    let at = match HealthUrl::of(relay) {
        Ok(at) => at,
        Err(e) => return failed(io, &format!("healthz: {e}")),
    };
    let health = match timeout_at(deadline, health(&at, net)).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return failed(io, &format!("healthz: {e}")),
        Err(_) => return failed(io, &format!("healthz: {}", at.failed(&DEADLINE))),
    };
    let _ = writeln!(
        io.out,
        "ok: healthz {} in {} ms",
        sanitize(&health.version),
        start.elapsed().as_millis()
    );
    let mut code = 0;
    if let Some(end) = health.not_after {
        let days = (end - chrono::Utc::now().timestamp()) / DAY_SECS;
        let date = chrono::DateTime::from_timestamp(end, 0)
            .map_or_else(|| end.to_string(), |d| d.format("%Y-%m-%d").to_string());
        if days < min_days {
            code = failed(
                io,
                &format!(
                    "the certificate expires in {days} days ({date}); renewal is overdue, see the relay's journal"
                ),
            );
        } else {
            let _ = writeln!(io.out, "ok: certificate valid until {date} ({days} days)");
        }
    }
    match round_trip(relay, deadline, net, io).await {
        Ok(()) => code,
        Err(e) => failed(io, &e),
    }
}

fn failed(io: &mut Io<'_>, why: &str) -> i32 {
    let _ = writeln!(io.err, "FAIL: {why}");
    1
}

/// A healthy relay's answer.
struct Health {
    version: String,
    /// When the served certificate ends (Unix seconds); none for plain http.
    not_after: Option<i64>,
}

/// Where a relay answers `/healthz`.
struct HealthUrl {
    tls: bool,
    /// `host[:port]` as the relay URL has it, without user information.
    authority: String,
    /// The host to dial, an IPv6 address without its brackets.
    host: String,
    port: u16,
}

impl HealthUrl {
    fn of(relay: &str) -> Result<HealthUrl, String> {
        let uri: hyper::Uri = relay.parse().map_err(|e| format!("{e}"))?;
        let tls = matches!(uri.scheme_str(), Some("https" | "wss"));
        let authority = uri.authority().ok_or("the URL has no host")?;
        let host = authority.host();
        Ok(HealthUrl {
            tls,
            authority: authority
                .as_str()
                .rsplit('@')
                .next()
                .unwrap_or_default()
                .to_owned(),
            host: host
                .strip_prefix('[')
                .and_then(|h| h.strip_suffix(']'))
                .unwrap_or(host)
                .to_owned(),
            port: authority.port_u16().unwrap_or(if tls { 443 } else { 80 }),
        })
    }

    fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}/healthz", self.authority)
    }

    /// Go's text for a request that got no answer (`url.Error`).
    fn failed(&self, e: &dyn std::fmt::Display) -> String {
        format!("Get {}: {e}", go_quote(self.url().as_bytes()))
    }
}

/// `checkHealth`: `GET /healthz` and the served certificate's end.
async fn health(at: &HealthUrl, net: &NetEnv) -> Result<Health, String> {
    let failed = |e: &dyn std::fmt::Display| at.failed(e);
    let tcp = TcpStream::connect((at.host.as_str(), at.port))
        .await
        .map_err(|e| failed(&e))?;
    let (answer, not_after) = if at.tls {
        let name =
            rustls::pki_types::ServerName::try_from(at.host.clone()).map_err(|e| failed(&e))?;
        let stream = tokio_rustls::TlsConnector::from(Arc::clone(&net.tls))
            .connect(name, tcp)
            .await
            .map_err(|e| failed(&e))?;
        let leaf = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(<[_]>::first);
        let end = leaf
            .map(|leaf| x509_parser::parse_x509_certificate(leaf))
            .transpose()
            .map_err(|e| failed(&e))?
            .map(|(_, cert)| cert.validity().not_after.timestamp());
        (get(stream, &at.authority).await, end)
    } else {
        (get(tcp, &at.authority).await, None)
    };
    let (status, body) = answer.map_err(|e| failed(&e))?;
    let version = (status == 200).then(|| healthy(&body)).flatten();
    let version = version.ok_or_else(|| {
        format!(
            "{} answered HTTP {status} without {{\"ok\":true}}",
            at.url()
        )
    })?;
    Ok(Health { version, not_after })
}

/// Whether `body` holds a whole JSON value, or can never become one.
fn whole_value(body: &[u8]) -> bool {
    match serde_json::Deserializer::from_slice(body)
        .into_iter::<serde::de::IgnoredAny>()
        .next()
    {
        None => false,
        Some(Ok(_)) => true,
        Some(Err(e)) => !e.is_eof(),
    }
}

/// The version of a `/healthz` body that says `"ok":true`; what follows its JSON value is ignored, as by Go's decoder.
fn healthy(body: &[u8]) -> Option<String> {
    let mut values = serde_json::Deserializer::from_slice(body).into_iter::<serde_json::Value>();
    let v = values.next()?.ok()?;
    let version = match v.get("version") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    (v.get("ok")? == &serde_json::Value::Bool(true)).then_some(version)
}

/// One `GET /healthz` on `stream`: the status and, of a 200, its body up to the end of its first JSON value, at most
/// [HEALTH_CAP] bytes. A relay that keeps the body open does not hold the check, as with Go's decoder.
async fn get<S>(stream: S, authority: &str) -> Result<(u16, Vec<u8>), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| e.to_string())?;
    tokio::spawn(conn);
    let request = hyper::Request::get("/healthz")
        .header(hyper::header::HOST, authority)
        .body(Empty::<Bytes>::new())
        .map_err(|e| e.to_string())?;
    let answer = send
        .send_request(request)
        .await
        .map_err(|e| e.to_string())?;
    let (status, mut body) = (answer.status().as_u16(), answer.into_body());
    let mut got = Vec::new();
    while status == 200
        && got.len() < HEALTH_CAP
        && !whole_value(&got)
        && let Some(frame) = body.frame().await
    {
        // a body that breaks off is judged by what came, as Go's decoder does
        let Ok(frame) = frame else { break };
        if let Some(data) = frame.data_ref() {
            got.extend_from_slice(data);
        }
    }
    got.truncate(HEALTH_CAP);
    Ok((status, got))
}

/// `checkIdentity`: the node the check uplinks as, and this check's hold on it: a second check on the machine waits for the
/// hold, since its uplink would replace this one's.
async fn check_node(
    home: &Home,
    deadline: tokio::time::Instant,
) -> Result<(Arc<PenIdentity>, LockGuard), String> {
    let dir = home.path("relay-check");
    let node = Home::open_dir(home.channel(), &dir).map_err(|e| {
        format!(
            "the check keeps its node in {}, which must be writable: {e}",
            dir.display()
        )
    })?;
    // Its own lock file: the node's lock guards single writes and is taken inside ensure_identity.
    let hold = Home::open_dir(home.channel(), &dir.join("hold")).map_err(|e| e.to_string())?;
    // Both locks block in the kernel, so they are taken on a thread and --timeout ends the wait. When it did, sending
    // fails and the hold is dropped with the answer, should the thread still get it.
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let got = hold.lock().and_then(|held| {
            let (id, _) = node.ensure_identity()?;
            Ok((Arc::new(id), held))
        });
        let _ = tx.send(got);
    });
    match timeout_at(deadline, rx).await {
        Ok(Ok(got)) => got.map_err(|e| e.to_string()),
        Ok(Err(_)) => Err("the check node could not be read".into()),
        Err(_) => Err("another goat2-pen relay check on this machine held the check node, or its keys, until --timeout".into()),
    }
}

/// `checkRoundTrip`: uplinks the check node, opens a client session to it and moves 64 KiB each way.
async fn round_trip(
    relay: &str,
    deadline: tokio::time::Instant,
    net: &NetEnv,
    io: &mut Io<'_>,
) -> Result<(), String> {
    // The node's own folder first, so its channel record applies to the check's folders below it.
    let home = (io.open)()?;
    let (id, _held) = check_node(&home, deadline).await?;
    let (ready, stop) = (Cancel::new(), CancelOnDrop(Cancel::new()));
    let on_state = {
        let ready = ready.clone();
        move |on: bool| {
            if on {
                ready.cancel();
            }
        }
    };
    let up = Uplink::new(
        relay,
        Arc::clone(&id),
        net.clone(),
        UplinkOptions {
            on_state: Some(Arc::new(on_state)),
            ..UplinkOptions::default()
        },
    );
    let start = Instant::now();
    let (running, ends) = (Arc::clone(&up), stop.0.clone());
    tokio::spawn(async move { running.run(&ends).await });
    timeout_at(deadline, ready.cancelled())
        .await
        .map_err(|_| "the check node could not authenticate its uplink in time")?;
    let uplinked = start.elapsed();
    let start = Instant::now();
    timeout_at(deadline, session(relay, &id.node_id(), &up, net))
        .await
        .map_err(|_| "the relay stopped moving data before --timeout")??;
    let _ = writeln!(
        io.out,
        "ok: the check node uplinked in {} ms; 64 KiB each way through the relay in {} ms",
        uplinked.as_millis(),
        start.elapsed().as_millis()
    );
    Ok(())
}

/// Ends the uplink when the round trip is over, however it ended.
struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Why one attempt at a session failed; a `code` other than 0 is a close by the relay or the peer.
struct Ended {
    code: u16,
    why: String,
}

impl Ended {
    fn at(step: &'static str) -> impl Fn(LinkError) -> Ended {
        move |e| Ended {
            code: e.code(),
            why: format!("{step}: {e}"),
        }
    }
}

/// `checkSession`. The relay confirms nothing when an uplink authenticates, so until it has taken this uplink a client reaches
/// the uplink it replaces, which closes the session 4404 once replaced, or no uplink (4404). A session that ends before the
/// node side has answered is opened again, within --timeout.
async fn session(relay: &str, node_id: &str, up: &Uplink, net: &NetEnv) -> Result<(), String> {
    let mut attempt = 1u32;
    let (node, client) = loop {
        match open_session(relay, node_id, up, net, attempt).await {
            Ok(pair) => break pair,
            Err(e) if e.code == 0 => return Err(e.why),
            Err(_) => {}
        }
        let wait = Duration::from_millis(100) * attempt;
        tokio::time::sleep(wait.min(Duration::from_secs(1))).await;
        attempt += 1;
    };
    let moved = async {
        exchange(&client, &node)
            .await
            .map_err(|e| format!("client to node: {e}"))?;
        exchange(&node, &client)
            .await
            .map_err(|e| format!("node to client: {e}"))
    }
    .await;
    node.close(close_code::NORMAL).await;
    client.close(close_code::NORMAL).await;
    moved
}

/// `openCheckSession`: dials the check node as a client and waits for the node side to accept this attempt's session and
/// answer it: (node, client).
async fn open_session(
    relay: &str,
    node_id: &str,
    up: &Uplink,
    net: &NetEnv,
    attempt: u32,
) -> Result<(BoxConn, BoxConn), Ended> {
    // A check is a few bytes of the operator's own: control, so a metering relay never charges it.
    let opts = DialOptions {
        control: true,
        ..DialOptions::default()
    };
    let client = dial(net, relay, node_id, &opts)
        .await
        .map_err(Ended::at("client dial"))?;
    let hello = format!("goat2-pen relay check {attempt}");
    if let Err(e) = client.send(hello.as_bytes()).await {
        client.close(close_code::NORMAL).await;
        return Err(Ended::at("client send")(e));
    }
    let accept = async {
        loop {
            let Some(node) = up.accept().await else {
                return std::future::pending().await;
            };
            // A session of an earlier attempt can still arrive; only this attempt's counts.
            if node.recv().await.is_ok_and(|got| got == hello.as_bytes())
                && node.send(b"ready").await.is_ok()
            {
                return node;
            }
            node.close(close_code::NORMAL).await;
        }
    };
    tokio::pin!(accept);
    let answer = {
        let client = client.clone();
        async move { client.recv().await }
    };
    tokio::pin!(answer);
    let mut node: Option<BoxConn> = None;
    let got = loop {
        tokio::select! {
            n = &mut accept, if node.is_none() => node = Some(n),
            got = &mut answer => break got,
        }
    };
    let ended = match got {
        Ok(got) if got == b"ready" => {
            let node = match node {
                Some(n) => n,
                None => accept.await,
            };
            return Ok((node, client));
        }
        Ok(got) => Ended {
            code: 0,
            why: format!(
                "client: the client got {} instead of the node's answer",
                go_quote(&got)
            ),
        },
        Err(e) => Ended::at("client")(e),
    };
    client.close(close_code::NORMAL).await;
    if let Some(node) = node {
        node.close(close_code::NORMAL).await;
    }
    Err(ended)
}

/// `exchange`: sends [CHUNKS] random messages from one end and reads them back at the other.
async fn exchange(from: &BoxConn, to: &BoxConn) -> Result<(), String> {
    let mut sent = vec![[0u8; CHUNK]; CHUNKS];
    for message in &mut sent {
        fill_random(message).map_err(|e| e.to_string())?;
        from.send(message).await.map_err(|e| e.to_string())?;
    }
    for (i, message) in sent.iter().enumerate() {
        if to.recv().await.map_err(|e| e.to_string())? != message {
            return Err(format!("message {i} arrived changed"));
        }
    }
    Ok(())
}
