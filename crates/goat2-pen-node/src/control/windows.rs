//! The control socket on Windows. Go listens on an AF_UNIX socket there too (`net.Listen("unix", ...)`); tokio has no
//! AF_UNIX on Windows, so a `socket2` listener accepts on its own thread and each connection is bridged to a tokio
//! duplex stream by two threads, one per direction. The reading thread waits on the socket in short slices, so it
//! ends soon after the other thread saw the daemon drop or half-close its end; the writing thread's sends are bounded
//! by the socket's write timeout, so a client that stops reading cannot hold it.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:185-199` on Windows, the bridge after
//! `crates/goat2-mesh/src/pen/control_windows.rs` (the client side).

use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use socket2::{Domain, SockAddr, Socket, Type};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{Mutex, mpsc};

use super::conn::BoxedIo;

/// Bytes in flight per direction.
const BRIDGE_BUFFER: usize = 64 * 1024;
/// How long the reading thread waits on the socket before it looks whether the daemon is done.
const POLL_SLICE: Duration = Duration::from_millis(100);
/// How long the accept thread sleeps when nothing is waiting.
const ACCEPT_SLICE: Duration = Duration::from_millis(20);
/// Bound on one send to the client.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// The listener: an accept thread feeding a channel.
pub(crate) struct Listener {
    rx: Mutex<mpsc::Receiver<io::Result<Socket>>>,
    closed: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let s = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        s.bind(&SockAddr::unix(path)?)?;
        s.listen(128)?;
        s.set_nonblocking(true)?;
        let (tx, rx) = mpsc::channel(16);
        let closed = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&closed);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match s.accept() {
                    Ok((c, _)) => {
                        let ready = c.set_nonblocking(false).map(|()| c);
                        if tx.blocking_send(ready).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(ACCEPT_SLICE)
                    }
                    Err(e) => {
                        if tx.blocking_send(Err(e)).is_err() {
                            return;
                        }
                        std::thread::sleep(ACCEPT_SLICE);
                    }
                }
            }
        });
        Ok(Listener {
            rx: Mutex::new(rx),
            closed,
            handle: tokio::runtime::Handle::current(),
        })
    }

    pub async fn accept(&self) -> io::Result<BoxedIo> {
        let s = self
            .rx
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::other("control listener closed"))??;
        Ok(Box::new(bridge(s, &self.handle)?))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

fn bridge(sock: Socket, handle: &tokio::runtime::Handle) -> io::Result<tokio::io::DuplexStream> {
    let (ours, theirs) = tokio::io::duplex(BRIDGE_BUFFER);
    let (mut from_daemon, mut to_daemon) = tokio::io::split(theirs);
    sock.set_read_timeout(Some(POLL_SLICE))?;
    sock.set_write_timeout(Some(SEND_TIMEOUT))?;
    let mut reader = sock.try_clone()?;
    let mut writer = sock;
    let done = Arc::new(AtomicBool::new(false));
    let seen_done = Arc::clone(&done);
    let h = handle.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        while !seen_done.load(Ordering::Acquire) {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if h.block_on(to_daemon.write_all(&buf[..n])).is_err() {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        let _ = h.block_on(to_daemon.shutdown());
    });
    let h = handle.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match h.block_on(from_daemon.read(&mut buf)) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if writer.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = writer.shutdown(Shutdown::Write);
        done.store(true, Ordering::Release);
    });
    Ok(ours)
}
