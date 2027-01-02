//! Pure-Rust async SOCKS4, SOCKS4a, SOCKS5 (RFC 1928 + RFC 1929), and SOCKS5h tunnel dialer.
//!
//! DNS locality follows standard proxy scheme semantics:
//! - `socks4` and `socks5` resolve hostnames locally before connecting through the proxy.
//! - `socks4a` and `socks5h` forward the hostname to the proxy so DNS stays inside the tunnel.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// SOCKS protocol flavor determining framing and DNS resolution locality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocksProtocol {
    Socks4,
    Socks4a,
    Socks5,
    Socks5h,
}

/// Optional proxy credentials (username/password for SOCKS5 RFC 1929; userid for SOCKS4/4a).
#[derive(Clone, PartialEq, Eq)]
pub struct SocksAuth {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for SocksAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocksAuth")
            .field("username", &"<redacted>")
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Performs the SOCKS4/4a/5/5h client handshake over an already-connected proxy stream.
pub async fn handshake<S>(
    stream: &mut S,
    protocol: SocksProtocol,
    target_host: &str,
    target_port: u16,
    auth: Option<&SocksAuth>,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let host = target_host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || target_port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks target host or port is empty",
        ));
    }
    match protocol {
        SocksProtocol::Socks4 => handshake_socks4(stream, host, target_port, auth, false).await,
        SocksProtocol::Socks4a => handshake_socks4(stream, host, target_port, auth, true).await,
        SocksProtocol::Socks5 => handshake_socks5(stream, host, target_port, auth, false).await,
        SocksProtocol::Socks5h => handshake_socks5(stream, host, target_port, auth, true).await,
    }
}

async fn resolve_local_v4(host: &str, port: u16) -> io::Result<Ipv4Addr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    let addrs = tokio::net::lookup_host((host, port)).await?;
    for addr in addrs {
        if let SocketAddr::V4(v4) = addr {
            return Ok(*v4.ip());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "socks4 requires an IPv4 target address",
    ))
}

async fn resolve_local_ip(host: &str, port: u16) -> io::Result<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }
    let mut addrs = tokio::net::lookup_host((host, port)).await?;
    addrs.next().map(|addr| addr.ip()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "socks5 target lookup empty",
        )
    })
}

async fn handshake_socks4<S>(
    stream: &mut S,
    host: &str,
    target_port: u16,
    auth: Option<&SocksAuth>,
    remote_dns: bool,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let userid = auth.map(|a| a.username.as_bytes()).unwrap_or(&[]);
    if userid.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks4 userid contains NUL byte",
        ));
    }
    let mut req = Vec::with_capacity(16 + userid.len() + host.len());
    req.push(0x04); // VN = 4
    req.push(0x01); // CD = CONNECT
    req.extend_from_slice(&target_port.to_be_bytes());

    let parsed_v4 = host.parse::<Ipv4Addr>().ok();
    if let Some(ip) = parsed_v4 {
        req.extend_from_slice(&ip.octets());
        req.extend_from_slice(userid);
        req.push(0x00);
    } else if remote_dns {
        if host.as_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "socks4a target host contains NUL byte",
            ));
        }
        // SOCKS4a sentinel IP 0.0.0.x (x != 0) signals remote domain lookup after USERID NUL.
        req.extend_from_slice(&[0, 0, 0, 1]);
        req.extend_from_slice(userid);
        req.push(0x00);
        req.extend_from_slice(host.as_bytes());
        req.push(0x00);
    } else {
        let ip = resolve_local_v4(host, target_port).await?;
        req.extend_from_slice(&ip.octets());
        req.extend_from_slice(userid);
        req.push(0x00);
    }

    stream.write_all(&req).await?;
    stream.flush().await?;

    let mut reply = [0u8; 8];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("socks4 invalid reply version 0x{:02x}", reply[0]),
        ));
    }
    if reply[1] != 0x5A {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("socks4 connect refused (code 0x{:02x})", reply[1]),
        ));
    }
    Ok(())
}

