//! The host-side HTTP proxy behind [crate::policy::NetworkPolicy::Allowlist].
//!
//! The sandbox opens nothing but this proxy's loopback port. The proxy takes CONNECT and plain http://
//! requests and, before it connects anywhere:
//! 1. asks for the random credential in the proxy URL, so another sandbox with open loopback cannot use it,
//! 2. checks the host and the port against the policy,
//! 3. looks the name up once and refuses unless every address is public and not this machine's,
//! 4. connects to an address it checked, never to the name again (DNS rebinding).
//!
//! It checks the name in the request, not the one in the TLS handshake: a host on a shared CDN can still
//! answer for its neighbours.

mod dial;
mod http;
mod relay;
mod rules;
mod tls;

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::error::SandboxError;
use dial::{DialError, Dialer};
use http::{MAX_HEAD_BYTES, Request, head_end, parse_head};
pub(crate) use relay::{Slot, Upload, relay};
pub use rules::{EgressRules, Target, TargetHost, is_public_address, parse_authority, parse_host};

/// Open connections to the outside. One more waits for a place.
const MAX_TUNNELS: usize = 128;
/// Connections that have not got a place there. More wait in the system's queue.
const MAX_WAITING: usize = 16;
/// How long a request waits for a place among the open connections.
const PLACE_DEADLINE: Duration = Duration::from_secs(30);
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
/// The user name in the proxy URL. Only the password matters.
const USER: &str = "goat";

/// The proxy's random credential.
#[derive(Clone)]
pub struct ProxyToken {
    hex: String,
    basic: Vec<u8>,
}

impl std::fmt::Debug for ProxyToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProxyToken(..)")
    }
}

impl ProxyToken {
    /// 256 random bits from the operating system.
    pub fn random() -> Result<Self, SandboxError> {
        use std::fmt::Write as _;
        let mut bytes = [0u8; 32];
        fill_random(&mut bytes).map_err(|source| SandboxError::Io {
            stage: "egress_proxy_token",
            source,
        })?;
        let mut hex = String::with_capacity(64);
        for byte in bytes {
            let _ = write!(hex, "{byte:02x}");
        }
        let basic = base64(format!("{USER}:{hex}").as_bytes()).into_bytes();
        Ok(Self { hex, basic })
    }

    /// What the program's proxy variables are set to.
    pub fn url(&self, port: u16) -> String {
        format!("http://{USER}:{}@127.0.0.1:{port}", self.hex)
    }

    fn matches(&self, given: &[u8]) -> bool {
        given.len() == self.basic.len()
            && given
                .iter()
                .zip(&self.basic)
                .fold(0, |diff, (a, b)| diff | (a ^ b))
                == 0
    }
}

#[cfg(unix)]
pub(crate) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    std::fs::File::open("/dev/urandom")?.read_exact(bytes)
}

