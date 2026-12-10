//! The connector-level dispatch fence (Forge Track B Step 6A).
//!
//! A provider checks its [DispatchFence] right before [super::ForgeHttpClient::send], but the
//! request can still wait on DNS, a TCP connect, a proxy tunnel, TLS or the connection pool before
//! its first byte leaves. A credential rotated or revoked during that wait must not go out. The
//! fence therefore travels with the request: explicitly ([super::ForgeRequest::fence]) or as the
//! ambient fence of the dispatch ([fenced], which the router puts around every fenced dispatch),
//! and [FenceLayer] checks it again inside reqwest's connector, after DNS, connect, proxy and TLS
//! resolved and before the connection is handed back to send the request.
//!
//! What remains: after the connector returns, hyper-util awaits the local HTTP/1 handshake and
//! `tx.ready()` and hands the request to the spawned connection task that writes it
//! (hyper-util 0.1.21 `src/client/legacy/client.rs:540-659`, `:278-331`). No network wait is
//! left there; it is the same class of window as the check right before `send`. A fence held
//! across the first `poll_write` itself needs a transport that exposes the socket: reqwest
//! 0.12.28 seals its `Conn` (`src/connect.rs:1287-1355`), so a connector layer cannot wrap it.

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use crate::forge::{DispatchFence, ForgeError};

tokio::task_local! {
    static AMBIENT: DispatchFence;
}

/// Run `future` with `fence` as its ambient dispatch fence: every [super::ForgeHttpClient::send]
/// it makes (in this task) passes the fence before each attempt and again once its connection is
/// up. Work a provider spawns onto another task does not inherit it; such a request names its
/// fence explicitly with [super::ForgeRequest::fence].
pub fn fenced<F: Future>(fence: DispatchFence, future: F) -> impl Future<Output = F::Output> {
    AMBIENT.scope(fence, future)
}

/// The ambient fence of the current task, if any.
pub(super) fn ambient() -> Option<DispatchFence> {
    AMBIENT.try_with(DispatchFence::clone).ok()
}

/// A new connection dropped before use because the fence of the request that opened it no longer
/// held. String-free like every other transport failure.
#[derive(Debug)]
pub(super) struct FenceRefused(pub(super) ForgeError);

impl std::fmt::Display for FenceRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("forge credential changed while the connection was opened")
    }
}

impl std::error::Error for FenceRefused {}

/// The fence's error when `error` (or anything it wraps) is a [FenceRefused].
pub(super) fn refused(error: &(dyn std::error::Error + 'static)) -> Option<ForgeError> {
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(FenceRefused(kind)) = error.downcast_ref::<FenceRefused>() {
            return Some(*kind);
        }
        current = error.source();
    }
    None
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The reqwest connector layer that checks the ambient fence once the connection is up.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FenceLayer;

impl<S> tower_layer::Layer<S> for FenceLayer {
    type Service = FenceConnector<S>;

    fn layer(&self, inner: S) -> Self::Service {
        FenceConnector { inner }
    }
}

#[derive(Clone, Debug)]
pub(super) struct FenceConnector<S> {
    inner: S,
}

impl<S, R> tower_service::Service<R> for FenceConnector<S>
where
    S: tower_service::Service<R, Error = BoxError>,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, destination: R) -> Self::Future {
        // hyper-util calls the connector from the request's own future, so the ambient fence of
        // the request that needs this connection is in scope here.
        let fence = ambient();
        let connecting = self.inner.call(destination);
        Box::pin(async move {
            let connection = connecting.await?;
            if let Some(fence) = fence {
                // Dropping the connection here sends nothing: hyper writes only after we return.
                fence
                    .run(|| ())
                    .map_err(|kind| Box::new(FenceRefused(kind)) as BoxError)?;
            }
            Ok(connection)
        })
    }
}
