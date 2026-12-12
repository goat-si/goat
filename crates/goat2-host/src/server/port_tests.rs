use super::test_support::{fake_cfg, reuse_listen};
use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};

#[cfg(windows)]
#[tokio::test]
async fn host_opens_and_reopens_indexes_under_a_long_windows_data_dir() {
    use std::os::windows::ffi::OsStrExt;

    let dir = super::test_support::private_tempdir();
    // Supply the same plain Win32 path a user passes to --data-dir.
    let root = dir.path().to_str().unwrap();
    let root = root.strip_prefix(r"\\?\").unwrap_or(root);
    let data_dir = Path::new(root)
        .join(format!("데이터 [QA] {}", "a".repeat(112)))
        .join("b".repeat(128))
        .join("data");
    assert!(data_dir.as_os_str().encode_wide().count() > 260);

    let first = start(fake_cfg(&data_dir, 0)).await.unwrap();
    let generation = first.ready.generation;
    assert!(read_host_json(&data_dir.join("host.json")).is_some());
    assert!(data_dir.join("cards.sqlite").is_file());
    assert!(data_dir.join("search.sqlite").is_file());
    first.shutdown().await;

    let second = start(fake_cfg(&data_dir, 0)).await.unwrap();
    assert_eq!(second.ready.generation, generation + 1);
    assert!(data_dir.join("cards.sqlite").is_file());
    assert!(data_dir.join("search.sqlite").is_file());
    second.shutdown().await;
}

// GOAT v1 "two servers on one port" (2026-11-18): a server already on *:PORT must keep the
// host off PORT instead of the host listening on 127.0.0.1:PORT beside it.
#[tokio::test]
async fn a_server_already_on_the_port_keeps_the_host_off_it() {
    for wildcard in [
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        #[cfg(unix)]
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    ] {
        let Ok(other) = reuse_listen(wildcard) else {
            continue; // no IPv6 here
        };
        let port = other.local_addr().unwrap().port();
        let dir = super::test_support::private_tempdir();
        match start(fake_cfg(dir.path(), port)).await {
            Err(StartError::Failed(e)) => assert!(e.contains("already used"), "{e}"),
            Err(e) => panic!("{wildcard}: {e}"),
            Ok(running) => {
                running.shutdown().await;
                panic!("{wildcard}: the host listened beside another server on port {port}");
            }
        }
        assert!(
            read_host_json(&dir.path().join("host.json")).is_none(),
            "a host that did not serve writes no host.json"
        );
    }
}

// The other direction: while the host runs, a stray server cannot take its loopback port, nor
// the wildcard address that captured v1's clients; and whatever else binds (Linux lets [::1]
// and [::] in beside bound-only guards), 127.0.0.1 clients keep reaching this host.
#[tokio::test]
async fn while_the_host_runs_no_other_server_listens_on_its_port() {
    let dir = super::test_support::private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let port = running.ready.port;
    // Loopback everywhere; the wildcard on unix only (Windows lets a wildcard bind in beside
    // the exclusive loopback listener, which cannot capture loopback clients).
    let mut refused: Vec<std::net::IpAddr> = vec![Ipv4Addr::LOCALHOST.into()];
    if cfg!(unix) {
        refused.push(Ipv4Addr::UNSPECIFIED.into());
    }
    for ip in refused {
        let addr = SocketAddr::new(ip, port);
        match reuse_listen(addr) {
            Ok(_) => panic!("a second server listened on {addr} beside the host"),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {}
            // Winsock refuses a bind on an exclusive address with WSAEACCES.
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(e) => panic!("{addr}: {e}"),
        }
    }
    let mut others = Vec::new();
    for ip in [Ipv6Addr::UNSPECIFIED, Ipv6Addr::LOCALHOST] {
        // Refused on macOS; allowed on Linux. Either way it must not capture 127.0.0.1.
        if let Ok(other) = reuse_listen(SocketAddr::new(ip.into(), port)) {
            others.push(other);
        }
    }
    for _ in 0..5 {
        let health: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{port}/health"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["instance"], running.instance.as_str());
    }
    drop(others);
    let instance = running.instance.as_str().to_owned();
    running.shutdown().await;
    released_by_this_host(port, &instance).await;
}

/// After shutdown nothing of this host listens on `port`. The bind is retried until a
/// deadline: the port counts as released only when the bind succeeds, or when an HTTP server
/// that is not this host instance answers on it (under load another test in this binary can
/// bind port 0 and be handed the freed port). A timeout or a refused connection proves
/// nothing (a silent listener or a bound-only guard of this host looks the same, and another
/// test's short client socket lets go quickly), so it is retried; at the deadline it fails.
async fn released_by_this_host(port: u16, instance: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(500))
        .build()
        .unwrap();
    loop {
        let why = match reuse_listen(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
            Ok(listener) => return drop(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                match client
                    .get(format!("http://127.0.0.1:{port}/health"))
                    .send()
                    .await
                {
                    Ok(response) => match response.json::<serde_json::Value>().await {
                        Ok(h) if h["instance"] == instance => {
                            "this host still answers /health".to_owned()
                        }
                        // Another host instance, or an HTTP server that is not a host.
                        _ => return,
                    },
                    Err(e) => format!("in use, /health gave no answer: {e}"),
                }
            }
            Err(e) => panic!("127.0.0.1:{port}: {e}"),
        };
        assert!(
            std::time::Instant::now() < deadline,
            "127.0.0.1:{port} not released after shutdown: {why}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await; // discipline-allow: test-fixed-sleep moved unchanged from server.rs; poll interval under a deadline
    }
}

/// A local non-loopback address (no packet is sent), if this machine has one.
fn lan_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

// Review r1 finding 1: on macOS a server can still bind a LAN address at the host's port. It
// never receives loopback connections: 127.0.0.1:PORT keeps reaching this host.
#[tokio::test]
async fn a_server_on_a_lan_address_at_the_port_never_gets_loopback_clients() {
    let Some(ip) = lan_ip() else { return };
    let dir = super::test_support::private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let port = running.ready.port;
    let other = reuse_listen(SocketAddr::new(ip, port));
    for _ in 0..5 {
        let health: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{port}/health"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["instance"], running.instance.as_str());
    }
    drop(other);
    running.shutdown().await;
}
