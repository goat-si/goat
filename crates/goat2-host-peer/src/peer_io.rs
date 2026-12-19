//! Delivered peer stream wrapper preserving Pen 2 proof bytes and service identity.

use std::pin::Pin;

use tokio::io::{AsyncRead, AsyncWrite};

/// A delivered stream with the bytes the proof read past line 3 put back in front.
pub type PeerIo = Pin<Box<dyn PeerStream>>;

pub trait PeerStream: AsyncRead + AsyncWrite + Send + std::any::Any {}
impl<T: AsyncRead + AsyncWrite + Send + 'static> PeerStream for T {}

struct Prefixed<S> {
    delivery: Option<std::sync::Arc<goat2_mesh::pen::ServiceIdentity>>,
    rest: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.at < self.rest.len() {
            let n = (self.rest.len() - self.at).min(buf.remaining());
            let at = self.at;
            buf.put_slice(&self.rest[at..at + n]);
            self.at += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A peer stream with the caller's first bytes (read with the proof) in front of it.
pub fn peer_io<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(
    rest: Vec<u8>,
    stream: S,
) -> PeerIo {
    Box::pin(Prefixed {
        delivery: None,
        rest,
        at: 0,
        inner: stream,
    })
}

/// Keep Pen's proof on the exact stream that carried it, including while it waits
/// in the listener queue. A node-wide cache would let a reconnect relabel an old stream.
pub fn delivered_peer_io(delivery: goat2_mesh::pen::Delivery) -> PeerIo {
    Box::pin(Prefixed {
        delivery: Some(std::sync::Arc::new(delivery.identity)),
        rest: delivery.rest,
        at: 0,
        inner: delivery.stream,
    })
}

pub fn peer_delivery(io: &PeerIo) -> Option<std::sync::Arc<goat2_mesh::pen::ServiceIdentity>> {
    let stream: &dyn std::any::Any = io.as_ref().get_ref();
    stream
        .downcast_ref::<Prefixed<goat2_mesh::pen::LiveStream>>()?
        .delivery
        .clone()
}
