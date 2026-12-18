//! The page's HTTP server: `127.0.0.1` only, on a port the OS picks, at most 16 connections (one past the cap is
//! closed at once, never queued), a kept-alive connection that sends nothing for 5 s closed, 10 s to read a request,
//! 90 s to answer one (approve, revoke and lock push to every member), headers capped at 16 KiB.
//!
//! Every answer carries Go's headers (no caching, a CSP that allows only the page's own files, no framing, no
//! referrer, same-origin opener and resources, and no CORS header ever); an answer to a request carrying a bearer
//! names that session's server id (`X-Pen-Server`), refusals included. A request whose `Host` is not
//! `127.0.0.1:<port>` or `localhost:<port>` is refused (DNS rebinding), and so is anything but `GET` or `HEAD` whose
//! `Origin` is not `http://<Host>`. Refusals close their connection, so 16 of them cannot lock the page out.
//!
//! [`Server::close`] stops accepting and drops every connection; [`Server::join`] waits until the listener and every
//! connection are gone (any number of callers may wait).
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/dashboard.go` (`startDashboard`, `origin`, `routes`,
//! `guard`, `authed`, `writeJSON`, `jsonError`, `capListener`, `capConn`) and the `net/http` behaviour they rely on
//! (`ServeMux` 404 and 405 answers, `http.Error`).

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use goat2_pen_proto::control::goencode::encoder_line;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinSet;

use super::assets::{Asset, assets};
use super::deadline_io::{DeadlineIo, WriteDeadline};
use super::session::{
    DASHBOARD_FILE, DashboardReply, Sessions, random_b64, redirect_page, server_id,
};
use super::{PendingFn, PresenceFn, api};
use crate::runtime::Core;

/// `dashMaxConns`.
pub const MAX_CONNS: usize = 16;
/// `MaxHeaderBytes` (Go reads up to 4 KiB more before it refuses).
const MAX_HEADER_BYTES: usize = 16 << 10;
/// `WriteTimeout`.
const WRITE_TIMEOUT: Duration = Duration::from_secs(90);

/// The body of an answer.
pub(crate) type Body = Full<Bytes>;

/// What the state answer reads from other lanes.
#[derive(Clone, Default)]
pub(crate) struct Hooks {
    pub pending: Option<PendingFn>,
    pub presence: Option<PresenceFn>,
}

/// One running dashboard.
pub(crate) struct Server {
    pub(crate) core: Arc<Core>,
    port: u16,
    /// Derives each session's server id; never leaves the daemon.
    key: [u8; 32],
    pub(crate) sess: Mutex<Sessions>,
    assets: Vec<Asset>,
    stop: watch::Sender<bool>,
    /// Set once the listener and every connection are closed.
    done: watch::Sender<bool>,
    pub(crate) hooks: Hooks,
    ttl: Duration,
    idle: Duration,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    /// `startDashboard`: listens on `127.0.0.1:0` and serves.
    pub(crate) fn start(
        core: Arc<Core>,
        hooks: Hooks,
        ttl: Duration,
        idle: Duration,
    ) -> io::Result<Arc<Server>> {
        let std = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        std.set_nonblocking(true)?;
        let listener = TcpListener::from_std(std)?;
        let port = listener.local_addr()?.port();
        let (stop, rx) = watch::channel(false);
        let srv = Arc::new(Server {
            assets: assets(core.channel()),
            core,
            port,
            key: rand::random(),
            sess: Mutex::new(Sessions::default()),
            stop,
            done: watch::channel(false).0,
            hooks,
            ttl,
            idle,
        });
        tokio::spawn(Arc::clone(&srv).serve(listener, rx));
        Ok(srv)
    }

    /// The port it serves on.
    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// The key that derives each session's server id.
    pub(crate) fn key(&self) -> &[u8; 32] {
        &self.key
    }

    /// `origin`.
    pub(crate) fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// `mint`: replaces the outstanding token and rewrites the redirect file that opens the page with it.
    pub(crate) fn mint(self: &Arc<Self>) -> Result<DashboardReply, String> {
        let tok = random_b64();
        let url = format!("{}/#t={tok}", self.origin());
        let page = redirect_page(&url);
        let home = self.core.home();
        let mut s = lock(&self.sess);
        home.write_atomic(DASHBOARD_FILE, page.as_bytes(), 0o600)
            .map_err(|e| e.to_string())?;
        let ttl_ms = i64::try_from(self.ttl.as_millis()).unwrap_or(i64::MAX);
        let expires_ms = self.core.now_ms().saturating_add(ttl_ms);
        let hash = s.set_token(&tok, expires_ms);
        let weak = Arc::downgrade(self);
        let ttl = self.ttl;
        let timer = tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(srv) = weak.upgrade() {
                lock(&srv.sess).expire(&hash, srv.core.home());
            }
        });
        s.set_expiry(timer.abort_handle());
        Ok(DashboardReply {
            url,
            file: home.path(DASHBOARD_FILE).to_string_lossy().into_owned(),
            expires_at: expires_ms,
        })
    }

    /// `close`: stops serving and ends every session; the redirect file goes.
    pub(crate) fn close(&self) {
        self.stop.send_replace(true);
        lock(&self.sess).close(self.core.home());
    }

    /// Waits until the listener and every connection are closed (after [`Server::close`]).
    pub(crate) async fn join(&self) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|d| *d).await;
    }

    /// Whether the listener and every connection are closed.
    pub(crate) fn is_done(&self) -> bool {
        *self.done.borrow()
    }

    /// The accept loop (`capListener`): a connection past the cap is closed at once.
    async fn serve(self: Arc<Self>, listener: TcpListener, mut stop: watch::Receiver<bool>) {
        let slots = Arc::new(Semaphore::new(MAX_CONNS));
        let mut conns = JoinSet::new();
        let for_conns = stop.clone();
        loop {
            tokio::select! {
                () = stopped(&mut stop) => break,
                a = listener.accept() => match a {
                    Ok((s, _)) => match Arc::clone(&slots).try_acquire_owned() {
                        Ok(permit) => {
                            conns.spawn(Arc::clone(&self).conn(s, permit, for_conns.clone()));
                        }
                        Err(_) => drop(s),
                    },
                    // Go's Serve waits before it accepts again after a temporary error (EMFILE and the like).
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                },
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
            }
        }
        drop(listener);
        conns.abort_all();
        while conns.join_next().await.is_some() {}
        self.done.send_replace(true);
    }

    /// One connection; its slot frees before its socket closes (`capConn.Close`).
    async fn conn(
        self: Arc<Self>,
        s: TcpStream,
        permit: OwnedSemaphorePermit,
        mut stop: watch::Receiver<bool>,
    ) {
        let srv = Arc::clone(&self);
        let deadline = WriteDeadline::default();
        let per_request = deadline.clone();
        let svc = service_fn(move |req| {
            per_request.set(tokio::time::Instant::now() + WRITE_TIMEOUT);
            Arc::clone(&srv).respond(req)
        });
        let mut b = http1::Builder::new();
        // The header read deadline also runs while a kept-alive connection waits for its next request, so it is
        // Go's IdleTimeout and ReadHeaderTimeout at once (both 5 s there).
        b.timer(TokioTimer::new())
            .header_read_timeout(self.idle)
            .max_buf_size(MAX_HEADER_BYTES + 4096);
        let io = TokioIo::new(DeadlineIo::new(s, deadline));
        let mut conn = Box::pin(b.serve_connection(io, svc));
        tokio::select! {
            _ = &mut conn => {}
            () = stopped(&mut stop) => {}
        }
        drop(permit);
        drop(conn);
    }

    /// One request within the write timeout (the socket writes obey the same deadline through [`DeadlineIo`]); past
    /// it the connection is dropped, as Go's write deadline does.
    async fn respond(self: Arc<Self>, req: Request<Incoming>) -> io::Result<Response<Body>> {
        tokio::time::timeout(WRITE_TIMEOUT, self.handle(req))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "write timeout"))
    }

    /// `guard` around the routes.
    async fn handle(self: Arc<Self>, req: Request<Incoming>) -> Response<Body> {
        let bearer = bearer_of(req.headers());
        let mut base = HeaderMap::new();
        if let Some(b) = &bearer
            && let Ok(v) = HeaderValue::from_str(&server_id(&self.key, b))
        {
            base.insert(HeaderName::from_static("x-pen-server"), v);
        }
        for (k, v) in GUARD_HEADERS {
            base.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
        }
        let mut res = self.route(req, bearer.as_deref()).await;
        for (k, v) in base {
            if let Some(k) = k
                && !res.headers().contains_key(&k)
            {
                res.headers_mut().insert(k, v);
            }
        }
        res
    }

    async fn route(&self, req: Request<Incoming>, bearer: Option<&str>) -> Response<Body> {
        let host = host_of(&req);
        if host != format!("127.0.0.1:{}", self.port) && host != format!("localhost:{}", self.port)
        {
            return json_error(
                StatusCode::FORBIDDEN,
                "this address does not serve the goat2-pen dashboard",
            );
        }
        let get = req.method() == Method::GET || req.method() == Method::HEAD;
        if !get && first(req.headers(), header::ORIGIN) != format!("http://{host}") {
            return json_error(StatusCode::FORBIDDEN, "cross-origin request refused");
        }
        let path = req.uri().path().to_owned();
        if let Some(a) = self.assets.iter().find(|a| a.path == path) {
            if !get {
                return not_allowed("GET, HEAD");
            }
            return asset(a);
        }
        let post = req.method() == Method::POST;
        match path.as_str() {
            "/api/session" if post => api::session(self, req).await,
            "/api/state" if get => match self.authorized(bearer) {
                true => api::state(self),
                false => no_session(),
            },
            "/api/session" | "/api/logout" | "/api/approve" | "/api/deny" | "/api/revoke"
            | "/api/lock" | "/api/relays" | "/api/invite"
                if !post =>
            {
                not_allowed("POST")
            }
            "/api/state" => not_allowed("GET, HEAD"),
            "/api/logout" | "/api/approve" | "/api/deny" | "/api/revoke" | "/api/lock"
            | "/api/relays" | "/api/invite" => match bearer.filter(|b| self.authorized(Some(b))) {
                Some(b) => api::action(self, &path, b, req).await,
                None => no_session(),
            },
            _ => text_error(StatusCode::NOT_FOUND, "404 page not found", None),
        }
    }

    /// `authorized`.
    fn authorized(&self, bearer: Option<&str>) -> bool {
        bearer.is_some_and(|b| lock(&self.sess).authorized(b))
    }
}

/// Resolves once `close` was called (the watch's guard is not held across an await).
async fn stopped(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|s| *s).await;
}

/// The headers `guard` sets on every answer.
const GUARD_HEADERS: [(&str, &str); 7] = [
    ("cache-control", "no-store"),
    (
        "content-security-policy",
        "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

/// The first value of header `name` (`Header.Get`), "" when absent or not text.
pub(crate) fn first(h: &HeaderMap, name: HeaderName) -> String {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// `bearerOf`: the `Authorization` bearer; cookies never authenticate.
fn bearer_of(h: &HeaderMap) -> Option<String> {
    let v = first(h, header::AUTHORIZATION);
    v.strip_prefix("Bearer ")
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
}

/// `r.Host`: the host of an absolute-form request target, else the `Host` header.
fn host_of<B>(req: &Request<B>) -> String {
    match req.uri().authority() {
        Some(a) => a.as_str().to_owned(),
        None => first(req.headers(), header::HOST),
    }
}

fn asset(a: &Asset) -> Response<Body> {
    let mut res = Response::new(Full::new(Bytes::from(a.body.clone())));
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(a.content_type),
    );
    res
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

/// `writeJSON` with an already encoded body (Go's encoder output, LF included).
pub(crate) fn json_body(code: StatusCode, body: Vec<u8>) -> Response<Body> {
    let mut res = Response::new(Full::new(Bytes::from(body)));
    *res.status_mut() = code;
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    res
}

/// `writeJSON`.
pub(crate) fn json<T: Serialize>(code: StatusCode, v: &T) -> Response<Body> {
    json_body(code, encoder_line(v))
}

/// `jsonError`: a refused request gives its connection back.
pub(crate) fn json_error(code: StatusCode, msg: &str) -> Response<Body> {
    let mut res = json(code, &ErrorBody { error: msg });
    res.headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    res
}

/// `authed`'s refusal.
fn no_session() -> Response<Body> {
    json_error(
        StatusCode::UNAUTHORIZED,
        "no session; run goat2-pen dashboard",
    )
}

/// `http.Error`: a plain text line.
fn text_error(code: StatusCode, msg: &str, allow: Option<&'static str>) -> Response<Body> {
    let mut res = Response::new(Full::new(Bytes::from(format!("{msg}\n"))));
    *res.status_mut() = code;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Some(a) = allow {
        h.insert(header::ALLOW, HeaderValue::from_static(a));
    }
    res
}

/// `ServeMux`'s answer to a known path with another method.
fn not_allowed(allow: &'static str) -> Response<Body> {
    text_error(
        StatusCode::METHOD_NOT_ALLOWED,
        "Method Not Allowed",
        Some(allow),
    )
}
