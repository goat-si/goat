//! Listeners own TLS and drain. [`RelayService`] handles public and admin requests and shutdown. Check
//! [`MemoryPressure`] before upgrades (`mempressure*.go`).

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
    /// Source caps use the TCP peer or trusted proxy's forwarded address.
    pub remote: SocketAddr,
    /// Without a public origin, TLS selects `wss://<Host>` over `ws://<Host>` for signed uplink origins
    /// (`relayserver.go:939-952`).
    pub tls: bool,
}

/// Use hyper's `with_upgrades` for node, client, tunnel and account-room WebSockets.
pub trait RelayService: Send + Sync + 'static {
    /// A request on the public listener (`ServeHTTP`; routes in [`crate::route::public`]).
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>>;

    /// A request on the admin listener (`AdminHandler`; routes in [`crate::route::admin`]).
    fn serve_admin(&self, req: Request<Incoming>, peer: Peer)
    -> BoxFuture<'static, Response<Body>>;

    /// Stop revocation streaming, refuse new sockets and abort sockets and rooms (`relayserver.go:1218-1266`).
    /// Only with traffic logging, allow one `write_timeout` each for handler reports and final flush
    /// (`traffic.go:454-499`). Repeated calls wait for the first.
    fn close(&self) -> BoxFuture<'static, ()>;
}

/// Under pressure accept then close with [`crate::contract::CODE_TRY_AGAIN_LATER`] and reason `busy`.
pub trait MemoryPressure: Send + Sync {
    fn tight(&self) -> bool;
}
