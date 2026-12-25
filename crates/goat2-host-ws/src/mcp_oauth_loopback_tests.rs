//! The per-sign-in loopback listeners: caps, the answer's `state`, teardown on every way out, the
//! browser hold, the page and the logs. A browser is a raw HTTP/1.1 client; timed cases run on a
//! paused clock (in-memory streams where a request is in flight, so time only moves when idle).

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;

use async_trait::async_trait;
use goat2_contracts::{
    MCP_OAUTH_REMOTE_LOGIN_PATH, McpOAuthLoginRequest, McpOAuthLoginResponse,
    McpOAuthStatusResponse, is_loopback_callback_uri,
};
use goat2_host_ports::mcp_oauth::{McpOAuthApi, McpOAuthCallback};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;

use super::*;
use crate::http_guard::{HttpGuard, HttpGuardConfig};
use crate::mcp_oauth_loopback_socket::{PREFERRED_PORT_RECLAIM_BACKOFF_MS, bind_both};
use crate::mcp_oauth_relay::{RelayAnswer, RelayFailure};

const STATE: &str = "STATE-CANARY-7f3a9c1e5b2d4f6a8c0e1b3d5f7a9c1e";

/// The owner: records every answer handed to it, says so, waits for `gate` when there is one,
/// then answers `status` / `body`.
struct Owner {
    bodies: Mutex<Vec<McpOAuthPeerCompleteRequest>>,
    called: Notify,
    gate: Option<Notify>,
    status: StatusCode,
    body: String,
}

impl Owner {
    fn signs_in(server: &str) -> Arc<Self> {
        Self::answering(StatusCode::OK, serde_json::json!({ "server": server }))
    }

    fn answering(status: StatusCode, body: serde_json::Value) -> Arc<Self> {
        Arc::new(Self {
            bodies: Mutex::default(),
            called: Notify::new(),
            gate: None,
            status,
            body: body.to_string(),
        })
    }

    fn gated(server: &str) -> Arc<Self> {
        Arc::new(Self {
            gate: Some(Notify::new()),
            ..Arc::into_inner(Self::signs_in(server)).unwrap()
        })
    }

    fn codes(&self) -> Vec<Option<String>> {
        self.bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b.code.clone())
            .collect()
    }
}

#[async_trait]
impl McpOAuthRelay for Owner {
    fn is_this_machine(&self, _machine: &str) -> bool {
        false
    }
    async fn call(
        &self,
        _machine: &str,
        _method: &'static str,
        path: &'static str,
        body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        assert_eq!(path, MCP_OAUTH_PEER_COMPLETE_PATH);
        let body = serde_json::from_slice(&body.unwrap()).unwrap();
        self.bodies.lock().unwrap().push(body);
        self.called.notify_one();
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        Ok(RelayAnswer {
            status: self.status,
            json: true,
            body: self.body.clone().into_bytes(),
        })
    }
}

/// An owner that never answers.
struct Silent;

#[async_trait]
impl McpOAuthRelay for Silent {
    fn is_this_machine(&self, _machine: &str) -> bool {
        false
    }
    async fn call(
        &self,
        _machine: &str,
        _method: &'static str,
        _path: &'static str,
        _body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        std::future::pending().await
    }
}

/// An owner call that fails without an answer: the task handling it panics.
struct Crashing;

#[async_trait]
impl McpOAuthRelay for Crashing {
    fn is_this_machine(&self, _machine: &str) -> bool {
        false
    }
    async fn call(
        &self,
        _machine: &str,
        _method: &'static str,
        _path: &'static str,
        _body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        panic!("the test owner fails without an answer");
    }
}

fn port_of(listener: &Reservation) -> u16 {
    url::Url::parse(&listener.redirect_uri())
        .unwrap()
        .port()
        .unwrap()
}

/// A listener for `server` on `machine` waiting for [STATE]; its port.
async fn armed(
    listeners: &LoopbackListeners,
    machine: &str,
    server: &str,
    relay: Arc<dyn McpOAuthRelay>,
) -> u16 {
    let listener = listeners.reserve(machine, server).await.unwrap();
    let port = port_of(&listener);
    assert!(listener.arm(STATE.into(), MAX_LISTENER_TTL, relay));
    port
}

/// The addresses a reserved listener's sockets are bound to.
fn bound_addrs(listeners: &LoopbackListeners, listener: &Reservation) -> Vec<SocketAddr> {
    let registry = listeners.shared.lock();
    match &registry.slots[&listener.id].held {
        Held::Reserved(Some(sockets)) => sockets.each().map(|s| s.local_addr().unwrap()).collect(),
        _ => panic!("the reservation holds no socket"),
    }
}

fn navigation(port: u16, path_and_query: &str) -> String {
    format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept-Language: en\r\nSec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n"
    )
}

fn callback(port: u16, query: &str) -> String {
    navigation(port, &format!("{MCP_OAUTH_CALLBACK_PATH}?{query}"))
}

#[derive(Debug)]
struct Answer {
    status: u16,
    /// Lowercased header lines.
    head: String,
    body: String,
}

