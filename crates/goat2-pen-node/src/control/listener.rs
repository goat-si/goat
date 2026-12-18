//! The control socket's listener: `<home>/control.sock`, AF_UNIX on every OS, removed before it is bound and made
//! private right after (0600 on Unix, the user's own DACL on Windows), or the bind fails (Go's `listenControl`).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:185-199`.

use std::io;
use std::path::{Path, PathBuf};

use super::conn::BoxedIo;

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
    pub async fn accept(&self) -> io::Result<BoxedIo> {
        #[cfg(unix)]
        {
            let (s, _) = self.inner.accept().await?;
            Ok(Box::new(s))
        }
        #[cfg(windows)]
        {
            self.inner.accept().await
        }
    }
}

