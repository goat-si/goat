//! One loopback listener per relayed MCP sign-in (P15-5).
//!
//! A sign-in for an HTTP MCP server of another machine (the owner, [crate::mcp_oauth_relay]) runs
//! in the browser of this machine, so its answer has to come back here. The home host opens a
//! listener for that sign-in alone, on `127.0.0.1` and a port it prefers for the (machine, server)
//! pair or else one the system picks, and names it as the sign-in's redirect: the port is open from
//! the moment the sign-in starts until its answer is in (RFC 8252 sections 7.3 and 8.3). The
//! listener:
//!
//! - answers only `GET` [MCP_OAUTH_CALLBACK_PATH] for `Host: 127.0.0.1:<its port>`, sent as a
//!   top-level navigation (no `Origin`; `Sec-Fetch-Mode` / `Sec-Fetch-Dest`, when the browser sends
//!   them, `navigate` / `document`); a request head is read within a size and a time limit;
//! - compares the answer's `state` with its sign-in's in constant time: a missing, repeated or
//!   different `state` gets a 400 page and nothing is relayed. A refused request never ends the
//!   sign-in (as GOAT 1's ChatGPT callback): the 256-bit state already makes guessing useless, so
//!   counting refusals would only let anything that reaches the port cancel the person's sign-in;
//! - takes the matching answer once and hands it to the owner over Pen 2, which exchanges the code
//!   with the PKCE verifier only it holds; the browser tab waits at most [CALLBACK_HOLD] for that;
//! - closes once that answer is handled, when the sign-in expires (at most [MAX_LISTENER_TTL]),
//!   when a newer sign-in or a sign-out of the same server replaces it (which waits until the old
//!   socket is closed, so the newer sign-in gets the same port), at a hard deadline that holds in
//!   every state, and when the registry is dropped (it lives in the host's router state; a process
//!   exit closes everything too). Its connections are tasks of its own task, so none of their
//!   sockets or timers outlives it.
//!
//! At most [MAX_PER_MACHINE] listeners wait for one machine and [MAX_TOTAL] in all; one more
//! sign-in is refused with [McpOAuthErrorCode::TooManySignIns] before the owner hears of it. A
//! listener serves at most [MAX_CONNECTIONS] connections; when full, the oldest one that has not
//! sent a whole request head makes room, so stalled connections cannot keep the browser out.
//! Nothing here logs a state, a code or a query: only the machine, the server and why a listener
//! closed. The page is the home host's callback page (fixed words, escaped names, a strict CSP).

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use goat2_contracts::{
    MCP_OAUTH_CALLBACK_PATH, MCP_OAUTH_PEER_COMPLETE_PATH, McpOAuthErrorBody, McpOAuthErrorCode,
    McpOAuthPeerCompleteRequest, McpOAuthPeerCompleteResponse,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinHandle, JoinSet};

use crate::mcp_oauth_http::{callback_copy, callback_page};
use crate::mcp_oauth_relay::McpOAuthRelay;

/// Listeners waiting for one machine's sign-ins.
pub(crate) const MAX_PER_MACHINE: usize = 8;
/// Listeners waiting in all.
pub(crate) const MAX_TOTAL: usize = 32;
/// How long the browser tab waits while the owner exchanges the code.
pub(crate) const CALLBACK_HOLD: Duration = Duration::from_secs(30);
/// Longest a listener waits for its answer (the owner's sign-ins expire after 10 minutes).
pub(crate) const MAX_LISTENER_TTL: Duration = Duration::from_secs(10 * 60);
/// Connections one listener serves at once.
pub(crate) const MAX_CONNECTIONS: usize = 8;
/// Largest request head: browsers send every cookie of `127.0.0.1` to every port (RFC 6265
/// section 8.5), so this leaves room for a developer's local cookies (64 KiB x 8 connections x 32
/// listeners bounds the memory at 16 MiB).
pub(crate) const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_HEADER_LINES: usize = 100;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause after a failed accept (out of file descriptors, a connection reset before it was taken).
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
const MAX_PAGE_BYTES: usize = 64 * 1024;
const UNFINISHED: &str = "The machine this sign-in belongs to could not finish it.";