async fn read_answer<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<Answer> {
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("no response head"))?;
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| std::io::Error::other("no status"))?;
    Ok(Answer {
        status,
        head: head.to_ascii_lowercase(),
        body: body.to_owned(),
    })
}

async fn exchange(port: u16, request: &str) -> std::io::Result<Answer> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(request.as_bytes()).await?;
    read_answer(&mut stream).await
}

async fn refused(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).await.is_err()
}

/// Confirms a closed listener's port now refuses connections. Retries briefly on unexpected
/// connect success because a sibling test in the same process (e.g., spawning `git`) can hold a
/// `SOCK_CLOEXEC` copy of the closed listener fd between `fork()` and `execve()`, keeping the
/// kernel listen socket alive for a few milliseconds. Uses real wall-clock backoff via
/// `spawn_blocking` so it also works under `#[tokio::test(start_paused = true)]`.
async fn wait_refused(port: u16) -> bool {
    if refused(port).await {
        return true;
    }
    for &delay_ms in &[0_u64, 1, 2, 5, 10, 20, 30, 50, 100, 150, 200] {
        if delay_ms == 0 {
            tokio::task::yield_now().await;
        } else {
            let _ = tokio::task::spawn_blocking(move || {
                // discipline-allow: test-fixed-sleep bounded wall-clock backoff for OS fork/execve SOCK_CLOEXEC fd release in sibling tests, also under start_paused = true
                std::thread::sleep(Duration::from_millis(delay_ms));
            })
            .await;
        }
        if refused(port).await {
            return true;
        }
    }
    false
}

/// Each listener listens on loopback addresses alone; 8 wait for one machine and 32 in all, a newer sign-in
/// of the same server replaces its listener instead of taking a slot, and a listener given back
/// unarmed frees its slot and closes its socket at once.
#[tokio::test]
async fn listeners_bind_loopback_only_and_are_capped_per_machine_and_in_total() {
    let listeners = LoopbackListeners::default();
    let mut held = Vec::new();
    for i in 0..MAX_PER_MACHINE {
        let listener = listeners.reserve("cap2", &format!("s{i}")).await.unwrap();
        let addrs = bound_addrs(&listeners, &listener);
        assert_eq!(addrs[0].ip(), std::net::IpAddr::from(Ipv4Addr::LOCALHOST));
        for addr in addrs {
            assert!(addr.ip().is_loopback(), "{addr}");
            assert_eq!(addr.port(), port_of(&listener));
        }
        assert!(is_loopback_callback_uri(&listener.redirect_uri()));
        held.push(listener);
    }
    assert_eq!(
        listeners.reserve("cap2", "s8").await.err(),
        Some(ListenerRefusal::Full)
    );
    // The replaced reservation going away later changes nothing.
    held.push(listeners.reserve("cap2", "s0").await.unwrap());
    assert_eq!(listeners.open_count(), MAX_PER_MACHINE);
    held.remove(0);
    assert_eq!(listeners.open_count(), MAX_PER_MACHINE);

    for machine in ["cap3", "cap4", "cap5"] {
        for i in 0..MAX_PER_MACHINE {
            held.push(listeners.reserve(machine, &format!("s{i}")).await.unwrap());
        }
    }
    assert_eq!(listeners.open_count(), MAX_TOTAL);
    assert_eq!(
        listeners.reserve("cap6", "s0").await.err(),
        Some(ListenerRefusal::Full)
    );
    let given_back = held.pop().unwrap();
    let given_back_port = port_of(&given_back);
    drop(given_back);
    assert_eq!(listeners.open_count(), MAX_TOTAL - 1);
    assert!(wait_refused(given_back_port).await);
    assert!(listeners.reserve("cap6", "s0").await.is_ok());
}

/// Nobody answers: the listener closes when its sign-in expires (never later than
/// [MAX_LISTENER_TTL], whatever the owner said), with its socket and timer.
#[tokio::test(start_paused = true)]
async fn an_unanswered_listener_closes_when_its_sign_in_expires() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let listener = listeners.reserve("ttl", "linear").await.unwrap();
    let port = port_of(&listener);
    assert!(listener.arm(STATE.into(), Duration::from_secs(3600), owner.clone()));
    let mut live = listeners.live();
    assert_eq!(*live.borrow_and_update(), 1);
    let start = tokio::time::Instant::now();
    live.wait_for(|n| *n == 0).await.unwrap();
    let waited = start.elapsed();
    assert!(waited >= MAX_LISTENER_TTL, "{waited:?}");
    assert!(waited < Duration::from_secs(3600), "{waited:?}");
    assert_eq!(listeners.open_count(), 0);
    assert!(wait_refused(port).await);
    assert!(owner.codes().is_empty());
}

