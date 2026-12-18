//! One accepted connection: the optional TLS handshake, hyper's HTTP/1.1 server with upgrades, and the timeouts
//! Go's `http.Server` puts on plain requests (`relaycmd.go:537-541`): 10 s for the headers, the read timeout (30 s)
//! for the whole request, and on the public listener a 30 s write timeout, all cleared once the relay upgrades the
//! connection (an answer of 101), as Go's WebSocket accept does. The TLS handshake gets Go's
//! `tlsHandshakeTimeout`, the smallest of those (10 s).
//!
//! Differences from Go, all on the side of closing sooner: an idle keep-alive connection is closed when the read
//! timeout of its last request runs out (Go's idle timeout is 60 s), and the read timeout counts from when the
//! headers were read rather than from the first byte.

use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::StatusCode;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Instant, Sleep};
use tokio_rustls::TlsAcceptor;

use crate::contract::MAX_HEADER_BYTES;
use crate::service::{Peer, RelayService};

/// `ReadHeaderTimeout` and the TLS handshake bound.
pub const READ_HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// The public listener's `ReadTimeout` and `WriteTimeout` unless set.
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Go's `http.Server` reads up to `MaxHeaderBytes` plus 4096 bytes of slack before it refuses the headers.
const MAX_HEADER_BUF: usize = MAX_HEADER_BYTES + 4096;

#[derive(Default)]
struct Deadlines {
    read: Option<Instant>,
    write: Option<Instant>,
}

/// The deadlines of one connection, shared by its IO and its request handler.
#[derive(Clone, Default)]
pub struct DeadlineHandle(Arc<Mutex<Deadlines>>);

impl DeadlineHandle {
    fn with<R>(&self, f: impl FnOnce(&mut Deadlines) -> R) -> R {
        match self.0.lock() {
            Ok(mut d) => f(&mut d),
            Err(poisoned) => f(&mut poisoned.into_inner()),
        }
    }

    /// Sets (or with `None` clears) both deadlines.
    pub fn set(&self, read: Option<Instant>, write: Option<Instant>) {
        self.with(|d| {
            d.read = read;
            d.write = write;
        });
    }

    fn read(&self) -> Option<Instant> {
        self.with(|d| d.read)
    }

    fn write(&self) -> Option<Instant> {
        self.with(|d| d.write)
    }
}

/// A stream whose reads and writes fail with `TimedOut` once their deadline passes (Go's `SetReadDeadline`,
/// `SetWriteDeadline`).
pub struct TimedIo<S> {
    inner: S,
    deadlines: DeadlineHandle,
    read_timer: Option<(Instant, Pin<Box<Sleep>>)>,
    write_timer: Option<(Instant, Pin<Box<Sleep>>)>,
    /// The connection's place in the accept-time caps (`listen.go` `capConn`): it lives as long as the stream,
    /// so an upgraded socket keeps holding it until it closes.
    _admission: Option<Box<dyn Send>>,
}

impl<S> TimedIo<S> {
    /// Holds `admission` until the stream (or the socket it is upgraded to) is dropped.
    pub fn holding(mut self, admission: Option<Box<dyn Send>>) -> Self {
        self._admission = admission;
        self
    }

    pub fn new(inner: S, deadlines: DeadlineHandle) -> Self {
        TimedIo {
            inner,
            deadlines,
            read_timer: None,
            write_timer: None,
            _admission: None,
        }
    }
}

/// Whether `deadline` has passed; when it has not, arms `timer` so the task wakes at it.
fn expired(
    deadline: Option<Instant>,
    timer: &mut Option<(Instant, Pin<Box<Sleep>>)>,
    cx: &mut Context<'_>,
) -> bool {
    let Some(at) = deadline else {
        *timer = None;
        return false;
    };
    match timer {
        Some((armed, sleep)) if *armed == at => sleep.as_mut().poll(cx).is_ready(),
        _ => {
            let mut sleep = Box::pin(tokio::time::sleep_until(at));
            let done = sleep.as_mut().poll(cx).is_ready();
            *timer = Some((at, sleep));
            done
        }
    }
}

/// Whether a deadline is set and has passed: Go fails every read or write after it, even one that would not block.
fn passed(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|at| Instant::now() >= at)
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "i/o timeout")
}

