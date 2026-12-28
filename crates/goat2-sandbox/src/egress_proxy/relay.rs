//! Copies bytes between two connections until both sides are done.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A connection without a byte in either direction for this long is closed.
const IDLE: Duration = Duration::from_secs(15 * 60);
const TICK: Duration = Duration::from_secs(20);

/// A place among a limited number of connections, given back when dropped.
#[derive(Debug)]
pub struct Slot(Arc<AtomicUsize>);

impl Slot {
    pub fn take(used: &Arc<AtomicUsize>, most: usize) -> Option<Self> {
        used.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
            (now < most).then_some(now + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(used)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Activity {
    begun: Instant,
    last: AtomicU64,
}

impl Activity {
    fn note(&self) {
        let now = u64::try_from(self.begun.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last.store(now, Ordering::Relaxed);
    }

    fn idle(&self) -> bool {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.begun.elapsed().saturating_sub(last) > IDLE
    }
}

/// How the client's direction ends.
#[derive(Clone, Copy)]
pub(crate) enum Upload<'a> {
    Inspect(&'a super::ProxyServer, &'a super::Target, &'a [u8]),
    /// A named loopback forwarder, outside the HTTP proxy.
    #[cfg(target_os = "linux")]
    Tunnel,
    /// Exactly this many bytes. Whatever follows is never forwarded.
    Exactly(u64),
}

/// Join "client" and "server". Returns when both directions ended, one failed, or nothing moved for too long.
pub fn relay(client: &TcpStream, server: &TcpStream, upload: Upload<'_>) -> io::Result<()> {
    for stream in [client, server] {
        stream.set_read_timeout(Some(TICK))?;
        stream.set_write_timeout(Some(IDLE))?;
        stream.set_nodelay(true)?;
    }
    let activity = Activity {
        begun: Instant::now(),
        last: AtomicU64::new(0),
    };
    let close = || {
        let _ = client.shutdown(Shutdown::Both);
        let _ = server.shutdown(Shutdown::Both);
    };
    std::thread::scope(|scope| {
        let up = std::thread::Builder::new().spawn_scoped(scope, || {
            let result = match upload {
                Upload::Inspect(proxy, target, early) => {
                    inspect(client, server, proxy, target, early, &activity)
                }
                #[cfg(target_os = "linux")]
                Upload::Tunnel => copy(client, server, u64::MAX, &activity),
                Upload::Exactly(bytes) => copy(client, server, bytes, &activity),
            };
            match result {
                Ok(()) if !matches!(upload, Upload::Exactly(_)) => {
                    let _ = server.shutdown(Shutdown::Write);
                }
                Ok(()) => {}
                Err(_) => close(),
            }
        });
        if let Err(error) = up {
            close();
            return Err(error);
        }
        match copy(server, client, u64::MAX, &activity) {
            Ok(()) if !matches!(upload, Upload::Exactly(_)) => {
                let _ = client.shutdown(Shutdown::Write);
            }
            // The answer is complete, or the connection broke.
            _ => close(),
        }
        Ok(())
    })
}

fn copy(
    mut from: &TcpStream,
    mut to: &TcpStream,
    mut left: u64,
    activity: &Activity,
) -> io::Result<()> {
    let mut buffer = [0u8; 16 * 1024];
    while left > 0 {
        let most = usize::try_from(left)
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        match from.read(&mut buffer[..most]) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                activity.note();
                to.write_all(&buffer[..n])?;
                activity.note();
                left -= n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if activity.idle() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Never pass a partial HTTP head upstream. The first TLS handshake starts an
/// record stream. Plain HTTP stays in inspected mode for the whole connection.
fn inspect(
    mut client: &TcpStream,
    mut server: &TcpStream,
    proxy: &super::ProxyServer,
    target: &super::Target,
    early: &[u8],
    activity: &Activity,
) -> io::Result<()> {
    let mut pending = early.to_vec();
    let mut first = true;
    let mut left = 0u64;
    let mut buf = [0; 8192];
    loop {
        if left > 0 && !pending.is_empty() {
            let count = pending
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            server.write_all(&pending[..count])?;
            pending.drain(..count);
            left -= count as u64;
            continue;
        }
        if first && pending.first() == Some(&22) {
            client.set_read_timeout(Some(super::HEAD_DEADLINE))?;
            let mut handshake = true;
            return super::tls::forward(
                pending.as_slice().chain(client),
                server,
                || proxy.permits(target),
                || {
                    activity.note();
                    if handshake {
                        client.set_read_timeout(Some(IDLE))?;
                        handshake = false;
                    }
                    Ok(())
                },
            );
        }
        if let Some(end) = super::head_end(&pending) {
            let body = (end <= super::MAX_HEAD_BYTES)
                .then(|| super::parse_head(&pending[..end]))
                .flatten()
                .and_then(|head| head.tunnel_body(target))
                .filter(|_| proxy.permits(target))
                .ok_or(io::ErrorKind::PermissionDenied)?;
            server.write_all(&pending[..end])?;
            pending.drain(..end);
            first = false;
            left = body;
            continue;
        }
        if pending.len() >= super::MAX_HEAD_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match client.read(&mut buf) {
            Ok(0) if left == 0 && pending.is_empty() => return Ok(()),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                activity.note();
                pending.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && !activity.idle()
                    && proxy.permits(target) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}