/// A sign-out or a newer sign-in of the same server closes the waiting listener (its socket is gone
/// when the call returns) and every connection it holds.
#[tokio::test]
async fn a_sign_out_or_a_newer_sign_in_closes_the_waiting_listener_and_its_connections() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let port = armed(&listeners, "cancel", "linear", owner.clone()).await;
    let mut live = listeners.live();
    // A browser connection that has not sent its request yet.
    let mut idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    live.wait_for(|n| *n == 2).await.unwrap();

    listeners.cancel("cancel", "linear").await;
    assert_eq!(listeners.open_count(), 0);
    assert!(wait_refused(port).await);
    live.wait_for(|n| *n == 0).await.unwrap();
    let mut rest = Vec::new();
    assert!(matches!(idle.read_to_end(&mut rest).await, Ok(0) | Err(_)));

    armed(&listeners, "cancel", "notion", owner.clone()).await;
    live.wait_for(|n| *n == 1).await.unwrap();
    let newer = listeners.reserve("cancel", "notion").await.unwrap();
    // The older listener's task is gone when the newer sign-in has its socket.
    assert_eq!(*live.borrow(), 0);
    assert_eq!(listeners.open_count(), 1);
    drop(newer);
    assert_eq!(listeners.open_count(), 0);
    assert!(owner.codes().is_empty());
}

/// A sign-in request that goes away while it waits for the listener it replaces to close (the
/// Settings window reloads, its fetch is aborted) leaves no slot behind to count against the caps.
#[tokio::test]
async fn a_sign_in_dropped_while_replacing_leaves_no_slot() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    armed(&listeners, "dropped", "linear", owner.clone()).await;
    let mut retry = Box::pin(listeners.reserve("dropped", "linear"));
    // One poll: the retry has taken the slot of the listener it replaces and waits for its task.
    tokio::select! {
        biased;
        _ = &mut retry => panic!("the replaced listener's task closed before it was polled"),
        () = std::future::ready(()) => {}
    }
    drop(retry);
    assert_eq!(listeners.open_count(), 0);
    assert!(owner.codes().is_empty());
}

/// Dropping the registry (the host's router state holds it; a process exit closes everything too)
/// takes every listener and connection with it.
#[tokio::test]
async fn dropping_the_listener_registry_closes_every_listener_and_connection() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let first = armed(&listeners, "drop", "linear", owner.clone()).await;
    let second = armed(&listeners, "drop", "notion", owner.clone()).await;
    let mut live = listeners.live();
    let mut idle = TcpStream::connect(("127.0.0.1", first)).await.unwrap();
    live.wait_for(|n| *n == 3).await.unwrap();

    drop(listeners);
    let _ = live.wait_for(|n| *n == 0).await;
    assert_eq!(*live.borrow(), 0);
    let mut rest = Vec::new();
    assert!(matches!(idle.read_to_end(&mut rest).await, Ok(0) | Err(_)));
    assert!(wait_refused(first).await && wait_refused(second).await);
    assert!(owner.codes().is_empty());
}

/// A sign-in replaced (a newer one of the same server) or signed out while its owner was starting
/// it is not armed: its listener is closed and its link must not be opened.
#[tokio::test]
async fn a_sign_in_replaced_or_signed_out_before_it_is_armed_stays_closed() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let older = listeners.reserve("unarmed", "linear").await.unwrap();
    let newer = listeners.reserve("unarmed", "linear").await.unwrap();
    assert!(!older.arm(STATE.into(), MAX_LISTENER_TTL, owner.clone()));
    assert_eq!(listeners.open_count(), 1);
    let newer_port = port_of(&newer);
    assert!(newer.arm(STATE.into(), MAX_LISTENER_TTL, owner.clone()));
    assert!(!refused(newer_port).await);

    let signed_out = listeners.reserve("unarmed", "notion").await.unwrap();
    let signed_out_port = port_of(&signed_out);
    listeners.cancel("unarmed", "notion").await;
    assert!(wait_refused(signed_out_port).await);
    assert!(!signed_out.arm(STATE.into(), MAX_LISTENER_TTL, owner.clone()));
    assert_eq!(listeners.open_count(), 1);
}

/// A server's sign-ins from this machine return to the same port each time when it is free (the
/// owner then reuses its client registration), and to a port the system picks when it is taken.
#[tokio::test]
async fn a_server_gets_its_preferred_port_when_free_and_another_when_taken() {
    const MACHINE: &str = "m-preferred-port";
    const SERVER: &str = "preferred-port-server";
    let preferred = preferred_port(MACHINE, SERVER);
    assert_eq!(preferred, preferred_port(MACHINE, SERVER));
    assert!(preferred >= 49152, "{preferred}");
    assert_ne!(preferred, preferred_port(MACHINE, "another-server"));

    // Bind-and-hold rather than bind-drop-rebind: a sibling test forking a child between drop and
    // rebind would keep the dropped blocker's SOCK_CLOEXEC fd open until execve.
    let first = LoopbackListeners::default();
    let free = first.reserve(MACHINE, SERVER).await.unwrap();
    assert!(is_loopback_callback_uri(&free.redirect_uri()));
    let free_port = port_of(&free);
    if free_port != preferred {
        // Another program on this host already holds `preferred`; confirm it is actually occupied
        // so a regression that stopped trying `preferred` cannot pass silently.
        assert!(
            std::net::TcpListener::bind(("127.0.0.1", preferred)).is_err(),
            "preferred port {preferred} was free but reserve picked {free_port}"
        );
    }

    // While `free` (or the external holder) occupies `preferred`, a second independent registry
    // must get another loopback port, never `preferred` and never `free_port`.
    let second = LoopbackListeners::default();
    let taken = second.reserve(MACHINE, SERVER).await.unwrap();
    assert_ne!(port_of(&taken), preferred);
    assert_ne!(port_of(&taken), free_port);
    assert!(is_loopback_callback_uri(&taken.redirect_uri()));
}

