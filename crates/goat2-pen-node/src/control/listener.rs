//! The control socket's listener: `<home>/control.sock`, AF_UNIX on every OS, removed before it is bound and made
//! private right after (0600 on Unix, the user's own DACL on Windows), or the bind fails (Go's `listenControl`).
//!
//! [`ControlListener::accept`] hands out a [`Pending`] connection; it becomes I/O only once the server granted it a
//! control slot, so a connection over the cap costs nothing (on Windows no bridge is built for it). [`Bridges`] lets
//! shutdown wait until what the daemon wrote has reached the sockets (the Windows bridge writes from its own thread;
//! on Unix a write is the socket write and there is nothing to wait for).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:185-199`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::conn::BoxedIo;

/// An accepted connection not yet turned into I/O.
pub struct Pending {
    #[cfg(unix)]
    inner: tokio::net::UnixStream,
    #[cfg(windows)]
    inner: super::windows::Accepted,
}

impl Pending {
    /// The connection as I/O (on Windows: its bridge starts here).
    pub fn into_io(self) -> io::Result<BoxedIo> {
        #[cfg(unix)]
        {
            Ok(Box::new(self.inner))
        }
        #[cfg(windows)]
        {
            self.inner.bridge()
        }
    }
}

/// Waits for the bridges that still write to their sockets.
#[derive(Clone, Default)]
pub struct Bridges {
    #[cfg(windows)]
    inner: super::windows::Tracker,
}

impl Bridges {
    /// Returns once no bridge writes any more, or after `bound`.
    pub async fn wait(&self, bound: Duration) {
        #[cfg(windows)]
        self.inner.wait(bound).await;
        #[cfg(unix)]
        let _ = bound;
    }
}

/// The bound socket.
pub struct ControlListener {
    #[cfg(unix)]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    inner: super::windows::Listener,
    path: PathBuf,
}

impl std::fmt::Debug for ControlListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlListener")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ControlListener {
    /// Removes a stale socket file, binds, and restricts the file to this user.
    pub fn bind(path: &Path) -> io::Result<Self> {
        let _ = std::fs::remove_file(path);
        #[cfg(unix)]
        let inner = tokio::net::UnixListener::bind(path)?;
        #[cfg(windows)]
        let inner = super::windows::Listener::bind(path)?;
        if let Err(e) = goat2_pen_store::dirs::restrict_file(path) {
            drop(inner);
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
        Ok(ControlListener {
            inner,
            path: path.to_path_buf(),
        })
    }

    /// The next connection.
    pub async fn accept(&self) -> io::Result<Pending> {
        #[cfg(unix)]
        {
            let (s, _) = self.inner.accept().await?;
            Ok(Pending { inner: s })
        }
        #[cfg(windows)]
        {
            Ok(Pending {
                inner: self.inner.accept().await?,
            })
        }
    }

    /// The bridges of this listener's connections.
    pub fn bridges(&self) -> Bridges {
        Bridges {
            #[cfg(windows)]
            inner: self.inner.tracker(),
        }
    }
}