#[cfg(windows)]
pub(crate) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    // SAFETY: writes "length" bytes into a buffer of that size.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            length,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "BCryptGenRandom failed: {status:#x}"
        )))
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .chain([0, 0].iter())
            .take(3)
            .fold(0u32, |group, byte| group << 8 | u32::from(*byte));
        for digit in 0..4 {
            if digit <= chunk.len() {
                out.push(char::from(
                    DIGITS[(group >> (18 - 6 * digit) & 63) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What every connection to the proxy shares.
#[derive(Debug)]
pub(crate) struct ProxyServer {
    rules: EgressRules,
    token: ProxyToken,
    dialer: Dialer,
    waiting: Arc<AtomicUsize>,
    tunnels: Arc<AtomicUsize>,
    stopped: AtomicBool,
}

impl ProxyServer {
    pub(crate) fn new(rules: EgressRules, token: ProxyToken) -> Arc<Self> {
        Self::with_dialer(rules, token, Dialer::system())
    }

    fn with_dialer(rules: EgressRules, token: ProxyToken, dialer: Dialer) -> Arc<Self> {
        Arc::new(Self {
            rules,
            token,
            dialer,
            waiting: Arc::default(),
            tunnels: Arc::default(),
            stopped: AtomicBool::new(false),
        })
    }

    /// Connections that are open right now. The launcher waits a moment for them when the program has ended.
    pub(crate) fn active(&self) -> usize {
        self.waiting.load(Ordering::SeqCst) + self.tunnels.load(Ordering::SeqCst)
    }

    /// Accept until stopped, one thread for each connection.
    pub(crate) fn serve(self: &Arc<Self>, listener: &TcpListener) {
        accept_loop(listener, &self.stopped, |client| {
            // Each one that waits ends within its deadlines, so this does too.
            let slot = loop {
                if let Some(slot) = Slot::take(&self.waiting, MAX_WAITING) {
                    break slot;
                }
                if self.stopped.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let server = Arc::clone(self);
            let _ = std::thread::Builder::new()
                .name("egress-proxy".to_owned())
                .spawn(move || server.answer(client, slot));
        });
    }

    /// The launch owns one immutable allowlist. Revoke it before draining
    /// existing connections so no further requests can use that grant.
    pub(crate) fn revoke(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    fn permits(&self, target: &Target) -> bool {
        !self.stopped.load(Ordering::SeqCst) && self.rules.allows(target)
    }

    fn answer(&self, client: TcpStream, waiting: Slot) {
        let refuse = |status: &str, extra: &str| {
            let _ = write!(
                &client,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            // Read what is still coming, so the answer is not lost to a connection reset.
            let _ = client.shutdown(Shutdown::Write);
            let _ = client.set_read_timeout(Some(Duration::from_millis(200)));
            let until = Instant::now() + Duration::from_secs(1);
            let mut rest = [0; 4096];
            while Instant::now() < until && (&client).read(&mut rest).is_ok_and(|got| got > 0) {}
        };
        let Some((head, early)) = read_head(&client) else {
            return refuse("400 Bad Request", "");
        };
        let Some(head) = parse_head(&head) else {
            return refuse("400 Bad Request", "");
        };
        if !head
            .basic_credential()
            .is_some_and(|given| self.token.matches(given))
        {
            return refuse(
                "407 Proxy Authentication Required",
                "Proxy-Authenticate: Basic realm=\"goat\"\r\n",
            );
        }
        let Some(request) = head.into_request() else {
            return refuse("400 Bad Request", "");
        };
        let (Request::Connect(target) | Request::Forward { target, .. }) = &request;
        // Host and port, before anything is looked up.
        if !self.permits(target) {
            return refuse("403 Forbidden", "");
        }
        let until = Instant::now() + PLACE_DEADLINE;
        let _tunnel = loop {
            if let Some(tunnel) = Slot::take(&self.tunnels, MAX_TUNNELS) {
                break tunnel;
            }
            if Instant::now() > until {
                return refuse("503 Service Unavailable", "");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        drop(waiting);
        let upstream = match self.dialer.open(target) {
            Ok(upstream) => upstream,
            Err(DialError::Refused) => return refuse("403 Forbidden", ""),
            Err(DialError::Unreachable) => return refuse("502 Bad Gateway", ""),
        };
        if !self.permits(target) {
            return refuse("403 Forbidden", "");
        }
        let sent = match &request {
            Request::Connect(_) => (&client)
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .map(|()| Upload::Inspect(self, target, &early)),
            Request::Forward { head, body, .. } => {
                let first = &early[..early
                    .len()
                    .min(usize::try_from(*body).unwrap_or(usize::MAX))];
                (&upstream)
                    .write_all(head)
                    .and_then(|()| (&upstream).write_all(first))
                    .map(|()| Upload::Exactly(body - first.len() as u64))
            }
        };
        if let Ok(upload) = sent {
            let _ = relay(&client, &upstream, upload);
        }
    }
}

/// Hand every accepted connection to "take". Running out of descriptors pauses instead of spinning.
pub(crate) fn accept_loop(listener: &TcpListener, stopped: &AtomicBool, take: impl Fn(TcpStream)) {
    while !stopped.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((client, _)) if !stopped.load(Ordering::SeqCst) => {
                // Windows can inherit nonblocking mode from the listener.
                if client.set_nonblocking(false).is_ok() {
                    take(client);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::park_timeout(Duration::from_millis(10));
            }
            Ok(_) => return,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The request head and whatever came with it. None when it is too long, too slow or cut off.
fn read_head(mut client: &TcpStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let deadline = Instant::now() + HEAD_DEADLINE;
    let mut bytes = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        client
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match client.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
        if let Some(end) = head_end(&bytes) {
            let early = bytes.split_off(end);
            return (end <= MAX_HEAD_BYTES).then_some((bytes, early));
        }
        if bytes.len() > MAX_HEAD_BYTES {
            return None;
        }
    }
}

/// Listeners on 127.0.0.1 and ::1 with one port. A machine without IPv6 gets the first alone; where another
/// program holds the port on ::1, another port is tried, because the sandbox opens it on both.
pub fn bind_loopback_pair() -> io::Result<Vec<TcpListener>> {
    let mut taken = Vec::new();
    for _ in 0..16 {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        match TcpListener::bind((Ipv6Addr::LOCALHOST, v4.local_addr()?.port())) {
            Ok(v6) => return Ok(vec![v4, v6]),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => taken.push(v4),
            Err(e) if no_ipv6(&e) => return Ok(vec![v4]),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AddrInUse.into())
}

/// Whether an error says that this machine has no IPv6 loopback.
pub(crate) fn no_ipv6(error: &io::Error) -> bool {
    #[cfg(unix)]
    const UNSUPPORTED: i32 = libc::EAFNOSUPPORT;
    #[cfg(not(unix))]
    const UNSUPPORTED: i32 = 10047;
    error.kind() == io::ErrorKind::AddrNotAvailable || error.raw_os_error() == Some(UNSUPPORTED)
}

/// A running proxy inside this process, for hosts that start the program themselves. The launcher runs it in
/// a process of its own instead. Stops when dropped.
#[derive(Debug)]
pub struct EgressProxy {
    server: Arc<ProxyServer>,
    port: u16,
    accepts: Vec<std::thread::JoinHandle<()>>,
}

impl EgressProxy {
    /// Start a proxy for "rules" on a free loopback port.
    pub fn start(rules: EgressRules) -> Result<Self, SandboxError> {
        Self::run(ProxyServer::new(rules, ProxyToken::random()?))
    }

    fn run(server: Arc<ProxyServer>) -> Result<Self, SandboxError> {
        let listeners = bind_loopback_pair().map_err(|source| SandboxError::Io {
            stage: "egress_proxy_start",
            source,
        })?;
        Self::with_listeners(server, listeners)
    }

    /// Own each accepting thread as soon as it starts. A later startup
    /// error drops this same guard and revokes even a partially started proxy.
    pub(crate) fn with_listeners(
        server: Arc<ProxyServer>,
        listeners: Vec<TcpListener>,
    ) -> Result<Self, SandboxError> {
        let failed = |source| SandboxError::Io {
            stage: "egress_proxy_start",
            source,
        };
        let port = listeners
            .first()
            .ok_or_else(|| failed(io::Error::other("no proxy listener")))?
            .local_addr()
            .map_err(failed)?
            .port();
        let mut proxy = Self {
            server,
            port,
            accepts: Vec::new(),
        };
        for listener in listeners {
            // Waking an AppContainer listener by connecting from outside
            // the container is not reliable. Park only between accept calls.
            listener.set_nonblocking(true).map_err(failed)?;
            let server = Arc::clone(&proxy.server);
            let handle = std::thread::Builder::new()
                .name("egress-proxy-accept".to_owned())
                .spawn(move || server.serve(&listener))
                .map_err(failed)?;
            proxy.accepts.push(handle);
        }
        Ok(proxy)
    }

    /// The port the sandbox has to open, and nothing else.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The value for the program's proxy variables. It holds the credential.
    pub fn url(&self) -> String {
        self.server.token.url(self.port)
    }
}

impl Drop for EgressProxy {
    fn drop(&mut self) {
        self.server.revoke();
        for handle in &self.accepts {
            handle.thread().unpark();
        }
        for handle in self.accepts.drain(..) {
            // A listener thread that already panicked has released its socket.
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