/// Signing in again while a sign-in waits replaces it and gets the same port back every time, on a
/// runtime with several workers (where an aborted task's socket closes later on another thread),
/// whether the waiting one was armed (its owner answered) or still a live reservation (its owner
/// call still running); the replaced sign-in never reaches the owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retried_sign_in_gets_the_same_port_back() {
    const MACHINE: &str = "m-retry";
    const SERVER: &str = "retry-server";
    let preferred = preferred_port(MACHINE, SERVER);
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let first = armed(&listeners, MACHINE, SERVER, owner.clone()).await;
    // Another program on this machine may hold the preferred port before or mid-loop (preferred
    // ports overlap the Linux ephemeral range); if so, confirm an external process actually holds
    // it and keep verifying replacement and open_count on every round.
    let mut still_preferred = first == preferred;
    let mut waiting: Option<Reservation> = None;
    for round in 0..40 {
        let again = listeners.reserve(MACHINE, SERVER).await.unwrap();
        // The replaced live reservation going away now changes nothing for the newer one.
        drop(waiting.take());
        if still_preferred && port_of(&again) != preferred {
            assert!(
                std::net::TcpListener::bind(("127.0.0.1", preferred)).is_err(),
                "round {round}: preferred port {preferred} was free after replacement, got {}",
                port_of(&again)
            );
            still_preferred = false;
        }
        assert!(is_loopback_callback_uri(&again.redirect_uri()));
        assert_eq!(listeners.open_count(), 1, "round {round}");
        if round % 2 == 0 {
            assert!(again.arm(STATE.into(), MAX_LISTENER_TTL, owner.clone()));
        } else {
            waiting = Some(again);
        }
    }
    drop(waiting);
    assert!(owner.codes().is_empty());
}

/// When replacing our own listener that held `preferred`, a transient `AddrInUse` (e.g. a sibling
/// thread's forked child holding a `SOCK_CLOEXEC` copy of the old listener fd until `execve()`)
/// is retried within the bounded backoff window and reclaims `preferred`.
#[tokio::test(start_paused = true)]
async fn replaced_listener_retries_transient_addr_in_use_and_reclaims_preferred_port() {
    let mut attempts = Vec::new();
    let (port, ()) = bind_preferred_or_ephemeral(55252, true, |p| {
        attempts.push(p);
        if p == 55252 && attempts.len() < 4 {
            Err(std::io::Error::from(std::io::ErrorKind::AddrInUse))
        } else {
            Ok((p, ()))
        }
    })
    .await
    .unwrap();
    assert_eq!(port, 55252);
    assert_eq!(attempts, vec![55252, 55252, 55252, 55252]);
}

/// When no prior listener owned `preferred`, an occupied preferred port falls back immediately to
/// an ephemeral port without waiting.
#[tokio::test(start_paused = true)]
async fn unreplaced_listener_falls_back_immediately_when_preferred_port_is_taken() {
    let mut attempts = Vec::new();
    let (port, ()) = bind_preferred_or_ephemeral(55252, false, |p| {
        attempts.push(p);
        if p == 55252 {
            Err(std::io::Error::from(std::io::ErrorKind::AddrInUse))
        } else {
            Ok((41234, ()))
        }
    })
    .await
    .unwrap();
    assert_eq!(port, 41234);
    assert_eq!(attempts, vec![55252, 0]);
}

/// If another process genuinely steals `preferred` and keeps it past the bounded reclaim window,
/// replacement falls back cleanly to an ephemeral port instead of hanging or failing.
#[tokio::test(start_paused = true)]
async fn replaced_listener_falls_back_to_ephemeral_port_if_preferred_stays_taken() {
    let mut attempts = Vec::new();
    let (port, ()) = bind_preferred_or_ephemeral(55252, true, |p| {
        attempts.push(p);
        if p == 55252 {
            Err(std::io::Error::from(std::io::ErrorKind::AddrInUse))
        } else {
            Ok((41235, ()))
        }
    })
    .await
    .unwrap();
    assert_eq!(port, 41235);
    assert_eq!(attempts.last(), Some(&0));
    assert_eq!(attempts.len(), PREFERRED_PORT_RECLAIM_BACKOFF_MS.len() + 2);
}

fn has_ipv6_loopback() -> bool {
    std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok()
}

