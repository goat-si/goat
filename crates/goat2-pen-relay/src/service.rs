//! The seam between the relay core and the code that serves it. The core (P3-A) implements [`RelayService`]: Go's
//! `Server.ServeHTTP`, `Server.AdminHandler` and `Server.Close`. `serve` (P3-D) owns the listeners, TLS and
//! drain and hands each request to it; P3-E's harness can serve a core the same way. [`MemoryPressure`] is the
//! cgroup check (P3-D, `mempressure*.go`) the core asks before it accepts an upgrade.
//!
//! Owner: P3-0, then the P3-A integrator.

use std::convert::Infallible;
use std::net::SocketAddr;

use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::combinators::BoxBody;
use hyper::body::Incoming;
use hyper::{Request, Response};

/// A response body: whole answers and the long-lived revocation stream alike.
pub type Body = BoxBody<Bytes, Infallible>;

/// A relay as its listeners see it.
///
/// Connections must be served with hyper's `with_upgrades`, so WebSocket upgrades on `/v1/node`, `/v1/client`,
/// `/v2/tunnel` and `/v1/account-room` complete. `remote` is the TCP peer, Go's `Request.RemoteAddr`: per-source
/// caps key on it, or on the trusted proxy's forwarded address (P3-C).
pub trait RelayService: Send + Sync + 'static {
    /// A request on the public listener (`ServeHTTP`; routes in [`crate::route::public`]).
    fn serve(
        &self,
        req: Request<Incoming>,
        remote: SocketAddr,
    ) -> BoxFuture<'static, Response<Body>>;

    /// A request on the admin listener (`AdminHandler`; routes in [`crate::route::admin`]).
    fn serve_admin(
        &self,
        req: Request<Incoming>,
        remote: SocketAddr,
    ) -> BoxFuture<'static, Response<Body>>;

    /// `Close`: refuse new sockets, close every socket and wait for their handlers and the last traffic summary.
    /// A second call waits for the first.
    fn close(&self) -> BoxFuture<'static, ()>;
}

/// Whether this process should refuse new relay sockets now (Go's `memoryTight`). A refused upgrade is accepted and
/// closed with [`crate::contract::CODE_TRY_AGAIN_LATER`] and reason `busy`.
pub trait MemoryPressure: Send + Sync {
    fn tight(&self) -> bool;
}
