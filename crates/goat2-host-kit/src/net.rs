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

/// A new TCP socket for `addr`'s family, made under the spawn lock. macOS has no SOCK_CLOEXEC, so
/// socket2 marks the socket close-on-exec in a second call; a child spawned on another thread in
/// between would keep the socket, and with it the port, for its whole life, and the next host on
/// this port would fail with AddrInUse. Spawns outside `spawn_guard` are not covered (see its docs).
fn new_socket(addr: SocketAddr) -> std::io::Result<tokio::net::TcpSocket> {
    goat2_engine_api::spawn_guard::create_locked(|| match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4(),
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6(),
    })
}

fn guard_socket(addr: SocketAddr) -> std::io::Result<tokio::net::TcpSocket> {
    let socket = new_socket(addr)?;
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
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let socket = new_socket(addr)?;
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
    socket.bind(addr)?;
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
    let Some(err) = last else {
        return Err("exclusive bind made no attempts".into());
    };
    Err(if err.kind() == std::io::ErrorKind::AddrInUse {
        format!("port {port} is already used by another server on this machine ({err})")
    } else {
        format!("bind 127.0.0.1:{port}: {err}")
    })
}

fn enable_tcp_nodelay(tcp_stream: &mut tokio::net::TcpStream) {
    if let Err(err) = tcp_stream.set_nodelay(true) {
        tracing::debug!(%err, "failed to set TCP_NODELAY on accepted socket");
    }
}

/// Enable TCP_NODELAY on each accepted connection.
pub fn with_tcp_nodelay(
    listener: tokio::net::TcpListener,
) -> axum::serve::TapIo<tokio::net::TcpListener, fn(&mut tokio::net::TcpStream)> {
    use axum::serve::ListenerExt as _;
    listener.tap_io(enable_tcp_nodelay as fn(&mut tokio::net::TcpStream))
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    /// The host's sockets are made under the spawn lock: macOS has no SOCK_CLOEXEC, so socket2
    /// sets FD_CLOEXEC in a second call, and a child spawned on another thread in between kept the
    /// guard or listener socket (and the port) after the host closed it. Seen as AddrInUse in
    /// `the_port_binds_again_while_the_closed_connection_lingers` beside the keep_awake tests'
    /// spawns (3 of 20 suite runs on macOS, none with one test thread).
    #[test]
    fn the_listener_sockets_are_made_while_no_guarded_spawn_runs() {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        use std::time::Duration;
        let (held_tx, held_rx) = channel();
        let (release_tx, release_rx) = channel::<()>();
        let spawner = std::thread::spawn(move || {
            goat2_engine_api::spawn_guard::spawn_locked(|| {
                held_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        held_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the stand-in spawn holds the lock");
        let (ready_tx, ready_rx) = channel();
        let (done_tx, done_rx) = channel();
        let binder = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .unwrap();
            let _entered = runtime.enter();
            ready_tx.send(()).unwrap();
            let bound = super::bind_exclusive(0)
                .map(|(listener, _guard)| listener.local_addr().unwrap().port());
            done_tx.send(bound).unwrap();
        });
        ready_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the binder is about to bind");
        // Without the lock bind_exclusive finishes in about a millisecond.
        assert_eq!(
            done_rx
                .recv_timeout(Duration::from_millis(300))
                .map(|_| ())
                .unwrap_err(),
            RecvTimeoutError::Timeout,
            "bind_exclusive made its sockets while a guarded spawn was running"
        );
        release_tx.send(()).unwrap();
        spawner.join().unwrap();
        let port = done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("bind_exclusive returns once the spawn is done")
            .expect("binds once the spawn is done");
        binder.join().unwrap();
        assert_ne!(port, 0);
    }

    const PORT_REBIND_PROBE: &str = "GOAT2_TEST_PORT_REBIND_PROBE";

    /// fuck-powershell case tcp-tcb-survives-listener: a host that restarts right after it closed its connections
    /// gets its port back. The server side closes first, so its end of the connection still lingers (FIN_WAIT_2 or
    /// TIME_WAIT) when the new host binds. The body runs in a fresh process of this test binary that runs no other
    /// test: beside the other tests (children they start, their binds) a live socket still held the port and the
    /// rebind failed with AddrInUse (ci:full, 2026-12-12), while a restarted host is a new process with none of them.
    #[test]
    fn the_port_binds_again_while_the_closed_connection_lingers() {
        let name = "net::tests::the_port_binds_again_probe_child";
        let mut probe = std::process::Command::new(std::env::current_exe().unwrap());
        probe
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        goat2_engine_api::process::scrub_host_runtime_env(&mut probe);
        probe.env(PORT_REBIND_PROBE, "1");
        let output = goat2_engine_api::spawn_guard::spawn_locked(|| probe.spawn())
            .unwrap()
            .wait_with_output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "probe {name} failed: {stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout.contains("the_port_binds_again_probe_child passed"),
            "the probe body did not run: {stdout}"
        );
    }

    #[tokio::test]
    async fn the_port_binds_again_probe_child() {
        if std::env::var_os(PORT_REBIND_PROBE).is_none() {
            return;
        }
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
        println!("the_port_binds_again_probe_child passed");
    }
}