async fn exchange_v6(port: u16, request: &str) -> Answer {
    let mut stream = TcpStream::connect((Ipv6Addr::LOCALHOST, port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    read_answer(&mut stream).await.unwrap()
}

/// Both addresses answer, each for its own `Host` only.
#[tokio::test]
async fn the_callback_is_answered_on_both_loopback_addresses_under_their_own_host() {
    if !has_ipv6_loopback() {
        return;
    }
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let port = armed(&listeners, "dual", "linear", owner.clone()).await;
    let v4 = callback(port, &format!("state={STATE}&code=c"));
    let as_host = |host: &str| v4.replace("Host: 127.0.0.1:", &format!("Host: {host}:"));
    for host in [
        "127.0.0.1",
        "localhost",
        "[::]",
        "[::ffff:127.0.0.1]",
        "evil.example",
    ] {
        let answer = exchange_v6(port, &as_host(host)).await;
        assert_eq!(answer.status, 400, "{host} on [::1]");
    }
    for host in ["[::1]", "localhost", "0.0.0.0", "[::ffff:127.0.0.1]"] {
        let answer = exchange(port, &as_host(host)).await.unwrap();
        assert_eq!(answer.status, 400, "{host} on 127.0.0.1");
    }
    assert!(owner.codes().is_empty());
    let answer = exchange_v6(port, &as_host("[::1]")).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(owner.codes(), [Some("c".to_owned())]);
    // One answer closes both.
    assert!(wait_refused(port).await);
    assert!(
        TcpStream::connect((Ipv6Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}

/// `[::1]` missing or taken leaves 127.0.0.1; `[::1]` alone only where 127.0.0.1 does not exist; a port in use or a refused
/// permission on 127.0.0.1 never moves the redirect to `[::1]`.
#[test]
fn ipv6_alone_is_used_only_without_an_ipv4_loopback() {
    use std::io::{Error, ErrorKind};
    let bind = |v4: Option<ErrorKind>, v6: Option<ErrorKind>| {
        let mut asked = Vec::new();
        let bound = bind_both(4100, |ip, port| {
            asked.push(ip);
            assert!(ip.is_loopback());
            match if ip.is_ipv4() { v4 } else { v6 } {
                Some(kind) => Err(Error::from(kind)),
                None => Ok((port, ip)),
            }
        });
        (
            bound.map(|(_, s)| (s.redirect_host(), s.each().count())),
            asked.len(),
        )
    };
    let ok = |r: Result<(LoopbackHost, usize), Error>| r.unwrap();
    assert_eq!(ok(bind(None, None).0), (LoopbackHost::V4, 2));
    for kind in [ErrorKind::AddrInUse, ErrorKind::AddrNotAvailable] {
        assert_eq!(ok(bind(None, Some(kind)).0), (LoopbackHost::V4, 1));
    }
    assert_eq!(
        ok(bind(Some(ErrorKind::AddrNotAvailable), None).0),
        (LoopbackHost::V6, 1)
    );
    for kind in [ErrorKind::AddrInUse, ErrorKind::PermissionDenied] {
        let (bound, asked) = bind(Some(kind), None);
        assert_eq!(bound.unwrap_err().kind(), kind);
        assert_eq!(asked, 1);
    }
    assert!(is_loopback_callback_uri(&format!(
        "http://{}:4100{MCP_OAUTH_CALLBACK_PATH}",
        LoopbackHost::V6.literal()
    )));
}

/// A missing, different or repeated `state`, and a request that is not the browser's navigation to
/// this listener, gets an error page and reaches nobody. The matching answer is handed over once:
/// a replay while the owner is still exchanging the code finds it taken.
#[tokio::test]
async fn only_the_one_matching_answer_is_relayed_and_only_once() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::gated("linear");
    let port = armed(&listeners, "once", "linear", owner.clone()).await;
    let same_length = "X".repeat(STATE.len());
    let other_host =
        callback(port, &format!("state={STATE}&code=c")).replace("127.0.0.1:", "localhost:");
    let refusals: Vec<(String, u16)> = vec![
        (callback(port, "code=no-state"), 400),
        (callback(port, "state=wrong&code=c"), 400),
        (callback(port, &format!("state={same_length}&code=c")), 400),
        (
            callback(port, &format!("state={STATE}&state={STATE}&code=c")),
            400,
        ),
        (callback(port, &format!("state={STATE}&code=c&code=d")), 400),
        (other_host, 400),
        (
            callback(port, &format!("state={STATE}&code=c")).replace(
                "Connection: close",
                "Origin: https://evil.example\r\nConnection: close",
            ),
            403,
        ),
        (
            callback(port, &format!("state={STATE}&code=c")).replace("navigate", "cors"),
            403,
        ),
        (
            callback(port, &format!("state={STATE}&code=c"))
                .replace("Dest: document", "Dest: image"),
            403,
        ),
        (
            callback(port, &format!("state={STATE}&code=c")).replacen("GET", "POST", 1),
            405,
        ),
        (
            navigation(port, &format!("/elsewhere?state={STATE}&code=c")),
            404,
        ),
    ];
    for (request, status) in &refusals {
        let answer = exchange(port, request).await.unwrap();
        assert_eq!(answer.status, *status, "{request}");
        assert!(answer.body.contains("Sign-in didn"), "{request}");
    }
    assert!(owner.codes().is_empty());

    let first_request = callback(port, &format!("state={STATE}&code=first&iss=x"));
    let first = tokio::spawn(async move { exchange(port, &first_request).await });
    owner.called.notified().await;
    let replay = exchange(port, &callback(port, &format!("state={STATE}&code=again")))
        .await
        .unwrap();
    assert_eq!(replay.status, 400);
    owner.gate.as_ref().unwrap().notify_one();
    let first = first.await.unwrap().unwrap();
    assert_eq!(first.status, 200, "{}", first.body);
    assert!(
        first.body.contains("<h1>Signed in</h1>") && first.body.contains("<strong>linear</strong>")
    );
    assert_eq!(owner.codes(), [Some("first".to_owned())]);
    let handed = owner.bodies.lock().unwrap()[0].clone();
    assert_eq!(handed.state.as_deref(), Some(STATE));
    assert_eq!(handed.iss.as_deref(), Some("x"));

    let mut live = listeners.live();
    live.wait_for(|n| *n == 0).await.unwrap();
    assert_eq!(listeners.open_count(), 0);
    assert!(wait_refused(port).await);
}

/// Refused requests of any kind and number (a wrong state, another path, a script's preflight, an
/// image) never end the waiting sign-in, and nothing of them reaches the owner: the browser's
/// answer still finishes it afterwards.
#[tokio::test]
async fn stray_requests_never_end_a_waiting_sign_in() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let port = armed(&listeners, "refused", "linear", owner.clone()).await;
    let strays = [
        (callback(port, "state=guess&code=c"), 400),
        (navigation(port, "/favicon.ico"), 404),
        (
            callback(port, "state=guess").replacen("GET", "OPTIONS", 1),
            405,
        ),
        (
            callback(port, "state=guess").replace("Dest: document", "Dest: image"),
            403,
        ),
    ];
    for round in 0..10 {
        for (request, status) in &strays {
            let answer = exchange(port, request).await.unwrap();
            assert_eq!(answer.status, *status, "round {round}: {request}");
        }
    }
    assert!(owner.codes().is_empty());
    let page = exchange(port, &callback(port, &format!("state={STATE}&code=late")))
        .await
        .unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(owner.codes(), [Some("late".to_owned())]);
}

/// Connections that never send a request cannot keep the browser out: when the listener is full,
/// the oldest of them makes room for the browser's answer.
#[tokio::test]
async fn stalled_connections_make_room_for_the_browser() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let port = armed(&listeners, "full", "linear", owner.clone()).await;
    let mut live = listeners.live();
    let mut stalled = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        stalled.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    live.wait_for(|n| *n == 1 + MAX_CONNECTIONS).await.unwrap();
    let page = exchange(
        port,
        &callback(port, &format!("state={STATE}&code=through")),
    )
    .await
    .unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(owner.codes(), [Some("through".to_owned())]);
    // The oldest stalled connection was closed to make room.
    let mut rest = Vec::new();
    assert!(matches!(
        stalled[0].read_to_end(&mut rest).await,
        Ok(0) | Err(_)
    ));
}

/// Browsers send every cookie of 127.0.0.1 to every port: a large `Cookie` header (a developer's
/// local servers) does not stop the answer.
#[tokio::test]
async fn a_large_cookie_header_still_reaches_the_owner() {
    let listeners = LoopbackListeners::default();
    let owner = Owner::signs_in("linear");
    let port = armed(&listeners, "cookies", "linear", owner.clone()).await;
    let request = callback(port, &format!("state={STATE}&code=cookie")).replace(
        "Connection: close",
        &format!("Cookie: dev={}\r\nConnection: close", "c".repeat(12 * 1024)),
    );
    let page = exchange(port, &request).await.unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(owner.codes(), [Some("cookie".to_owned())]);
}

/// An owner call that fails without an answer (here, the task handling it panics): the listener
/// does not wait on, it closes with its slot.
#[tokio::test]
async fn a_failed_answer_closes_its_listener() {
    let listeners = LoopbackListeners::default();
    let port = armed(&listeners, "crash", "linear", Arc::new(Crashing)).await;
    let mut live = listeners.live();
    let answer = exchange(port, &callback(port, &format!("state={STATE}&code=c"))).await;
    assert!(answer.is_err(), "{answer:?}");
    live.wait_for(|n| *n == 0).await.unwrap();
    assert_eq!(listeners.open_count(), 0);
    assert!(wait_refused(port).await);
}

/// The owner never answers: the browser tab gets the "did not finish" page after [CALLBACK_HOLD],
/// and the answer stays taken.
#[tokio::test(start_paused = true)]
async fn the_browser_tab_waits_at_most_30_s_for_the_owner() {
    let flow = Flow::for_test(4999, STATE, Arc::new(Silent));
    let (mut browser, server) = tokio::io::duplex(256 * 1024);
    let served = tokio::spawn(serve(
        Conn {
            host: LoopbackHost::V4,
            stream: server,
            head_in: Arc::default(),
            _live: None,
        },
        flow.clone(),
    ));
    browser
        .write_all(callback(4999, &format!("state={STATE}&code=c")).as_bytes())
        .await
        .unwrap();
    let start = tokio::time::Instant::now();
    let answer = read_answer(&mut browser).await.unwrap();
    let waited = start.elapsed();
    assert!(waited >= CALLBACK_HOLD, "{waited:?}");
    assert!(
        waited < CALLBACK_HOLD + Duration::from_secs(1),
        "{waited:?}"
    );
    assert_eq!(answer.status, 400);
    assert!(answer.body.contains(UNFINISHED), "{}", answer.body);
    assert_eq!(served.await.unwrap(), Outcome::Answered);
    assert!(!flow.take());
}

/// A request head that never ends is dropped after its time; one larger than the limit is refused.
/// Neither reaches the owner.
#[tokio::test(start_paused = true)]
async fn stalled_and_oversized_request_heads_are_dropped() {
    let owner = Owner::signs_in("linear");
    let flow = Flow::for_test(4999, STATE, owner.clone());
    let (mut browser, server) = tokio::io::duplex(256 * 1024);
    let served = tokio::spawn(serve(
        Conn {
            host: LoopbackHost::V4,
            stream: server,
            head_in: Arc::default(),
            _live: None,
        },
        flow.clone(),
    ));
    let partial = callback(4999, &format!("state={STATE}&code=c"));
    browser
        .write_all(&partial.as_bytes()[..partial.len() - 2])
        .await
        .unwrap();
    assert_eq!(served.await.unwrap(), Outcome::Idle);
    let mut rest = Vec::new();
    browser.read_to_end(&mut rest).await.unwrap();
    assert!(rest.is_empty());

    let (mut browser, server) = tokio::io::duplex(256 * 1024);
    let served = tokio::spawn(serve(
        Conn {
            host: LoopbackHost::V4,
            stream: server,
            head_in: Arc::default(),
            _live: None,
        },
        flow.clone(),
    ));
    let padded = callback(4999, &format!("state={STATE}&code=c")).replace(
        "Connection: close",
        &format!("X-Pad: {}\r\nConnection: close", "a".repeat(MAX_HEAD_BYTES)),
    );
    browser.write_all(padded.as_bytes()).await.unwrap();
    let answer = read_answer(&mut browser).await.unwrap();
    assert_eq!(answer.status, 431);
    assert_eq!(served.await.unwrap(), Outcome::Refused);
    assert!(owner.codes().is_empty());
    assert!(flow.is_open());
}

/// Query values (`error`, `error_description`, `state`, `code`) never reach the page, and a server
/// name from the owner is shown only when it is a valid name; the page runs no script.
#[tokio::test]
async fn the_page_never_echoes_query_values_or_markup_from_the_owner() {
    const HOSTILE: &str = "error=%3Cscript%3Ealert(1)%3C%2Fscript%3E&error_description=%3Cimg%20src%3Dx%20onerror%3Dalert(1)%3E";
    let listeners = LoopbackListeners::default();
    let declined = Owner::answering(
        StatusCode::BAD_GATEWAY,
        serde_json::json!({"error": "access_denied", "message": "<b>owner words</b>"}),
    );
    let port = armed(&listeners, "page", "linear", declined.clone()).await;
    let wrong = exchange(
        port,
        &callback(port, &format!("state=%3Cb%3Ex%3C%2Fb%3E&{HOSTILE}")),
    )
    .await
    .unwrap();
    let denied = exchange(
        port,
        &callback(port, &format!("state={STATE}&code=c0de-canary&{HOSTILE}")),
    )
    .await
    .unwrap();
    assert_eq!((wrong.status, denied.status), (400, 400));
    assert!(
        denied.body.contains("Sign-in was declined."),
        "{}",
        denied.body
    );

    let hostile_name = Owner::signs_in("<img src=x onerror=alert(1)>");
    let port = armed(&listeners, "page", "notion", hostile_name.clone()).await;
    let signed = exchange(port, &callback(port, &format!("state={STATE}&code=c")))
        .await
        .unwrap();
    assert_eq!(signed.status, 200);
    assert!(signed.body.contains("<h1>Signed in</h1>"));

    for answer in [&wrong, &denied, &signed] {
        for needle in [
            "<script",
            "onerror",
            "<img",
            "alert(1)",
            "<b>",
            "owner words",
            "c0de-canary",
            STATE,
        ] {
            assert!(!answer.body.contains(needle), "{needle} in {}", answer.body);
        }
        let csp = answer
            .head
            .lines()
            .find_map(|line| line.strip_prefix("content-security-policy: "))
            .unwrap();
        assert!(csp.starts_with("default-src 'none'"), "{csp}");
        assert!(
            !csp.contains("script-src") && !csp.contains("unsafe-inline"),
            "{csp}"
        );
        for header in [
            "content-type: text/html; charset=utf-8",
            "x-frame-options: deny",
            "referrer-policy: no-referrer",
            "x-content-type-options: nosniff",
            "cache-control: no-store",
            "connection: close",
        ] {
            assert!(answer.head.contains(header), "{header} in {}", answer.head);
        }
    }
    assert_eq!(declined.codes(), [Some("c0de-canary".to_owned())]);
}

/// Records every tracing event and span field of the test's thread.
#[derive(Clone, Default)]
struct Captured {
    text: Arc<Mutex<String>>,
    closed: Arc<Notify>,
}

struct Fields<'a>(&'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Captured {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut line = format!("{} {}", event.metadata().level(), event.metadata().target());
        event.record(&mut Fields(&mut line));
        if line.contains("callback listener closed") {
            self.closed.notify_one();
        }
        let mut text = self.text.lock().unwrap();
        text.push_str(&line);
        text.push('\n');
    }

    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _: &tracing::span::Id,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut line = format!("span {}", attrs.metadata().name());
        attrs.record(&mut Fields(&mut line));
        let mut text = self.text.lock().unwrap();
        text.push_str(&line);
        text.push('\n');
    }

    fn on_record(
        &self,
        _: &tracing::span::Id,
        values: &tracing::span::Record<'_>,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut line = String::from("record");
        values.record(&mut Fields(&mut line));
        let mut text = self.text.lock().unwrap();
        text.push_str(&line);
        text.push('\n');
    }
}

