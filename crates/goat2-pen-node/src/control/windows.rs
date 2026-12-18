//! The control socket on Windows. Go listens on an AF_UNIX socket there too (`net.Listen("unix", ...)`); tokio has no
//! AF_UNIX on Windows, so a `socket2` listener accepts on its own thread and each connection that got a control slot
//! is bridged to a tokio duplex stream by two threads, one per direction.
//!
//! - Daemon to client: the thread writes what the daemon wrote and, when the daemon half-closes or drops its end,
//!   half-closes the socket. Its sends are bounded by the socket's write timeout, so a client that stops reading
//!   cannot hold it: a send that fails or times out breaks the whole connection (both socket directions shut, the
//!   other thread ends, the daemon reads EOF), as Go's failed write ends a watcher and frees its slot. The [`Tracker`]
//!   counts these threads, so shutdown waits (bounded) until a `stop` or `impl.yield` answer has really been sent
//!   before the process ends.
//! - Client to daemon: the thread waits on the socket in short slices and ends at the client's EOF, once the daemon
//!   dropped its whole end ([`BridgedIo`] marks that), or once the connection broke; a half-close by the daemon
//!   leaves it reading, so the client may keep sending (`CloseWrite`).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:185-199` on Windows, the bridge after
//! `crates/goat2-mesh/src/pen/control_windows.rs` (the client side).

use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use socket2::{Domain, SockAddr, Socket, Type};
use tokio::io::{
    AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf,
};
use tokio::sync::{Mutex, Notify, mpsc};

use super::conn::BoxedIo;

/// Bytes in flight per direction.
const BRIDGE_BUFFER: usize = 64 * 1024;
/// How long the reading thread waits on the socket before it looks whether the daemon dropped its end.
const POLL_SLICE: Duration = Duration::from_millis(100);
/// How long the accept thread sleeps when nothing is waiting.
const ACCEPT_SLICE: Duration = Duration::from_millis(20);
/// Bound on one send to the client.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Counts the bridge threads that still write to their sockets.
#[derive(Clone, Default)]
pub(crate) struct Tracker {
    writing: Arc<AtomicUsize>,
    done: Arc<Notify>,
}

impl Tracker {
    pub async fn wait(&self, bound: Duration) {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            let notified = self.done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.writing.load(Ordering::Acquire) == 0 {
                return;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return;
            }
        }
    }
}

/// The listener: an accept thread feeding a channel.
pub(crate) struct Listener {
    rx: Mutex<mpsc::Receiver<io::Result<Socket>>>,
    closed: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
    tracker: Tracker,
}

/// An accepted socket without a bridge yet.
pub(crate) struct Accepted {
    sock: Socket,
    handle: tokio::runtime::Handle,
    tracker: Tracker,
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
        std::thread::Builder::new()
            .name("pen-control-accept".into())
            .spawn(move || {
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
            })?;
        Ok(Listener {
            rx: Mutex::new(rx),
            closed,
            handle: tokio::runtime::Handle::current(),
            tracker: Tracker::default(),
        })
    }

    pub async fn accept(&self) -> io::Result<Accepted> {
        let sock = self
            .rx
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::other("control listener closed"))??;
        Ok(Accepted {
            sock,
            handle: self.handle.clone(),
            tracker: self.tracker.clone(),
        })
    }

    pub fn tracker(&self) -> Tracker {
        self.tracker.clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// The daemon's end of a bridged connection; dropping it tells the reading thread to end.
struct BridgedIo {
    inner: DuplexStream,
    dropped: Arc<AtomicBool>,
}

impl Drop for BridgedIo {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Release);
    }
}

impl AsyncRead for BridgedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for BridgedIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

impl Accepted {
    /// Starts the two bridge threads; a thread that cannot start is an error (the connection is then closed).
    pub fn bridge(self) -> io::Result<BoxedIo> {
        let Accepted {
            sock,
            handle,
            tracker,
        } = self;
        let (ours, theirs) = tokio::io::duplex(BRIDGE_BUFFER);
        let (mut from_daemon, mut to_daemon) = tokio::io::split(theirs);
        sock.set_read_timeout(Some(POLL_SLICE))?;
        sock.set_write_timeout(Some(SEND_TIMEOUT))?;
        let mut reader = sock.try_clone()?;
        let mut writer = sock;
        let dropped = Arc::new(AtomicBool::new(false));
        let broken = Arc::new(AtomicBool::new(false));
        let (seen_dropped, seen_broken, breaks) = (
            Arc::clone(&dropped),
            Arc::clone(&broken),
            Arc::clone(&broken),
        );
        tracker.writing.fetch_add(1, Ordering::AcqRel);
        let h = handle.clone();
        let t = tracker.clone();
        let wrote = std::thread::Builder::new()
            .name("pen-control-tx".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                let mut failed = false;
                loop {
                    match h.block_on(from_daemon.read(&mut buf)) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if writer.write_all(&buf[..n]).is_err() {
                                failed = true;
                                break;
                            }
                        }
                    }
                }
                if failed {
                    breaks.store(true, Ordering::Release);
                    let _ = writer.shutdown(Shutdown::Both);
                } else {
                    let _ = writer.shutdown(Shutdown::Write);
                }
                t.writing.fetch_sub(1, Ordering::AcqRel);
                t.done.notify_waiters();
            });
        if let Err(e) = wrote {
            tracker.writing.fetch_sub(1, Ordering::AcqRel);
            return Err(e);
        }
        std::thread::Builder::new()
            .name("pen-control-rx".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                while !seen_dropped.load(Ordering::Acquire) && !seen_broken.load(Ordering::Acquire)
                {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if handle.block_on(to_daemon.write_all(&buf[..n])).is_err() {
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
                let _ = handle.block_on(to_daemon.shutdown());
            })?;
        Ok(Box::new(BridgedIo {
            inner: ours,
            dropped,
        }))
    }
}