/// Why a relayed sign-in got no listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenerRefusal {
    /// [MAX_PER_MACHINE] or [MAX_TOTAL] listeners already wait.
    Full,
    /// No loopback port could be opened.
    Bind,
    /// A newer sign-in or a sign-out of the same server replaced this one while it was opened.
    Replaced,
}

/// What a slot holds: the socket of a sign-in its owner is still starting (closed with the slot),
/// or the task of an armed listener (aborted with it).
enum Held {
    Reserved(Option<TcpListener>),
    Armed(JoinHandle<()>),
}

impl Held {
    /// Closes the socket now, or aborts the task and waits until it (and its socket) is gone.
    async fn close(self) {
        match self {
            Self::Reserved(listener) => drop(listener),
            Self::Armed(task) => {
                task.abort();
                let _ = task.await;
            }
        }
    }
}

struct Slot {
    machine: String,
    server: String,
    port: u16,
    held: Held,
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    slots: HashMap<u64, Slot>,
}

impl Registry {
    fn find(&self, machine: &str, server: &str) -> Option<u64> {
        self.slots
            .iter()
            .find(|(_, slot)| slot.machine == machine && slot.server == server)
            .map(|(id, _)| *id)
    }
}

/// Counts the listener and connection tasks still alive (their sockets and timers included).
struct Live(watch::Sender<usize>);

/// One live task; its socket is a field declared before it, so the socket closes first.
pub(crate) struct LiveGuard(Arc<Live>);

impl LiveGuard {
    fn new(live: &Arc<Live>) -> Self {
        live.0.send_modify(|n| *n += 1);
        Self(live.clone())
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        self.0.0.send_modify(|n| *n = n.saturating_sub(1));
    }
}

struct Shared {
    registry: Mutex<Registry>,
    /// Waiting listeners (what the caps count).
    open: watch::Sender<usize>,
    live: Arc<Live>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Removes a slot (the caller closes what it held).
    fn take(&self, id: u64) -> Option<Slot> {
        let mut registry = self.lock();
        let slot = registry.slots.remove(&id);
        self.open.send_replace(registry.slots.len());
        slot
    }
}

/// The home host's listeners for relayed sign-ins. Dropping it (with the host's router state)
/// aborts every listener and with it every connection.
pub(crate) struct LoopbackListeners {
    shared: Arc<Shared>,
}

impl Default for LoopbackListeners {
    fn default() -> Self {
        Self {
            shared: Arc::new(Shared {
                registry: Mutex::default(),
                open: watch::Sender::new(0),
                live: Arc::new(Live(watch::Sender::new(0))),
            }),
        }
    }
}

impl Drop for LoopbackListeners {
    fn drop(&mut self) {
        let slots = std::mem::take(&mut self.shared.lock().slots);
        self.shared.open.send_replace(0);
        for slot in slots.into_values() {
            if let Held::Armed(task) = slot.held {
                task.abort();
            }
        }
    }
}

