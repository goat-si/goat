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

/// The connection a request arrived on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    /// The TCP peer, Go's `Request.RemoteAddr`: per-source caps key on it, or on a trusted proxy's forwarded
    /// address (P3-C).
    pub remote: SocketAddr,
    /// Whether the listener terminated TLS for it (Go's `Request.TLS != nil`). Without a public origin the relay
    /// derives the origin uplinks sign from it: `wss://<Host>` over TLS, else `ws://<Host>` (`requestOrigin`,
    /// `relayserver.go:939-952`).
    pub tls: bool,
}

/// A relay as its listeners see it.
///
/// Connections must be served with hyper's `with_upgrades`, so WebSocket upgrades on `/v1/node`, `/v1/client`,
/// `/v2/tunnel` and `/v1/account-room` complete.
pub trait RelayService: Send + Sync + 'static {
    /// A request on the public listener (`ServeHTTP`; routes in [`crate::route::public`]).
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>>;

    /// A request on the admin listener (`AdminHandler`; routes in [`crate::route::admin`]).
    fn serve_admin(&self, req: Request<Incoming>, peer: Peer)
    -> BoxFuture<'static, Response<Body>>;

    /// `Close` (`relayserver.go:1218-1266`): stop the revocation stream, refuse new sockets, mark the sessions it
    /// ends as ended by the relay, abort every socket and account room. With a traffic log it then waits at most
    /// `Limits::write_timeout` for the socket handlers to report their bytes, and writes the final totals with a
    /// flush bounded by another `write_timeout` (`trafficStop`, `traffic.go:454-499`); without one it waits for
    /// neither. A second call waits for the first.
    fn close(&self) -> BoxFuture<'static, ()>;
}

/// Whether this process should refuse new relay sockets now (Go's `memoryTight`). A refused upgrade is accepted and
/// closed with [`crate::contract::CODE_TRY_AGAIN_LATER`] and reason `busy`.
pub trait MemoryPressure: Send + Sync {
    fn tight(&self) -> bool;
}
