//! Go's `WriteTimeout` on a dashboard connection: each request sets a write deadline when its headers have been read
//! (Go's `readRequest` sets the connection's write deadline then), and every write, flush or shutdown after it fails,
//! including one a stalled reader leaves pending, so a client that stops reading cannot hold a connection slot past it.
//!
//! Owner: lane P2-I (dashboard). Ports the write deadline of `net/http`'s `conn.readRequest` for
//! `pen/internal/daemon/dashboard.go:134-142` (`WriteTimeout: 90 * time.Second`).

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

/// The deadline the service sets for the request it serves.
#[derive(Clone, Default)]
pub(crate) struct WriteDeadline(Arc<Mutex<Option<Instant>>>);

impl WriteDeadline {
    /// Writes from now on must finish by `at`.
    pub fn set(&self, at: Instant) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
    }

    fn get(&self) -> Option<Instant> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A stream whose writes obey a [`WriteDeadline`]; reads pass through.
pub(crate) struct DeadlineIo<T> {
    inner: T,
    deadline: WriteDeadline,
    timer: Option<(Instant, Pin<Box<Sleep>>)>,
}

impl<T> DeadlineIo<T> {
    pub fn new(inner: T, deadline: WriteDeadline) -> Self {
        DeadlineIo {
            inner,
            deadline,
            timer: None,
        }
    }

    /// `Ready(Err)` once the deadline passed, else registers a wake-up for it.
    fn check(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Some(at) = self.deadline.get() else {
            return Poll::Pending;
        };
        if self.timer.as_ref().is_none_or(|(t, _)| *t != at) {
            self.timer = Some((at, Box::pin(tokio::time::sleep_until(at))));
        }
        let fired = self
            .timer
            .as_mut()
            .is_some_and(|(_, s)| s.as_mut().poll(cx).is_ready());
        if fired {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "i/o timeout")));
        }
        Poll::Pending
    }

    fn expired(&self) -> bool {
        self.deadline.get().is_some_and(|at| Instant::now() >= at)
    }
}

fn timed_out<R>() -> Poll<io::Result<R>> {
    Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "i/o timeout")))
}

impl<T: AsyncRead + Unpin> AsyncRead for DeadlineIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for DeadlineIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.expired() {
            return timed_out();
        }
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Pending => match self.check(cx) {
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                _ => Poll::Pending,
            },
            done => done,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.expired() {
            return timed_out();
        }
        match Pin::new(&mut self.inner).poll_flush(cx) {
            Poll::Pending => match self.check(cx) {
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                _ => Poll::Pending,
            },
            done => done,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.inner).poll_shutdown(cx) {
            Poll::Pending => match self.check(cx) {
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                _ => Poll::Pending,
            },
            done => done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt as _;

    #[tokio::test(start_paused = true)]
    async fn a_write_the_reader_never_takes_fails_at_the_deadline() {
        // a 1-byte pipe the other end never reads
        let (a, _b) = tokio::io::duplex(1);
        let d = WriteDeadline::default();
        let mut io = DeadlineIo::new(a, d.clone());
        io.write_all(b"x").await.unwrap();
        d.set(Instant::now() + std::time::Duration::from_secs(90));
        let err = io.write_all(b"more than fits").await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            Instant::now() >= d.get().unwrap(),
            "it failed at the deadline, not before"
        );
        assert_eq!(
            io.flush().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[tokio::test(start_paused = true)]
    async fn writes_before_the_deadline_pass() {
        let (a, mut b) = tokio::io::duplex(64);
        let d = WriteDeadline::default();
        d.set(Instant::now() + std::time::Duration::from_secs(90));
        let mut io = DeadlineIo::new(a, d);
        io.write_all(b"ok").await.unwrap();
        let mut got = [0u8; 2];
        tokio::io::AsyncReadExt::read_exact(&mut b, &mut got)
            .await
            .unwrap();
        assert_eq!(&got, b"ok");
    }
}