impl LoopbackListeners {
    /// Opens the listener of a sign-in of `server` on `machine`. A listener still waiting for the
    /// same server there is closed first (the newer sign-in replaces it, as on the owner), and only
    /// once its socket is gone is the port bound, so the newer sign-in gets the same one.
    pub(crate) async fn reserve(
        &self,
        machine: &str,
        server: &str,
    ) -> Result<Reservation, ListenerRefusal> {
        let (mut reservation, replaced) = {
            let mut registry = self.shared.lock();
            let same = registry.find(machine, server);
            let others = usize::from(same.is_some());
            let for_machine = registry
                .slots
                .values()
                .filter(|slot| slot.machine == machine)
                .count();
            if for_machine - others >= MAX_PER_MACHINE || registry.slots.len() - others >= MAX_TOTAL
            {
                return Err(ListenerRefusal::Full);
            }
            let replaced = same.and_then(|id| registry.slots.remove(&id));
            registry.next_id += 1;
            let id = registry.next_id;
            registry.slots.insert(
                id,
                Slot {
                    machine: machine.to_owned(),
                    server: server.to_owned(),
                    port: 0,
                    held: Held::Reserved(None),
                },
            );
            self.shared.open.send_replace(registry.slots.len());
            // From here a call that goes away (the person's request was dropped while the replaced
            // listener closes) still frees this slot: the reservation's drop removes it.
            let reservation = Reservation {
                shared: self.shared.clone(),
                id,
                machine: machine.to_owned(),
                server: server.to_owned(),
                port: 0,
                armed: false,
            };
            (reservation, replaced)
        };
        let preferred = preferred_port(machine, server);
        let replaced_owned_preferred = replaced.as_ref().is_some_and(|slot| slot.port == preferred);
        if let Some(replaced) = replaced {
            replaced.held.close().await;
            tracing::info!(machine, server, "MCP sign-in callback listener replaced");
        }
        let (port, listener) = match bind_preferred_or_ephemeral(
            preferred,
            replaced_owned_preferred,
            bind_loopback,
        )
        .await
        {
            Ok(bound) => bound,
            Err(err) => {
                tracing::warn!(kind = ?err.kind(), "could not open an MCP sign-in callback listener");
                return Err(ListenerRefusal::Bind);
            }
        };
        let stored = match self.shared.lock().slots.get_mut(&reservation.id) {
            Some(slot) => {
                slot.port = port;
                slot.held = Held::Reserved(Some(listener));
                true
            }
            // Replaced or signed out while the old socket closed: this one closes here.
            None => false,
        };
        if !stored {
            return Err(ListenerRefusal::Replaced);
        }
        reservation.port = port;
        Ok(reservation)
    }

    /// Closes the listener waiting for `server` on `machine`, if any (its sign-out), and waits until
    /// its socket is gone.
    pub(crate) async fn cancel(&self, machine: &str, server: &str) {
        let slot = {
            let mut registry = self.shared.lock();
            let slot = registry
                .find(machine, server)
                .and_then(|id| registry.slots.remove(&id));
            self.shared.open.send_replace(registry.slots.len());
            slot
        };
        if let Some(slot) = slot {
            slot.held.close().await;
            tracing::info!(
                machine,
                server,
                "MCP sign-in callback listener closed (signed out)"
            );
        }
    }

    /// Waiting listeners.
    #[cfg(test)]
    pub(crate) fn open_count(&self) -> usize {
        *self.shared.open.borrow()
    }

    /// Listener and connection tasks still alive.
    #[cfg(test)]
    pub(crate) fn live(&self) -> watch::Receiver<usize> {
        self.shared.live.0.subscribe()
    }
}

/// A listener opened for a sign-in the owner has not started yet. Its socket waits in the
/// registry, so a newer sign-in or a sign-out closes it at once; dropped unarmed (the owner refused
/// or did not answer), the reservation closes it and frees its slot.
pub(crate) struct Reservation {
    shared: Arc<Shared>,
    id: u64,
    machine: String,
    server: String,
    port: u16,
    armed: bool,
}

