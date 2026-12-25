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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upload {
    /// Everything the client sends, then its end of stream.
    Tunnel,
    /// Exactly this many bytes. Whatever follows is never forwarded.
    Exactly(u64),
}

/// Join "client" and "server". Returns when both directions ended, one failed, or nothing moved for too long.
pub fn relay(client: &TcpStream, server: &TcpStream, upload: Upload) -> io::Result<()> {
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
            let most = match upload {
                Upload::Tunnel => u64::MAX,
                Upload::Exactly(bytes) => bytes,
            };
            match copy(client, server, most, &activity) {
                Ok(()) if upload == Upload::Tunnel => {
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
            Ok(()) if upload == Upload::Tunnel => {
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