/// The owner's broker: issues [STATE] and records the codes it exchanges.
#[derive(Default)]
struct CanaryBroker {
    redirects: Mutex<Vec<String>>,
    codes: Mutex<Vec<String>>,
}

#[async_trait]
impl McpOAuthApi for CanaryBroker {
    fn status(&self) -> McpOAuthStatusResponse {
        McpOAuthStatusResponse::default()
    }
    async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        self.redirects.lock().unwrap().push(redirect_uri.to_owned());
        Ok(McpOAuthLoginResponse {
            server: req.server,
            authorization_url: format!("https://auth.example/authorize?client_id=c&state={STATE}"),
            expires_at_ms: i64::MAX,
        })
    }
    async fn complete_login(&self, cb: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
        if cb.state.as_deref() != Some(STATE) {
            return Err(McpOAuthErrorCode::InvalidState);
        }
        self.codes.lock().unwrap().push(cb.code.unwrap_or_default());
        Ok("linear".into())
    }
    async fn revoke(&self, _server: &str) -> Result<(), McpOAuthErrorCode> {
        Ok(())
    }
}

/// Machine m2's peer routes over plain HTTP.
struct HttpOwner(String);

#[async_trait]
impl McpOAuthRelay for HttpOwner {
    fn is_this_machine(&self, machine: &str) -> bool {
        machine == "m1"
    }
    async fn call(
        &self,
        _machine: &str,
        method: &'static str,
        path: &'static str,
        body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        let mut req =
            reqwest::Client::new().request(method.parse().unwrap(), format!("{}{path}", self.0));
        if let Some(body) = body {
            req = req.header("content-type", "application/json").body(body);
        }
        let resp = req.send().await.map_err(|_| RelayFailure::Unreachable)?;
        let status = resp.status();
        Ok(RelayAnswer {
            status,
            json: true,
            body: resp.bytes().await.unwrap().to_vec(),
        })
    }
}