impl Reservation {
    /// The redirect the owner names for this sign-in.
    pub(crate) fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{MCP_OAUTH_CALLBACK_PATH}", self.port)
    }

    /// Waits for the answer carrying `state` (the sign-in the owner started) for at most `ttl`.
    /// False when a newer sign-in or a sign-out of the server replaced this one meanwhile: the
    /// listener is closed then, and its link must not be opened.
    pub(crate) fn arm(
        mut self,
        state: String,
        ttl: Duration,
        relay: Arc<dyn McpOAuthRelay>,
    ) -> bool {
        let mut registry = self.shared.lock();
        let Some(slot) = registry.slots.get_mut(&self.id) else {
            return false;
        };
        let Held::Reserved(listener) = &mut slot.held else {
            return false;
        };
        let Some(listener) = listener.take() else {
            return false;
        };
        let flow = Arc::new(Flow {
            machine: self.machine.clone(),
            server: self.server.clone(),
            port: self.port,
            state,
            relay,
            phase: AtomicU8::new(OPEN),
        });
        let bound = Bound {
            listener,
            _live: LiveGuard::new(&self.shared.live),
        };
        let guard = SlotGuard {
            shared: Arc::downgrade(&self.shared),
            id: self.id,
        };
        let live = self.shared.live.clone();
        slot.held = Held::Armed(tokio::spawn(run(
            bound,
            flow,
            ttl.min(MAX_LISTENER_TTL),
            guard,
            live,
        )));
        drop(registry);
        self.armed = true;
        tracing::info!(machine = %self.machine, server = %self.server, "MCP sign-in callback listener open");
        true
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.armed {
            return;
        }
        let mut registry = self.shared.lock();
        if registry
            .slots
            .get(&self.id)
            .is_some_and(|slot| matches!(slot.held, Held::Reserved(_)))
        {
            registry.slots.remove(&self.id);
            self.shared.open.send_replace(registry.slots.len());
        }
    }
}

/// The port tried first for a sign-in of `server` on `machine`: the same one every time, in the
/// dynamic range, so the owner can reuse its dynamic client registration (it registers a new client
/// whenever the redirect changes). When it is taken the system picks one. Knowing the port gains
/// nothing: an answer still needs the sign-in's `state`, and a refused request never ends it.
fn preferred_port(machine: &str, server: &str) -> u16 {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(format!("{machine}\0{server}").as_bytes());
    49152 + u16::from_be_bytes([digest[0], digest[1]]) % 16384
}

/// Bounded backoff (ms) when reclaiming a preferred port that our own replaced listener just
/// closed: another thread in this process may have forked a child that holds a `SOCK_CLOEXEC` copy
/// of the closed listener descriptor until `execve()` runs, keeping the port briefly in
/// `AddrInUse`. Total wait is at most 100 ms before falling back to an ephemeral port.
const PREFERRED_PORT_RECLAIM_BACKOFF_MS: &[u64] = &[0, 1, 2, 5, 10, 20, 30, 32];

async fn bind_preferred_or_ephemeral<T, F>(
    preferred: u16,
    retry_on_addr_in_use: bool,
    mut bind: F,
) -> std::io::Result<(u16, T)>
where
    F: FnMut(u16) -> std::io::Result<(u16, T)>,
{
    match bind(preferred) {
        Ok(bound) => return Ok(bound),
        Err(err) if retry_on_addr_in_use && err.kind() == std::io::ErrorKind::AddrInUse => {}
        Err(_) => return bind(0),
    }
    for &delay_ms in PREFERRED_PORT_RECLAIM_BACKOFF_MS {
        if delay_ms == 0 {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        match bind(preferred) {
            Ok(bound) => return Ok(bound),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(_) => break,
        }
    }
    bind(0)
}

/// A listener on `127.0.0.1:<port>` (0: the system picks) and the port it got.
fn bind_loopback(port: u16) -> std::io::Result<(u16, TcpListener)> {
    let listener = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    listener.set_nonblocking(true)?;
    let listener = TcpListener::from_std(listener)?;
    Ok((listener.local_addr()?.port(), listener))
}

/// Frees the listener's slot when its task ends (answered, expired or past its deadline).
struct SlotGuard {
    shared: Weak<Shared>,
    id: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.take(self.id);
        }
    }
}

/// The listening socket and its count in [Live] (the socket closes first).
struct Bound {
    listener: TcpListener,
    _live: LiveGuard,
}

/// One accepted connection: its stream, a flag it sets once its request head is in, and its count
/// in [Live] (the stream closes first).
pub(crate) struct Conn<S> {
    pub(crate) stream: S,
    pub(crate) head_in: Arc<AtomicBool>,
    pub(crate) _live: Option<LiveGuard>,
}

const OPEN: u8 = 0;
const ANSWERED: u8 = 1;
const CLOSED: u8 = 2;

