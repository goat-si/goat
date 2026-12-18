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

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};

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

/// Closes `link` with `code` (Go's `sec.Close`): one owned close future, first polled here inside `rt` (the caller may be
/// a plain thread, and a link's close may spawn), then, when it is not done, the same future runs on `rt`. A second
/// close would be wrong: a link that marks itself closed before its close frame is written ignores later calls.
pub(crate) fn close_link_now(link: Arc<dyn Link>, code: u16, rt: &tokio::runtime::Handle) {
    let _entered = rt.enter();
    let mut close: Pin<Box<dyn Future<Output = ()> + Send>> =
        Box::pin(async move { link.close(code).await });
    let mut cx = Context::from_waker(futures_util::task::noop_waker_ref());
    if close.as_mut().poll(&mut cx).is_pending() {
        rt.spawn(close);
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
        // The gate's read lock is held through each nonblocking poll of the send, its first (which builds the
        // inner send) included, so a send never makes progress once the gate closed.
        let mut sending: Option<BoxFuture<'a, Result<(), LinkError>>> = None;
        Box::pin(std::future::poll_fn(move |cx| {
            let open = self.gate.reason.read().unwrap_or_else(|e| e.into_inner());
            if open.is_some() {
                return Poll::Ready(Err(LinkError::LocalClosed));
            }
            sending
                .get_or_insert_with(|| self.inner.send(p))
                .as_mut()
                .poll(cx)
        }))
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

    /// A link whose close marks it closed, then writes its close frame only on a later poll (as a mux uplink's does),
    /// and spawns while closing (as a socket's does).
    #[derive(Default)]
    struct SlowClose {
        closing: std::sync::atomic::AtomicBool,
        frames: Mutex<Vec<u16>>,
    }

    impl Link for SlowClose {
        fn send<'a>(&'a self, _: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
            Box::pin(async { Ok(()) })
        }

        fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
            Box::pin(std::future::pending())
        }

        fn close(&self, code: u16) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                if self.closing.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                tokio::spawn(async {});
                tokio::task::yield_now().await;
                self.frames.lock().unwrap().push(code);
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_close_from_a_plain_thread_finishes_its_one_close() {
        let link = Arc::new(SlowClose::default());
        let (l, rt) = (
            Arc::clone(&link) as Arc<dyn Link>,
            tokio::runtime::Handle::current(),
        );
        // a plain thread (no runtime context), as a transition may run on one
        std::thread::spawn(move || close_link_now(l, 4401, &rt))
            .join()
            .unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while link.frames.lock().unwrap().is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the close frame was never written"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(
            *link.frames.lock().unwrap(),
            vec![4401],
            "one close, finished"
        );
    }

    #[tokio::test]
    async fn a_send_built_before_the_close_sends_nothing_after_it() {
        let (ours, peer) = goat2_pen_net::conn::pipe();
        let gate: Arc<Gate<()>> = Gate::new();
        let gated = GatedLink {
            inner: &*ours,
            gate: &gate,
        };
        let send = gated.send(b"late");
        assert!(gate.close(()));
        assert!(send.await.is_err());
        ours.close(1000).await;
        assert!(
            peer.recv().await.is_err(),
            "the peer got nothing before the close"
        );
    }
}