impl<S: AsyncRead + Unpin> AsyncRead for TimedIo<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let me = &mut *self;
        if passed(me.deadlines.read()) {
            return Poll::Ready(Err(timed_out()));
        }
        match Pin::new(&mut me.inner).poll_read(cx, buf) {
            Poll::Ready(r) => Poll::Ready(r),
            Poll::Pending => {
                if expired(me.deadlines.read(), &mut me.read_timer, cx) {
                    Poll::Ready(Err(timed_out()))
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TimedIo<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let me = &mut *self;
        if passed(me.deadlines.write()) {
            return Poll::Ready(Err(timed_out()));
        }
        match Pin::new(&mut me.inner).poll_write(cx, data) {
            Poll::Ready(r) => Poll::Ready(r),
            Poll::Pending => {
                if expired(me.deadlines.write(), &mut me.write_timer, cx) {
                    Poll::Ready(Err(timed_out()))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let me = &mut *self;
        match Pin::new(&mut me.inner).poll_flush(cx) {
            Poll::Ready(r) => Poll::Ready(r),
            Poll::Pending => {
                if expired(me.deadlines.write(), &mut me.write_timer, cx) {
                    Poll::Ready(Err(timed_out()))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let me = &mut *self;
        if passed(me.deadlines.write()) {
            return Poll::Ready(Err(timed_out()));
        }
        match Pin::new(&mut me.inner).poll_write_vectored(cx, bufs) {
            Poll::Ready(r) => Poll::Ready(r),
            Poll::Pending => {
                if expired(me.deadlines.write(), &mut me.write_timer, cx) {
                    Poll::Ready(Err(timed_out()))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// Which listener a connection came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listener {
    /// The public listener: [`RelayService::serve`], with a write timeout.
    Public,
    /// The admin listener: [`RelayService::serve_admin`], plain, without a write timeout (Go's admin
    /// `http.Server` sets none).
    Admin,
}

/// How a connection is served.
#[derive(Clone)]
pub struct ConnSettings {
    pub listener: Listener,
    pub tls: Option<TlsAcceptor>,
    pub read_timeout: Duration,
    /// [`WRITE_TIMEOUT`] on the public listener, none on the admin one.
    pub write_timeout: Option<Duration>,
}

/// Serves one connection until it ends, is upgraded, or `shutdown` turns true; then hyper finishes the request in
/// flight and closes it (Go's `Shutdown`, bounded by the caller).
pub async fn serve_conn(
    stream: TcpStream,
    remote: SocketAddr,
    settings: ConnSettings,
    relay: Arc<dyn RelayService>,
    mut shutdown: watch::Receiver<bool>,
    admission: Option<Box<dyn Send>>,
) {
    let deadlines = DeadlineHandle::default();
    match &settings.tls {
        None => {
            let io = TimedIo::new(stream, deadlines.clone()).holding(admission);
            run_http(
                io,
                remote,
                false,
                &settings,
                relay,
                deadlines,
                &mut shutdown,
            )
            .await;
        }
        Some(acceptor) => {
            let handshake = tokio::time::timeout(READ_HEADER_TIMEOUT, acceptor.accept(stream));
            // The place in the caps is held through the handshake and then by the stream.
            let admission = admission;
            let tls = tokio::select! {
                r = handshake => match r {
                    Ok(Ok(tls)) => tls,
                    _ => return,
                },
                _ = shutdown.wait_for(|s| *s) => return,
            };
            let io = TimedIo::new(tls, deadlines.clone()).holding(admission);
            run_http(io, remote, true, &settings, relay, deadlines, &mut shutdown).await;
        }
    }
}

async fn run_http<S>(
    io: TimedIo<S>,
    remote: SocketAddr,
    tls: bool,
    settings: &ConnSettings,
    relay: Arc<dyn RelayService>,
    deadlines: DeadlineHandle,
    shutdown: &mut watch::Receiver<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let peer = Peer { remote, tls };
    let listener = settings.listener;
    let read_timeout = settings.read_timeout;
    let write_timeout = settings.write_timeout;
    let service = service_fn(move |req| {
        let now = Instant::now();
        let write = write_timeout.map(|t| now + t);
        deadlines.set(Some(now + read_timeout), write);
        let answer = match listener {
            Listener::Public => relay.serve(req, peer),
            Listener::Admin => relay.serve_admin(req, peer),
        };
        let deadlines = deadlines.clone();
        async move {
            let resp = answer.await;
            if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
                deadlines.set(None, None);
            }
            Ok::<_, Infallible>(resp)
        }
    });
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(READ_HEADER_TIMEOUT)
        .max_buf_size(MAX_HEADER_BUF);
    let conn = builder
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades();
    tokio::pin!(conn);
    tokio::select! {
        _ = conn.as_mut() => return,
        _ = shutdown.wait_for(|s| *s) => {}
    }
    conn.as_mut().graceful_shutdown();
    let _ = conn.await;
}

#[cfg(test)]
mod tests;