/// One sign-in's listener state. Holds the sign-in's `state`, so it is never printed.
pub(crate) struct Flow {
    machine: String,
    server: String,
    port: u16,
    state: String,
    relay: Arc<dyn McpOAuthRelay>,
    phase: AtomicU8,
}

impl Flow {
    #[cfg(test)]
    pub(crate) fn for_test(port: u16, state: &str, relay: Arc<dyn McpOAuthRelay>) -> Arc<Self> {
        Arc::new(Self {
            machine: "m2".into(),
            server: "linear".into(),
            port,
            state: state.into(),
            relay,
            phase: AtomicU8::new(OPEN),
        })
    }

    /// Takes the one answer; false once it was taken or the listener closed.
    fn take(&self) -> bool {
        self.phase
            .compare_exchange(OPEN, ANSWERED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Closes the listener unless an answer is being handled.
    fn close(&self) -> bool {
        self.phase
            .compare_exchange(OPEN, CLOSED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn is_open(&self) -> bool {
        self.phase.load(Ordering::Acquire) == OPEN
    }

    fn is_answered(&self) -> bool {
        self.phase.load(Ordering::Acquire) == ANSWERED
    }
}

/// What one connection came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// It carried the answer, which was handed to the owner.
    Answered,
    /// A request was refused (nothing relayed; the sign-in still waits).
    Refused,
    /// It closed or stalled before a whole request head.
    Idle,
}

async fn run(bound: Bound, flow: Arc<Flow>, ttl: Duration, slot: SlotGuard, live: Arc<Live>) {
    let expiry = tokio::time::sleep(ttl);
    // An answer taken just before the expiry still gets its whole hold and its page; nothing
    // outlives this, whatever state the listener is in.
    let deadline = tokio::time::sleep(ttl + HEAD_TIMEOUT + CALLBACK_HOLD + WRITE_TIMEOUT);
    tokio::pin!(expiry, deadline);
    let mut connections: JoinSet<Outcome> = JoinSet::new();
    // Oldest first: each connection's abort handle and whether its request head is in.
    let mut open: VecDeque<(AbortHandle, Arc<AtomicBool>)> = VecDeque::new();
    let reason = loop {
        tokio::select! {
            () = &mut expiry, if flow.is_open() => {
                if flow.close() {
                    break "expired";
                }
            }
            () = &mut deadline => break "deadline",
            accepted = bound.listener.accept() => match accepted {
                Ok((stream, _)) => {
                    open.retain(|(task, _)| !task.is_finished());
                    if open.len() >= MAX_CONNECTIONS {
                        // Full: the oldest connection that has not sent a whole head makes room.
                        match open.iter().position(|(_, head_in)| !head_in.load(Ordering::Acquire)) {
                            Some(at) => {
                                if let Some((task, _)) = open.remove(at) {
                                    task.abort();
                                }
                            }
                            None => continue,
                        }
                    }
                    let head_in = Arc::new(AtomicBool::new(false));
                    let conn = Conn { stream, head_in: head_in.clone(), _live: Some(LiveGuard::new(&live)) };
                    open.push_back((connections.spawn(serve(conn, flow.clone())), head_in));
                }
                Err(_) => tokio::time::sleep(ACCEPT_BACKOFF).await,
            },
            Some(done) = connections.join_next() => match done {
                Ok(Outcome::Answered) => break "answered",
                // The connection handling the answer failed: nothing else can finish this sign-in.
                Err(err) if err.is_panic() && flow.is_answered() => break "failed",
                Ok(Outcome::Refused | Outcome::Idle) | Err(_) => {}
            },
        }
    };
    // Connections first (aborted), then the socket, then the slot, then the live count so
    // `live == 0` implies both the socket and its registry slot are already gone.
    drop(open);
    drop(connections);
    let Bound { listener, _live } = bound;
    drop(listener);
    drop(slot);
    drop(_live);
    tracing::info!(machine = %flow.machine, server = %flow.server, reason, "MCP sign-in callback listener closed");
}

/// Serves one connection: one request, one page, then the connection closes.
pub(crate) async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    mut conn: Conn<S>,
    flow: Arc<Flow>,
) -> Outcome {
    let head = tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut conn.stream)).await;
    conn.head_in.store(true, Ordering::Release);
    let (outcome, page) = match head {
        Ok(Head::Complete(head)) => match parse_head(&head) {
            Some(request) => answer(request, &flow).await,
            None => refusal(
                &HeaderMap::new(),
                StatusCode::BAD_REQUEST,
                McpOAuthErrorCode::InvalidRequest,
            ),
        },
        Ok(Head::TooLarge) => refusal(
            &HeaderMap::new(),
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            McpOAuthErrorCode::InvalidRequest,
        ),
        Ok(Head::Closed) | Err(_) => return Outcome::Idle,
    };
    let _ = tokio::time::timeout(WRITE_TIMEOUT, write_page(&mut conn.stream, page)).await;
    outcome
}

