//! The listener's caps (`Listen`, `listen.go`): connections count against [`TransportConfig::max_sockets`] in all and
//! [`TransportConfig::max_per_ip`] per source from accept, before any request is read, since a connection still
//! sending its headers or its TLS handshake holds memory too. One past a cap is closed at once. Each accepted
//! connection gets fixed kernel buffers ([`SOCKET_BUFFER`]): autotuning would let a client that stops reading hold
//! megabytes, and the kernel's buffers count toward a cgroup's memory limit.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

use super::TransportConfig;
use super::source::source_key;
use crate::contract::SOCKET_BUFFER;
use crate::serve::server::Admission;

#[derive(Debug, Default)]
struct Counts {
    total: usize,
    per_source: HashMap<String, usize>,
}

/// Accept-time connection caps for [`crate::serve::server::serve_on`] (`listen.go` behind the [`Admission`] seam).
#[derive(Debug)]
pub struct CapAdmission {
    counts: Arc<Mutex<Counts>>,
    max_sockets: usize,
    max_per_ip: usize,
}

impl CapAdmission {
    pub fn new(cfg: &TransportConfig) -> Self {
        CapAdmission {
            counts: Arc::default(),
            max_sockets: cfg.max_sockets(),
            max_per_ip: cfg.max_per_ip(),
        }
    }

    pub fn open(&self) -> usize {
        self.counts.lock().unwrap_or_else(|e| e.into_inner()).total
    }
}

struct CapGuard {
    counts: Arc<Mutex<Counts>>,
    key: String,
}

impl Drop for CapGuard {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        c.total -= 1;
        if let Some(n) = c.per_source.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                c.per_source.remove(&self.key);
            }
        }
    }
}

impl Admission for CapAdmission {
    fn admit(&self, stream: &TcpStream, remote: SocketAddr) -> Option<Box<dyn Send>> {
        let key = source_key(remote);
        {
            let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
            let held = c.per_source.get(&key).copied().unwrap_or(0);
            if c.total >= self.max_sockets || held >= self.max_per_ip {
                return None;
            }
            c.total += 1;
            *c.per_source.entry(key.clone()).or_default() += 1;
        }
        let sock = socket2::SockRef::from(stream);
        let _ = sock.set_recv_buffer_size(SOCKET_BUFFER);
        let _ = sock.set_send_buffer_size(SOCKET_BUFFER);
        Some(Box::new(CapGuard {
            counts: Arc::clone(&self.counts),
            key,
        }))
    }
}

/// A listener that caps the connections it hands out (Go's `capListener`).
#[derive(Debug)]
pub struct CapListener {
    inner: TcpListener,
    counts: Arc<Mutex<Counts>>,
    max_sockets: usize,
    max_per_ip: usize,
}

impl CapListener {
    pub fn new(inner: TcpListener, cfg: &TransportConfig) -> Self {
        CapListener {
            inner,
            counts: Arc::default(),
            max_sockets: cfg.max_sockets(),
            max_per_ip: cfg.max_per_ip(),
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    /// Connections open now.
    pub fn open(&self) -> usize {
        self.counts.lock().unwrap_or_else(|e| e.into_inner()).total
    }

    /// The next connection within the caps; one past them is closed and skipped.
    pub async fn accept(&self) -> io::Result<(CapConn, SocketAddr)> {
        loop {
            let (stream, peer) = self.inner.accept().await?;
            let key = source_key(peer);
            {
                let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
                let held = c.per_source.get(&key).copied().unwrap_or(0);
                if c.total >= self.max_sockets || held >= self.max_per_ip {
                    drop(c);
                    drop(stream);
                    continue;
                }
                c.total += 1;
                *c.per_source.entry(key.clone()).or_default() += 1;
            }
            let sock = socket2::SockRef::from(&stream);
            let _ = sock.set_recv_buffer_size(SOCKET_BUFFER);
            let _ = sock.set_send_buffer_size(SOCKET_BUFFER);
            let conn = CapConn {
                stream,
                counts: Arc::clone(&self.counts),
                key,
            };
            return Ok((conn, peer));
        }
    }
}

/// A connection counted by its [`CapListener`] until it is dropped.
#[derive(Debug)]
pub struct CapConn {
    stream: TcpStream,
    counts: Arc<Mutex<Counts>>,
    key: String,
}

impl CapConn {
    pub fn stream(&self) -> &TcpStream {
        &self.stream
    }
}

impl Drop for CapConn {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        c.total -= 1;
        if let Some(n) = c.per_source.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                c.per_source.remove(&self.key);
            }
        }
    }
}

impl AsyncRead for CapConn {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for CapConn {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connections_past_the_caps_are_closed_at_accept() {
        let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = TransportConfig {
            max_sockets: 10,
            max_per_ip: 2,
            ..TransportConfig::default()
        };
        let caps = CapListener::new(ln, &cfg);
        let addr = caps.local_addr().unwrap();
        let _a = TcpStream::connect(addr).await.unwrap();
        let _b = TcpStream::connect(addr).await.unwrap();
        let (first, _) = caps.accept().await.unwrap();
        let (_second, _) = caps.accept().await.unwrap();
        assert_eq!(caps.open(), 2);
        // A third from the same source is closed at accept; once one ends, the next is taken.
        let mut third = TcpStream::connect(addr).await.unwrap();
        let accept = tokio::spawn(async move {
            let got = caps.accept().await.map(|(c, _)| c);
            (caps, got)
        });
        let mut b = [0u8; 1];
        let n = tokio::io::AsyncReadExt::read(&mut third, &mut b)
            .await
            .unwrap_or(0);
        assert_eq!(n, 0, "the connection past the cap was closed");
        drop(first);
        let _fourth = TcpStream::connect(addr).await.unwrap();
        let (caps, got) = accept.await.unwrap();
        assert!(got.is_ok());
        assert_eq!(caps.open(), 2);
    }
}
