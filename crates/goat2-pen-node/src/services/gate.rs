//! The end of one live stream (a `service.dial*` stream or a delivery), shared by whoever may end it: the admission
//! gate, the registration's end, the frame rules, a stopping daemon.
//!
//! [`Gate::close`] is synchronous and final: once it returns, nothing more is written to the program
//! ([`Gated`] holds the gate's read lock through each single write poll, and the close takes the write lock), nothing
//! more is sent to the member ([`GatedLink`] refuses sends), and the session has been told to close (the close hook
//! runs inside it, as Go's `sec.Close` runs before `abort`, `pen/internal/daemon/daemon.go:1315-1319`). A transition
//! that returned (a revoke, the fail-closed state, a replacement) therefore cannot be followed by stream bytes, however
//! the splice task is scheduled.
//!
//! Owner: lane P2-E (services).

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, LinkError};
use tokio::io::AsyncWrite;
use tokio::sync::watch;

/// Runs once inside [`Gate::close`].
type Hook = Box<dyn FnOnce() + Send>;

/// One stream's end, with the reason `R` of whoever ended it first.
pub(crate) struct Gate<R> {
    reason: RwLock<Option<R>>,
    hook: Mutex<Option<Hook>>,
    tx: watch::Sender<bool>,
}

impl<R: Clone + Send + Sync + 'static> Gate<R> {
    pub fn new() -> Arc<Self> {
        Arc::new(Gate {
            reason: RwLock::new(None),
            hook: Mutex::new(None),
            tx: watch::channel(false).0,
        })
    }

    /// Ends the stream for `why` (only the first close counts) and runs the close hook; false when already closed.
    pub fn close(&self, why: R) -> bool {
        {
            let mut r = self.reason.write().unwrap_or_else(|e| e.into_inner());
            if r.is_some() {
                return false;
            }
            *r = Some(why);
        }
        let hook = self.hook.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = hook {
            h();
        }
        self.tx.send_replace(true);
        true
    }

    /// Why it ended, if it did.
    pub fn reason(&self) -> Option<R> {
        self.reason
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Sets what [`Gate::close`] runs; runs it at once (and false) when the stream already ended.
    pub fn on_close(&self, hook: Hook) -> bool {
        let r = self.reason.read().unwrap_or_else(|e| e.into_inner());
        if r.is_some() {
            drop(r);
            hook();
            return false;
        }
        *self.hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
        true
    }

    /// Resolves once the stream ended.
    pub async fn closed(&self) {
        let mut rx = self.tx.subscribe();
        let _ = rx.wait_for(|c| *c).await;
    }
}

/// Closes `link` with `code` now when the link closes synchronously, else on `rt` (Go's `sec.Close`).
pub(crate) fn close_link_now(link: Arc<dyn Link>, code: u16, rt: &tokio::runtime::Handle) {
    if link.close(code).now_or_never().is_none() {
        rt.spawn(async move { link.close(code).await });
    }
}

fn ended() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the stream ended")
}

/// A writer to the program that writes nothing once its gate closed.
pub(crate) struct Gated<'g, W, R> {
    pub inner: W,
    pub gate: &'g Gate<R>,
}

impl<W: AsyncWrite + Unpin, R: Unpin> AsyncWrite for Gated<'_, W, R> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        // held through this one nonblocking poll, so a close waits for a write in progress and none follows it
        let open = this.gate.reason.read().unwrap_or_else(|e| e.into_inner());
        if open.is_some() {
            return Poll::Ready(Err(ended()));
        }
        Pin::new(&mut this.inner).poll_write(cx, b)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let open = this.gate.reason.read().unwrap_or_else(|e| e.into_inner());
        if open.is_some() {
            return Poll::Ready(Err(ended()));
        }
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

/// A session link that sends nothing more to the member once its gate closed.
pub(crate) struct GatedLink<'a, R> {
    pub inner: &'a dyn Link,
    pub gate: &'a Gate<R>,
}

impl<R: Send + Sync> Link for GatedLink<'_, R> {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        if self
            .gate
            .reason
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return Box::pin(async { Err(LinkError::LocalClosed) });
        }
        self.inner.send(p)
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        self.inner.recv()
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.inner.close(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt as _;

    #[tokio::test]
    async fn nothing_is_written_after_the_close_returns() {
        let gate: Arc<Gate<u8>> = Gate::new();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r2 = Arc::clone(&ran);
        assert!(gate.on_close(Box::new(move || {
            r2.store(true, std::sync::atomic::Ordering::SeqCst)
        })));
        let mut out = Vec::new();
        let mut w = Gated {
            inner: &mut out,
            gate: &gate,
        };
        w.write_all(b"a").await.unwrap();
        assert!(gate.close(1));
        assert!(!gate.close(2), "the first reason stays");
        assert!(
            ran.load(std::sync::atomic::Ordering::SeqCst),
            "the hook ran inside the close"
        );
        assert!(w.write_all(b"b").await.is_err());
        assert_eq!(out, b"a");
        assert_eq!(gate.reason(), Some(1));
        let late = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let l2 = Arc::clone(&late);
        assert!(!gate.on_close(Box::new(move || {
            l2.store(true, std::sync::atomic::Ordering::SeqCst)
        })));
        assert!(
            late.load(std::sync::atomic::Ordering::SeqCst),
            "a hook set after the close runs at once"
        );
    }
}
