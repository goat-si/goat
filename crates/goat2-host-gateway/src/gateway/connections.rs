//! A listener for addresses anyone can reach: a few connections at a time, each for a limited life.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Sleep;

/// Accepts a few connections at a time; the next one waits, so callers cannot use up the host's file descriptors.
pub(super) struct BoundedConnections<L> {
    listener: L,
    slots: Arc<Semaphore>,
    life: Duration,
}

impl<L> BoundedConnections<L> {
    pub(super) fn new(listener: L, most: usize, life: Duration) -> Self {
        Self {
            listener,
            slots: Arc::new(Semaphore::new(most)),
            life,
        }
    }
}

impl<L: Listener> Listener for BoundedConnections<L> {
    type Io = BoundedConnection<L::Io>;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let slot = self.slots.clone().acquire_owned().await.ok();
        let (stream, addr) = self.listener.accept().await;
        let connection = BoundedConnection {
            stream,
            end: Box::pin(tokio::time::sleep(self.life)),
            _slot: slot,
        };
        (connection, addr)
    }

    fn local_addr(&self) -> std::io::Result<L::Addr> {
        self.listener.local_addr()
    }
}

pub(super) struct BoundedConnection<S> {
    stream: S,
    end: Pin<Box<Sleep>>,
    _slot: Option<OwnedSemaphorePermit>,
}

impl<S> BoundedConnection<S> {
    /// Fails once the connection's life is over. Also wakes a connection that waits for its caller.
    fn alive(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        match self.end.as_mut().poll(cx) {
            Poll::Ready(()) => Err(std::io::ErrorKind::TimedOut.into()),
            Poll::Pending => Ok(()),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for BoundedConnection<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for BoundedConnection<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::Waker;

    #[tokio::test]
    async fn the_next_connection_waits_until_a_slot_is_free() {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let mut one = BoundedConnections::new(tcp, 1, Duration::from_secs(3600));
        let _first = tokio::net::TcpStream::connect(addr).await.unwrap();
        let _second = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (held, _) = one.accept().await;
        assert_eq!(one.slots.available_permits(), 0);
        let mut next = Box::pin(one.accept());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        drop(held);
        next.await;
    }
}