enum Head {
    Complete(Vec<u8>),
    TooLarge,
    Closed,
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Head {
    let mut head = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let n = match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return Head::Closed,
            Ok(n) => n,
        };
        let from = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..n]);
        if let Some(at) = head[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + at + 4;
            if end > MAX_HEAD_BYTES {
                return Head::TooLarge;
            }
            head.truncate(end);
            return Head::Complete(head);
        }
        if head.len() > MAX_HEAD_BYTES {
            return Head::TooLarge;
        }
    }
}

pub(crate) struct Request {
    method: String,
    target: String,
    headers: HeaderMap,
}

/// The request line and the header fields of one HTTP/1.x request head. A field that is not a
/// valid name/value is refused when this listener reads it and skipped otherwise.
fn parse_head(head: &[u8]) -> Option<Request> {
    let mut lines = head
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let request_line = std::str::from_utf8(lines.next()?).ok()?;
    let mut parts = request_line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || !target.starts_with('/')
    {
        return None;
    }
    let mut headers = HeaderMap::new();
    for (count, line) in lines.filter(|line| !line.is_empty()).enumerate() {
        if count >= MAX_HEADER_LINES {
            return None;
        }
        let colon = line.iter().position(|b| *b == b':')?;
        let name = HeaderName::from_bytes(&line[..colon]).ok()?;
        let value = line[colon + 1..].trim_ascii();
        match HeaderValue::from_bytes(value) {
            Ok(value) => {
                headers.append(name, value);
            }
            Err(_) if is_read_here(&name) => return None,
            Err(_) => {}
        }
    }
    Some(Request {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
    })
}

fn is_read_here(name: &HeaderName) -> bool {
    name == header::HOST
        || name == header::ORIGIN
        || name == header::ACCEPT_LANGUAGE
        || name.as_str().starts_with("sec-fetch-")
}

/// The value of a header sent at most once: Ok(None) when absent, Err when repeated or not text.
fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ()> {
    let mut all = headers.get_all(name).iter();
    match (all.next(), all.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value.to_str().map(|v| Some(v.trim())).map_err(|_| ()),
        _ => Err(()),
    }
}

/// A top-level document navigation as far as the browser says (older browsers send no
/// `Sec-Fetch-*`); a request with an `Origin` (a script's or a form's) is not one.
fn is_navigation(headers: &HeaderMap) -> bool {
    let is = |name: &str, want: &str| {
        single(headers, name).is_ok_and(|v| v.is_none_or(|v| v.eq_ignore_ascii_case(want)))
    };
    !headers.contains_key(header::ORIGIN)
        && is("sec-fetch-mode", "navigate")
        && is("sec-fetch-dest", "document")
}

/// The callback parameters, each at most once (a repeated one makes the answer ambiguous).
fn callback_of(query: &str) -> Option<McpOAuthPeerCompleteRequest> {
    let mut cb = McpOAuthPeerCompleteRequest::default();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let field = match key.as_ref() {
            "state" => &mut cb.state,
            "code" => &mut cb.code,
            "iss" => &mut cb.iss,
            "error" => &mut cb.error,
            _ => continue,
        };
        if field.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    Some(cb)
}