async fn handshake_socks5<S>(
    stream: &mut S,
    host: &str,
    target_port: u16,
    auth: Option<&SocksAuth>,
    remote_dns: bool,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let methods: &[u8] = if auth.is_some() {
        &[0x00, 0x02]
    } else {
        &[0x00]
    };
    let mut greeting = Vec::with_capacity(2 + methods.len());
    greeting.push(0x05);
    greeting.push(methods.len() as u8);
    greeting.extend_from_slice(methods);
    stream.write_all(&greeting).await?;
    stream.flush().await?;

    let mut selection = [0u8; 2];
    stream.read_exact(&mut selection).await?;
    if selection[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("socks5 invalid greeting version 0x{:02x}", selection[0]),
        ));
    }
    match selection[1] {
        0x00 => {}
        0x02 => {
            let Some(creds) = auth else {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "socks5 proxy requested username/password auth but no credentials configured",
                ));
            };
            socks5_userpass_auth(stream, creds).await?;
        }
        0xFF => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "socks5 proxy rejected all authentication methods",
            ));
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("socks5 proxy selected unsupported auth method 0x{other:02x}"),
            ));
        }
    }

    let mut req = Vec::with_capacity(7 + host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]); // VER=5, CMD=CONNECT, RSV=0
    if let Ok(ip) = host.parse::<IpAddr>() {
        push_socks5_ip(&mut req, ip);
    } else if remote_dns {
        let host_bytes = host.as_bytes();
        let len = u8::try_from(host_bytes.len()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "socks5h target hostname exceeds 255 bytes",
            )
        })?;
        req.push(0x03);
        req.push(len);
        req.extend_from_slice(host_bytes);
    } else {
        let ip = resolve_local_ip(host, target_port).await?;
        push_socks5_ip(&mut req, ip);
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req).await?;
    stream.flush().await?;

    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    if header[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("socks5 invalid reply version 0x{:02x}", header[0]),
        ));
    }
    if header[2] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("socks5 reply reserved byte nonzero 0x{:02x}", header[2]),
        ));
    }
    if header[1] != 0x00 {
        return Err(io::Error::new(
            socks5_reply_error_kind(header[1]),
            format!("socks5 connect failed ({})", socks5_reply_reason(header[1])),
        ));
    }
    // Drain BND.ADDR and BND.PORT completely so no handshake bytes leak into the tunneled stream.
    match header[3] {
        0x01 => {
            let mut v4 = [0u8; 4];
            stream.read_exact(&mut v4).await?;
        }
        0x04 => {
            let mut v6 = [0u8; 16];
            stream.read_exact(&mut v6).await?;
        }
        0x03 => {
            let len = stream.read_u8().await? as usize;
            let mut domain = vec![0u8; len];
            stream.read_exact(&mut domain).await?;
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("socks5 invalid reply address type 0x{other:02x}"),
            ));
        }
    }
    let mut bind_port = [0u8; 2];
    stream.read_exact(&mut bind_port).await?;
    Ok(())
}

async fn socks5_userpass_auth<S>(stream: &mut S, creds: &SocksAuth) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let user = creds.username.as_bytes();
    let pass = creds.password.as_bytes();
    if user.is_empty() || pass.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks5 RFC 1929 requires non-empty username and password",
        ));
    }
    let ulen = u8::try_from(user.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks5 username exceeds 255 bytes",
        )
    })?;
    let plen = u8::try_from(pass.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "socks5 password exceeds 255 bytes",
        )
    })?;
    let mut msg = Vec::with_capacity(3 + user.len() + pass.len());
    msg.push(0x01); // RFC 1929 subnegotiation version
    msg.push(ulen);
    msg.extend_from_slice(user);
    msg.push(plen);
    msg.extend_from_slice(pass);
    stream.write_all(&msg).await?;
    stream.flush().await?;

    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await?;
    if resp[0] != 0x01 || resp[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("socks5 authentication rejected (status 0x{:02x})", resp[1]),
        ));
    }
    Ok(())
}

fn push_socks5_ip(buf: &mut Vec<u8>, ip: IpAddr) {
    match ip {
        IpAddr::V4(v4) => {
            buf.push(0x01);
            buf.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            buf.push(0x04);
            buf.extend_from_slice(&v6.octets());
        }
    }
}

