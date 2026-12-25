//! The sockets of one relayed sign-in's callback listener: `127.0.0.1` and, at the same port, `[::1]`.
//!
//! Both are loopback addresses by number, so nothing outside this machine reaches them, and no name lookup decides where
//! an answer goes. `127.0.0.1` stays the redirect whenever the machine has it, so a client registration made for it stays
//! valid; `[::1]` is the redirect of a machine without it.

use std::io::{Error, ErrorKind, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};

/// Which loopback address took a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoopbackHost {
    V4,
    V6,
}

impl LoopbackHost {
    /// The address as a URL and a `Host` header write it.
    pub(crate) fn literal(self) -> &'static str {
        match self {
            Self::V4 => "127.0.0.1",
            Self::V6 => "[::1]",
        }
    }
}

/// At least one of the two sockets is open.
pub(crate) struct LoopbackSockets<L = TcpListener> {
    v4: Option<L>,
    v6: Option<L>,
}

impl<L> LoopbackSockets<L> {
    /// The address named in the redirect.
    pub(crate) fn redirect_host(&self) -> LoopbackHost {
        match self.v4 {
            Some(_) => LoopbackHost::V4,
            None => LoopbackHost::V6,
        }
    }

    #[cfg(test)]
    pub(crate) fn each(&self) -> impl Iterator<Item = &L> {
        self.v4.iter().chain(self.v6.iter())
    }
}

impl LoopbackSockets {
    /// The next connection and the address it came in on.
    pub(crate) async fn accept(&self) -> Result<(TcpStream, LoopbackHost)> {
        async fn next(listener: Option<&TcpListener>) -> Result<TcpStream> {
            match listener {
                Some(listener) => listener.accept().await.map(|(stream, _)| stream),
                None => std::future::pending().await,
            }
        }
        tokio::select! {
            stream = next(self.v4.as_ref()) => Ok((stream?, LoopbackHost::V4)),
            stream = next(self.v6.as_ref()) => Ok((stream?, LoopbackHost::V6)),
        }
    }
}

/// Whether the machine lacks the address family or the address, as opposed to a port in use or a refused permission.
fn is_missing_address(error: &Error) -> bool {
    #[cfg(unix)]
    let no_family = error.raw_os_error() == Some(libc::EAFNOSUPPORT);
    // WSAEAFNOSUPPORT.
    #[cfg(not(unix))]
    let no_family = error.raw_os_error() == Some(10047);
    no_family
        || matches!(
            error.kind(),
            ErrorKind::AddrNotAvailable | ErrorKind::Unsupported
        )
}

/// Opens `127.0.0.1` and then `[::1]` at `port` (0: the system picks). `[::1]` missing or taken there leaves `127.0.0.1`
/// alone. `[::1]` alone is used only when the machine has no `127.0.0.1`: any other failure is the caller's to handle,
/// so a port that another program holds on `127.0.0.1` is never the port of a redirect.
pub(crate) fn bind_both<L>(
    port: u16,
    mut bind: impl FnMut(IpAddr, u16) -> Result<(u16, L)>,
) -> Result<(u16, LoopbackSockets<L>)> {
    match bind(Ipv4Addr::LOCALHOST.into(), port) {
        Ok((port, v4)) => {
            let v6 = bind(Ipv6Addr::LOCALHOST.into(), port).ok().map(|(_, l)| l);
            Ok((port, LoopbackSockets { v4: Some(v4), v6 }))
        }
        Err(error) if is_missing_address(&error) => {
            let (port, v6) = bind(Ipv6Addr::LOCALHOST.into(), port)?;
            Ok((
                port,
                LoopbackSockets {
                    v4: None,
                    v6: Some(v6),
                },
            ))
        }
        Err(error) => Err(error),
    }
}

/// [bind_both] on this machine.
pub(crate) fn bind_loopback(port: u16) -> Result<(u16, LoopbackSockets)> {
    bind_both(port, |ip, port| {
        let listener = std::net::TcpListener::bind(SocketAddr::from((ip, port)))?;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        Ok((listener.local_addr()?.port(), listener))
    })
}

/// Bounded backoff (ms) when reclaiming a preferred port that our own replaced listener just
/// closed: another thread in this process may have forked a child that holds a `SOCK_CLOEXEC` copy
/// of the closed listener descriptor until `execve()` runs, keeping the port briefly in
/// `AddrInUse`. Total wait is at most 100 ms before falling back to an ephemeral port.
pub(crate) const PREFERRED_PORT_RECLAIM_BACKOFF_MS: &[u64] = &[0, 1, 2, 5, 10, 20, 30, 32];

pub(crate) async fn bind_preferred_or_ephemeral<T, F>(
    preferred: u16,
    retry_on_addr_in_use: bool,
    mut bind: F,
) -> Result<(u16, T)>
where
    F: FnMut(u16) -> Result<(u16, T)>,
{
    match bind(preferred) {
        Ok(bound) => return Ok(bound),
        Err(err) if retry_on_addr_in_use && err.kind() == ErrorKind::AddrInUse => {}
        Err(_) => return bind(0),
    }
    for &delay_ms in PREFERRED_PORT_RECLAIM_BACKOFF_MS {
        if delay_ms == 0 {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        match bind(preferred) {
            Ok(bound) => return Ok(bound),
            Err(err) if err.kind() == ErrorKind::AddrInUse => continue,
            Err(_) => break,
        }
    }
    bind(0)
}
