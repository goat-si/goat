use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

async fn connect(proxy: SocketAddr, host: &str, port: u16) -> (TcpStream, u8) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut greet = [0; 2];
    s.read_exact(&mut greet).await.unwrap();
    assert_eq!(greet, [5, 0]);
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut reply = [0; 10];
    s.read_exact(&mut reply).await.unwrap();
    (s, reply[1])
}
#[tokio::test]
async fn proxy_relay_refusal_policy_and_shutdown() {
    let upstream = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await.unwrap();
        let mut buf = [0; 4];
        stream.read_exact(&mut buf).await.unwrap();
        stream.write_all(&buf).await.unwrap();
    });
    let allowed = Arc::new(AtomicBool::new(true));
    let flag = allowed.clone();
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy: Arc::new(move || AgentPolicy {
            agent_access: flag.load(Ordering::SeqCst),
            blocked_hosts: vec![],
            capture_redaction: None,
        }),
        lookup: None,
    })
    .await
    .unwrap();
    assert!(proxy.proxy_url().starts_with("socks5://127.0.0.1:"));
    let (mut stream, code) = connect(proxy.addr, "127.0.0.1", port).await;
    assert_eq!(code, 0);
    stream.write_all(b"ping").await.unwrap();
    let mut buf = [0; 4];
    stream.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ping");
    server.await.unwrap();
    let (_, code) = connect(proxy.addr, "10.0.0.1", port).await;
    assert_eq!(code, 2);
    allowed.store(false, Ordering::SeqCst);
    let (_, code) = connect(proxy.addr, "127.0.0.1", port).await;
    assert_eq!(code, 2);
    let addr = proxy.addr;
    proxy.close().await;
    // Another test may bind the freed port at once: what must be gone is a SOCKS answer there.
    if let Ok(mut stream) = TcpStream::connect(addr).await {
        let _ = stream.write_all(&[5, 1, 0]).await;
        let mut greet = [0; 2];
        let answered = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            stream.read_exact(&mut greet),
        )
        .await;
        assert!(
            !matches!(answered, Ok(Ok(_)) if greet == [5, 0]),
            "the proxy still answers after close"
        );
    }
}
#[tokio::test]
async fn proxy_refuses_blocked_dns() {
    let lookup: Arc<Lookup> = Arc::new(|_, p| {
        Box::pin(async move { Ok(vec![SocketAddr::new("10.0.0.1".parse().unwrap(), p)]) })
    });
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy: Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: vec![],
            capture_redaction: None,
        }),
        lookup: Some(lookup),
    })
    .await
    .unwrap();
    let (_, code) = connect(proxy.addr, "example.org", 80).await;
    assert_eq!(code, 2);
    proxy.close().await;
}

#[tokio::test]
async fn drop_stops_listener_and_connections() {
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy: Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: vec![],
            capture_redaction: None,
        }),
        lookup: None,
    })
    .await
    .unwrap();
    let addr = proxy.addr;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(&[5, 1, 0]).await.unwrap();
    let mut response = [0; 2];
    stream.read_exact(&mut response).await.unwrap();
    drop(proxy);
    // A connect to a closed loopback port is refused at once on Unix but only after about 2 s on
    // Windows (it retries the SYN), so the bound leaves room for a few attempts there.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if TcpStream::connect(addr).await.is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut byte = [0; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn rejects_unsupported_socks_requests() {
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: false,
        authorize_loopback: None,
        policy: Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: vec![],
            capture_redaction: None,
        }),
        lookup: None,
    })
    .await
    .unwrap();
    for (req, expected) in [([5, 2, 0, 1], 7), ([5, 1, 0, 9], 8)] {
        let mut s = TcpStream::connect(proxy.addr).await.unwrap();
        s.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0; 2];
        s.read_exact(&mut greeting).await.unwrap();
        s.write_all(&req).await.unwrap();
        let mut reply = [0; 10];
        s.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], expected);
    }
    proxy.close().await;
}

/// A WebSocket's grant travels on another channel than its connection and may come second.
#[tokio::test]
async fn a_loopback_connection_waits_for_its_own_grant_and_no_other() {
    let upstream = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    let granted = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(tokio::sync::Notify::new());
    let (flag, seen) = (granted.clone(), asked.clone());
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: Some(Arc::new(move |_: &str, asked_port: u16| {
            seen.notify_one();
            asked_port == port && flag.load(Ordering::SeqCst)
        })),
        policy: Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: vec![],
            capture_redaction: None,
        }),
        lookup: None,
    })
    .await
    .unwrap();
    // Granted only after the proxy was asked and said no once.
    let grant = async {
        asked.notified().await;
        granted.store(true, Ordering::SeqCst);
    };
    let ((_stream, code), ()) = tokio::join!(connect(proxy.addr, "127.0.0.1", port), grant);
    assert_eq!(code, 0);
    let other = if port == 1 { 2 } else { port - 1 };
    let (_, code) = connect(proxy.addr, "127.0.0.1", other).await;
    assert_eq!(code, 2);
}