async fn serve_router(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

/// A whole relayed sign-in, with every tracing event and span at every level recorded: no
/// `state`, `code` or callback query appears in them (what reaches stdout and `host.jsonl`).
#[tokio::test]
async fn nothing_logs_a_state_a_code_or_a_callback_query() {
    const CODE: &str = "CODE-CANARY-2b4d6f8a0c1e3a5c7e9b1d3f5a7c9e1b";
    const WRONG: &str = "WRONG-CANARY-5d7f9b1d3f5a7c9e1b3d5f7a9c1e3b5d";
    let captured = Captured::default();
    let subscriber = {
        use tracing_subscriber::layer::SubscriberExt as _;
        tracing_subscriber::registry().with(captured.clone())
    };
    let _logs = tracing::subscriber::set_default(subscriber);

    let broker = Arc::new(CanaryBroker::default());
    let owner_origin = serve_router(crate::mcp_oauth_relay::peer_router(broker.clone())).await;
    let home = serve_router(crate::mcp_oauth_http::router(
        Arc::new(CanaryBroker::default()),
        "ui-token-0123456789".into(),
        HttpGuard::new(HttpGuardConfig::base(Some(4123), false)),
        Some(Arc::new(HttpOwner(owner_origin))),
    ))
    .await;
    let login = reqwest::Client::new()
        .post(format!("{home}{MCP_OAUTH_REMOTE_LOGIN_PATH}?machine=logs"))
        .header("authorization", "Bearer ui-token-0123456789")
        .header("content-type", "application/json")
        .body("{\"server\":\"linear\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let redirect = broker.redirects.lock().unwrap()[0].clone();
    let port = url::Url::parse(&redirect).unwrap().port().unwrap();

    let wrong = exchange(port, &callback(port, &format!("state={WRONG}&code={CODE}")))
        .await
        .unwrap();
    assert_eq!(wrong.status, 400);
    let page = exchange(
        port,
        &callback(port, &format!("state={STATE}&code={CODE}&iss=x")),
    )
    .await
    .unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(broker.codes.lock().unwrap().as_slice(), [CODE]);
    captured.closed.notified().await;

    let text = captured.text.lock().unwrap().clone();
    assert!(text.contains("callback listener open"), "{text}");
    assert!(text.contains("callback listener closed"), "{text}");
    for secret in [STATE, CODE, WRONG, MCP_OAUTH_CALLBACK_PATH] {
        assert!(!text.contains(secret), "{secret} logged:\n{text}");
    }
}
