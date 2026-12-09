//! The host's loopback listener: the exclusive bind of `127.0.0.1:<port>` and the kernel send
//! buffer bound of UI and agent connections, moved out of goat2-host's `server.rs` and `ws/mod.rs`
//! (PART_HOT Wave 2 W2-boot). goat2-host re-exports them at their old paths.

#[cfg(unix)]
use std::net::Ipv6Addr;
use std::net::{Ipv4Addr, SocketAddr};

/// Kernel send buffer of each connection (set on the listening socket, which accepted sockets
/// inherit). The host's per-connection queue cap only bounds memory if the kernel cannot hold
/// megabytes more: Linux autotunes loopback buffers up to tcp_wmem (4 MiB on lidge), so a client
/// that stopped reading got about 4 MB before the cap filled (P5-N, owner option a).
/// Linux doubles the requested value for its own bookkeeping, so the ceiling there is 512 KiB.
pub const WS_SEND_BUFFER_BYTES: u32 = 256 * 1024;

/// Bound the kernel send buffer of a socket that will listen for UI and agent connections.
pub fn bound_send_buffer(socket: &tokio::net::TcpSocket) -> std::io::Result<()> {
    socket.set_send_buffer_size(WS_SEND_BUFFER_BYTES)
}

/// Sockets that keep the host's loopback port to itself; dropped with the server.
pub struct PortGuard {
    _sockets: Vec<tokio::net::TcpSocket>,
}

fn guard_socket(addr: SocketAddr) -> std::io::Result<tokio::net::TcpSocket> {
    let socket = match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    // Unix only: on Windows SO_REUSEADDR would let another socket take the port over.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    Ok(socket)
}

#[cfg(unix)]
fn try_bind_exclusive(port: u16) -> std::io::Result<(tokio::net::TcpListener, PortGuard)> {
    let any4 = guard_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
    let port = any4.local_addr()?.port();
    let mut sockets = vec![any4];
    for ip in [Ipv6Addr::UNSPECIFIED, Ipv6Addr::LOCALHOST] {
        match guard_socket(SocketAddr::from((ip, port))) {
            Ok(socket) => sockets.push(socket),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => return Err(err),
            // No IPv6 on this machine: nothing can listen there either.
            Err(_) => {}
        }
    }
    let socket = guard_socket(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    bound_send_buffer(&socket)?;
    let listener = socket.listen(1024)?;
    Ok((listener, PortGuard { _sockets: sockets }))
}

/// Windows: Winsock lets a later SO_REUSEADDR socket take an address over and lets wildcard and
/// specific binds coexist by default. A wildcard probe (no options) fails when another server
/// holds 0.0.0.0 at the port; the listener then binds 127.0.0.1 with SO_EXCLUSIVEADDRUSE, so no
/// other socket can bind it or a wildcard covering it while it is open.
#[cfg(windows)]
fn try_bind_exclusive(port: u16) -> std::io::Result<(tokio::net::TcpListener, PortGuard)> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
    let probe = guard_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
    let port = probe.local_addr()?.port();
    drop(probe);
    let socket = tokio::net::TcpSocket::new_v4()?;
    let on: i32 = 1;
    // SAFETY: a valid socket handle, an i32 option value and its size.
    let rc = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&on as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    bound_send_buffer(&socket)?;
    Ok((
        socket.listen(1024)?,
        PortGuard {
            _sockets: Vec::new(),
        },
    ))
}

/// Listen on 127.0.0.1:`port` (0 = a free port) so that loopback clients of this port reach only
/// this host.
///
/// GOAT v1's "two servers on one port" (PRD /lifecycle, seen 2026-11-18): the app listened on
/// *:3773, and a stray headless server binding 127.0.0.1:3773 with SO_REUSEADDR (Node and tokio
/// set it) was let in beside it on macOS; loopback clients then talked to the stray server and got
/// 401. On unix the host first binds (never listens on) 0.0.0.0, [::] and [::1] at the port, then
/// listens on 127.0.0.1: binding the guards fails when a server already listens on the port's
/// wildcard or loopback addresses, and the 127.0.0.1 listener (no SO_REUSEPORT) cannot be shared.
/// On macOS the guards also keep later wildcard binds off the port. Not covered, and not needed by
/// GOAT: a server on another address of this machine (a LAN address, or [::1] on Linux) at the
/// same port cannot receive connections to 127.0.0.1, which is the only address GOAT clients use
/// (`host.json` port, `ws://127.0.0.1`, `http://127.0.0.1/mcp`), and clients check `/health`'s
/// instance besides.
pub fn bind_exclusive(port: u16) -> Result<(tokio::net::TcpListener, PortGuard), String> {
    // A free port picked for 0.0.0.0 may be taken on [::]; pick again a few times.
    let attempts = if port == 0 { 8 } else { 1 };
    let mut last = None;
    for _ in 0..attempts {
        match try_bind_exclusive(port) {
            Ok(bound) => return Ok(bound),
            Err(err) => last = Some(err),
        }
    }
    let err = last.expect("at least one attempt");
    Err(if err.kind() == std::io::ErrorKind::AddrInUse {
        format!("port {port} is already used by another server on this machine ({err})")
    } else {
        format!("bind 127.0.0.1:{port}: {err}")
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    /// fuck-powershell case tcp-tcb-survives-listener: a host that restarts right after it closed its connections
    /// gets its port back. The server side closes first, so its end of the connection still lingers (FIN_WAIT_2 or
    /// TIME_WAIT) when the new host binds.
    #[tokio::test]
    async fn the_port_binds_again_while_the_closed_connection_lingers() {
        let (listener, guard) = super::bind_exclusive(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        drop(accepted);
        assert_eq!(
            client.read(&mut [0u8; 1]).await.unwrap(),
            0,
            "server closed first"
        );
        drop((client, listener, guard));
        let (again, _guard) =
            super::bind_exclusive(port).expect("the restarted host binds its port");
        assert_eq!(again.local_addr().unwrap().port(), port);
    }
}