fn socks5_reply_error_kind(code: u8) -> io::ErrorKind {
    match code {
        0x02 => io::ErrorKind::PermissionDenied,
        0x03 | 0x04 => io::ErrorKind::HostUnreachable,
        0x05 => io::ErrorKind::ConnectionRefused,
        0x06 => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    }
}

fn socks5_reply_reason(code: u8) -> &'static str {
    match code {
        0x01 => "general server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unknown reply code",
    }
}

#[cfg(test)]
mod tests {
    use crate::proxy::{ProxyConfig, ProxyEndpoint, ProxyRoute, dial_tcp_via_route};
    use crate::tls::{TlsFailureLogLimiter, default_tls};
    use crate::ws::{NetEnv, dial_ws};
    use futures_util::{SinkExt, StreamExt};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::tungstenite::Message;

    async fn spawn_socks5_server(
        expected_auth: Option<(&'static str, &'static str)>,
        rewrite_domain_to: Option<SocketAddr>,
    ) -> (SocketAddr, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks5");
        let addr = listener.local_addr().expect("local addr");
        let connections = Arc::new(AtomicUsize::new(0));
        let seen_atyps = Arc::new(std::sync::Mutex::new(Vec::new()));
        let conn_clone = Arc::clone(&connections);
        let atyp_clone = Arc::clone(&seen_atyps);
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let conn_clone = Arc::clone(&conn_clone);
                let atyp_clone = Arc::clone(&atyp_clone);
                tokio::spawn(async move {
                    let mut hdr = [0u8; 2];
                    if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 5 {
                        return;
                    }
                    let mut methods = vec![0u8; hdr[1] as usize];
                    if client.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if let Some((want_u, want_p)) = expected_auth {
                        if !methods.contains(&0x02) {
                            let _ = client.write_all(&[5, 0xFF]).await;
                            return;
                        }
                        let _ = client.write_all(&[5, 0x02]).await;
                        let mut v = [0u8; 2];
                        if client.read_exact(&mut v).await.is_err() || v[0] != 1 {
                            return;
                        }
                        let mut u = vec![0u8; v[1] as usize];
                        let _ = client.read_exact(&mut u).await;
                        let plen = client.read_u8().await.unwrap_or(0) as usize;
                        let mut p = vec![0u8; plen];
                        let _ = client.read_exact(&mut p).await;
                        if u != want_u.as_bytes() || p != want_p.as_bytes() {
                            let _ = client.write_all(&[1, 1]).await;
                            return;
                        }
                        let _ = client.write_all(&[1, 0]).await;
                    } else {
                        let _ = client.write_all(&[5, 0]).await;
                    }

                    let mut req = [0u8; 4];
                    if client.read_exact(&mut req).await.is_err() || req[0] != 5 || req[1] != 1 {
                        return;
                    }
                    atyp_clone.lock().unwrap().push(req[3]);
                    let target = match req[3] {
                        1 => {
                            let mut ip = [0u8; 4];
                            let _ = client.read_exact(&mut ip).await;
                            let port = client.read_u16().await.unwrap_or(0);
                            SocketAddr::from((Ipv4Addr::from(ip), port))
                        }
                        3 => {
                            let len = client.read_u8().await.unwrap_or(0) as usize;
                            let mut host = vec![0u8; len];
                            let _ = client.read_exact(&mut host).await;
                            let _port = client.read_u16().await.unwrap_or(0);
                            match rewrite_domain_to {
                                Some(addr) => addr,
                                None => return,
                            }
                        }
                        _ => return,
                    };
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        let _ = client.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    };
                    conn_clone.fetch_add(1, Ordering::SeqCst);
                    let _ = client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await;
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });
        (addr, connections, seen_atyps)
    }

    #[tokio::test]
    async fn socks5_and_socks5h_tunnel_routing_works_end_to_end_for_ws_and_tcp() {
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let ws_addr = ws_listener.local_addr().expect("ws addr");
        tokio::spawn(async move {
            while let Ok((stream, _)) = ws_listener.accept().await {
                tokio::spawn(async move {
                    if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                        while let Some(Ok(msg)) = ws.next().await {
                            if msg.is_text() || msg.is_binary() {
                                let _ = ws.send(msg).await;
                            }
                        }
                    }
                });
            }
        });

        let (proxy_addr, count, atyps) =
            spawn_socks5_server(Some(("corpuser", "corppass")), Some(ws_addr)).await;
        let proxy_cfg =
            ProxyConfig::explicit_url(&format!("socks5h://corpuser:corppass@{proxy_addr}"))
                .expect("proxy cfg");
        let env = NetEnv::system().with_proxy(Arc::new(proxy_cfg));
        let mut ws = dial_ws(
            &env,
            "ws://relay.unresolvable.invalid:443/v1/client/n1",
            &[],
            None,
            true,
            4096,
        )
        .await
        .expect("dial_ws via socks5h");
        ws.send(Message::Text("hello-socks5h".into()))
            .await
            .expect("send");
        let echoed = ws.next().await.expect("msg").expect("ok");
        assert_eq!(echoed, Message::Text("hello-socks5h".into()));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(*atyps.lock().unwrap(), vec![0x03]);

        let (proxy2_addr, count2, atyps2) = spawn_socks5_server(None, None).await;
        let route = ProxyRoute::Proxy(
            ProxyEndpoint::parse(&format!("socks5://{proxy2_addr}")).expect("socks5"),
        );
        let mut io = dial_tcp_via_route(
            "127.0.0.1",
            ws_addr.port(),
            &route,
            &default_tls(),
            &TlsFailureLogLimiter::default(),
            Duration::from_secs(5),
        )
        .await
        .expect("socks5 tcp dial");
        io.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .expect("write");
        assert_eq!(count2.load(Ordering::SeqCst), 1);
        assert_eq!(*atyps2.lock().unwrap(), vec![0x01]);
    }

    #[tokio::test]
    async fn socks4_and_socks4a_handshakes_route_through_tunnel() {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let echo_addr = echo_listener.local_addr().expect("echo addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = echo_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = s.read(&mut buf).await {
                        let _ = s.write_all(&buf[..n]).await;
                    }
                });
            }
        });

        let socks4_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks4");
        let socks4_addr = socks4_listener.local_addr().expect("socks4 addr");
        let seen_domains = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let domains_clone = Arc::clone(&seen_domains);
        tokio::spawn(async move {
            while let Ok((mut client, _)) = socks4_listener.accept().await {
                let domains_clone = Arc::clone(&domains_clone);
                tokio::spawn(async move {
                    let mut head = [0u8; 8];
                    if client.read_exact(&mut head).await.is_err() || head[0] != 4 || head[1] != 1 {
                        return;
                    }
                    let port = u16::from_be_bytes([head[2], head[3]]);
                    let ip = Ipv4Addr::new(head[4], head[5], head[6], head[7]);
                    while client.read_u8().await.unwrap_or(0) != 0 {}
                    let target = if ip.octets()[0..3] == [0, 0, 0] && ip.octets()[3] != 0 {
                        let mut dom = Vec::new();
                        loop {
                            let b = client.read_u8().await.unwrap_or(0);
                            if b == 0 {
                                break;
                            }
                            dom.push(b);
                        }
                        domains_clone
                            .lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(&dom).into_owned());
                        echo_addr
                    } else {
                        SocketAddr::from((ip, port))
                    };
                    if let Ok(mut up) = TcpStream::connect(target).await {
                        let _ = client.write_all(&[0, 0x5A, 0, 0, 0, 0, 0, 0]).await;
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
                    }
                });
            }
        });

        for (scheme, host, port) in [
            ("socks4", "127.0.0.1", echo_addr.port()),
            ("socks4a", "remote.socks4a.invalid", 443),
        ] {
            let route = ProxyRoute::Proxy(
                ProxyEndpoint::parse(&format!("{scheme}://{socks4_addr}")).unwrap(),
            );
            let mut io = dial_tcp_via_route(
                host,
                port,
                &route,
                &default_tls(),
                &TlsFailureLogLimiter::default(),
                Duration::from_secs(5),
            )
            .await
            .expect("socks4/4a connect");
            io.write_all(b"ping").await.expect("write");
            let mut resp = [0u8; 4];
            io.read_exact(&mut resp).await.expect("read");
            assert_eq!(&resp, b"ping");
        }
        assert_eq!(
            *seen_domains.lock().unwrap(),
            vec!["remote.socks4a.invalid".to_owned()]
        );
    }
}