fn refusal(
    headers: &HeaderMap,
    status: StatusCode,
    code: McpOAuthErrorCode,
) -> (Outcome, Response) {
    let mut page = callback_page(callback_copy(headers), false, None, code.message());
    *page.status_mut() = status;
    (Outcome::Refused, page)
}

async fn answer(request: Request, flow: &Flow) -> (Outcome, Response) {
    let headers = &request.headers;
    if request.method != "GET" {
        return refusal(
            headers,
            StatusCode::METHOD_NOT_ALLOWED,
            McpOAuthErrorCode::InvalidRequest,
        );
    }
    let own_host = format!("127.0.0.1:{}", flow.port);
    if !single(headers, "host")
        .is_ok_and(|host| host.is_some_and(|h| h.eq_ignore_ascii_case(&own_host)))
    {
        return refusal(
            headers,
            StatusCode::BAD_REQUEST,
            McpOAuthErrorCode::InvalidRequest,
        );
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((request.target.as_str(), ""));
    if path != MCP_OAUTH_CALLBACK_PATH {
        return refusal(
            headers,
            StatusCode::NOT_FOUND,
            McpOAuthErrorCode::InvalidRequest,
        );
    }
    if !is_navigation(headers) {
        return refusal(
            headers,
            StatusCode::FORBIDDEN,
            McpOAuthErrorCode::InvalidRequest,
        );
    }
    let Some(cb) = callback_of(query) else {
        return refusal(
            headers,
            StatusCode::BAD_REQUEST,
            McpOAuthErrorCode::InvalidRequest,
        );
    };
    let matches = cb
        .state
        .as_deref()
        .is_some_and(|state| goat2_host_kit::util::token_eq(state, &flow.state));
    // A replay of the matching answer finds it taken.
    if !matches || !flow.take() {
        return refusal(
            headers,
            StatusCode::BAD_REQUEST,
            McpOAuthErrorCode::InvalidState,
        );
    }
    let copy = callback_copy(headers);
    let page = match hand_over(flow, cb).await {
        Ok(server) if goat2_contracts::is_valid_mcp_server_name(&server) => {
            callback_page(copy, true, Some(&server), "")
        }
        Ok(_) => callback_page(copy, true, None, ""),
        Err(message) => callback_page(copy, false, None, message),
    };
    (Outcome::Answered, page)
}

/// Hands the answer to the owner and waits at most [CALLBACK_HOLD] for it to exchange the code:
/// the server it signed in, or a fixed message (never the owner's own words).
async fn hand_over(flow: &Flow, cb: McpOAuthPeerCompleteRequest) -> Result<String, &'static str> {
    let body = serde_json::to_vec(&cb).map_err(|_| UNFINISHED)?;
    drop(cb);
    let call = flow.relay.call(
        &flow.machine,
        "POST",
        MCP_OAUTH_PEER_COMPLETE_PATH,
        Some(body),
    );
    let Ok(Ok(answer)) = tokio::time::timeout(CALLBACK_HOLD, call).await else {
        return Err(UNFINISHED);
    };
    if answer.status == StatusCode::OK
        && let Ok(done) = serde_json::from_slice::<McpOAuthPeerCompleteResponse>(&answer.body)
    {
        return Ok(done.server);
    }
    Err(serde_json::from_slice::<McpOAuthErrorBody>(&answer.body)
        .map_or(UNFINISHED, |e| e.error.message()))
}

async fn write_page<S: AsyncWrite + Unpin>(stream: &mut S, page: Response) -> std::io::Result<()> {
    let (parts, body) = page.into_parts();
    let body = axum::body::to_bytes(body, MAX_PAGE_BYTES)
        .await
        .unwrap_or_default();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        parts.status.as_u16(),
        parts.status.canonical_reason().unwrap_or("Status")
    );
    for (name, value) in &parts.headers {
        if name == header::CONTENT_LENGTH || name == header::CONNECTION {
            continue;
        }
        if let Ok(value) = value.to_str() {
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.shutdown().await
}

#[cfg(test)]
#[path = "mcp_oauth_loopback_tests.rs"]
mod tests;
