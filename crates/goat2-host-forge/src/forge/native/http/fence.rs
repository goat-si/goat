//! [FenceLayer] rechecks the explicit [super::ForgeRequest::fence] or ambient [fenced] after
//! DNS, connect, proxy and TLS. A credential revoked during setup must never leave on that
//! connection. Pooled reads can skip the connector, so the client checks their replies too.
//! After this check, hyper-util 0.1.21 still performs the local HTTP/1 handshake, awaits
//! `tx.ready()` and hands off to the writer (`src/client/legacy/client.rs:540-659`, `:278-331`).
//! No network wait remains. Fencing through the first `poll_write` would require socket access,
//! but reqwest 0.12.28 seals `Conn` (`src/connect.rs:1287-1355`).

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use crate::forge::{DispatchFence, ForgeError};

tokio::task_local! {
    static AMBIENT: DispatchFence;
}

/// Set this task's fence for every attempt and new connection. Spawned tasks do not inherit it
/// and must use [super::ForgeRequest::fence] explicitly.
pub fn fenced<F: Future>(fence: DispatchFence, future: F) -> impl Future<Output = F::Output> {
    AMBIENT.scope(fence, future)
}

/// The ambient fence of the current task, if any.
pub(super) fn ambient() -> Option<DispatchFence> {
    AMBIENT.try_with(DispatchFence::clone).ok()
}

/// String-free failure for a new connection discarded before use after a fence refusal.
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
        // hyper-util calls from the request future, where its task-local fence is visible.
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
