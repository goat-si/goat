use std::convert::Infallible;
use std::sync::Mutex as StdMutex;

use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::service::Body;

/// A relay that answers `/healthz`, echoes request bodies on `/echo`, and on `/upgrade` answers 101 and echoes the
/// upgraded stream; it records the peers it saw.
#[derive(Default)]
struct FakeRelay {
    peers: StdMutex<Vec<(Peer, bool)>>,
    /// Signalled when `/slow` starts handling a request.
    slow_started: Arc<tokio::sync::Notify>,
}

fn body(s: &'static str) -> Body {
    Full::new(Bytes::from_static(s.as_bytes()))
        .map_err(|e: Infallible| match e {})
        .boxed()
}

impl FakeRelay {
    fn answer(
        &self,
        req: Request<Incoming>,
        peer: Peer,
        admin: bool,
    ) -> BoxFuture<'static, Response<Body>> {
        self.peers.lock().unwrap().push((peer, admin));
        let slow_started = Arc::clone(&self.slow_started);
        Box::pin(async move {
            match req.uri().path() {
                "/echo" => {
                    let b = req.into_body().collect().await.map(|b| b.to_bytes());
                    match b {
                        Ok(b) => {
                            Response::new(Full::new(b).map_err(|e: Infallible| match e {}).boxed())
                        }
                        Err(_) => Response::builder()
                            .status(400)
                            .body(body("bad body"))
                            .unwrap(),
                    }
                }
                "/upgrade" => {
                    tokio::spawn(async move {
                        if let Ok(up) = hyper::upgrade::on(req).await {
                            let mut io = TokioIo::new(up);
                            let mut buf = [0u8; 64];
                            while let Ok(n) = io.read(&mut buf).await {
                                if n == 0 || io.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    });
                    Response::builder()
                        .status(101)
                        .header("connection", "upgrade")
                        .header("upgrade", "echo")
                        .body(body(""))
                        .unwrap()
                }
                "/slow" => {
                    slow_started.notify_one();
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    Response::new(body("slow done"))
                }
                _ => Response::new(body(if admin { "admin" } else { "public" })),
            }
        })
    }
}

impl RelayService for FakeRelay {
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        self.answer(req, peer, false)
    }
    fn serve_admin(
        &self,
        req: Request<Incoming>,
        peer: Peer,
    ) -> BoxFuture<'static, Response<Body>> {
        self.answer(req, peer, true)
    }
    fn close(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

struct Server {
    addr: SocketAddr,
    relay: Arc<FakeRelay>,
    stop: watch::Sender<bool>,
    done: tokio::task::JoinHandle<()>,
}

async fn start(settings: ConnSettings) -> Server {
    let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = ln.local_addr().unwrap();
    let relay = Arc::new(FakeRelay::default());
    let (stop, rx) = watch::channel(false);
    let r: Arc<dyn RelayService> = relay.clone();
    let done = tokio::spawn(async move {
        let mut conns = tokio::task::JoinSet::new();
        let mut stop_rx = rx.clone();
        loop {
            tokio::select! {
                acc = ln.accept() => {
                    let (s, remote) = acc.unwrap();
                    conns.spawn(serve_conn(s, remote, settings.clone(), r.clone(), rx.clone(), None));
                }
                _ = stop_rx.wait_for(|s| *s) => break,
            }
        }
        while conns.join_next().await.is_some() {}
    });
    Server {
        addr,
        relay,
        stop,
        done,
    }
}

fn plain(listener: Listener, read_timeout: Duration) -> ConnSettings {
    ConnSettings {
        listener,
        tls: None,
        read_timeout,
        write_timeout: (listener == Listener::Public).then_some(WRITE_TIMEOUT),
    }
}

async fn raw(addr: SocketAddr, request: &[u8]) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(request).await.unwrap();
    let mut out = Vec::new();
    match tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out))
        .await
        .expect("the server neither answered nor closed")
    {
        Ok(_) => {}
        // When the server rejects oversized headers and closes with unread request bytes still in flight,
        // macOS/BSD sends TCP RST immediately after delivering the HTTP/1.1 431 response.
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && !out.is_empty() => {}
        Err(e) => panic!("reading the answer: {e:?}"),
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn p3d_public_and_admin_requests_reach_their_handler_with_the_peer() {
    let s = start(plain(Listener::Public, DEFAULT_READ_TIMEOUT)).await;
    let a = start(plain(Listener::Admin, DEFAULT_READ_TIMEOUT)).await;
    let got = raw(
        s.addr,
        b"GET /x HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        got.starts_with("HTTP/1.1 200 OK") && got.ends_with("public"),
        "{got}"
    );
    let got = raw(
        a.addr,
        b"GET /x HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(got.ends_with("admin"), "{got}");
    let peers = s.relay.peers.lock().unwrap().clone();
    assert_eq!(peers.len(), 1);
    assert!(!peers[0].0.tls && peers[0].0.remote.ip().is_loopback() && !peers[0].1);
}

#[tokio::test]
async fn p3d_a_request_body_slower_than_the_read_timeout_is_cut_off() {
    let s = start(plain(Listener::Public, Duration::from_millis(200))).await;
    let mut c = TcpStream::connect(s.addr).await.unwrap();
    c.write_all(b"POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 10\r\n\r\nab")
        .await
        .unwrap();
    let mut out = Vec::new();
    let started = std::time::Instant::now();
    let r = tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut out)).await;
    assert!(r.is_ok(), "the connection outlived its read timeout");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(150) && waited < Duration::from_secs(3),
        "{waited:?}"
    );
    assert!(
        !String::from_utf8_lossy(&out).contains("ab"),
        "the cut body was echoed"
    );
}

/// relaycmd_test.go TestUpgradedSocketsOutliveTheHTTPServersReadTimeout, at the connection level.
#[tokio::test]
async fn p3d_upgraded_sockets_outlive_the_read_and_write_timeouts() {
    let s = start(ConnSettings {
        listener: Listener::Public,
        tls: None,
        read_timeout: Duration::from_millis(150),
        write_timeout: Some(Duration::from_millis(150)),
    })
    .await;
    let mut c = TcpStream::connect(s.addr).await.unwrap();
    c.write_all(
        b"GET /upgrade HTTP/1.1\r\nHost: h\r\nConnection: upgrade\r\nUpgrade: echo\r\n\r\n",
    )
    .await
    .unwrap();
    let mut head = vec![0u8; 512];
    let n = c.read(&mut head).await.unwrap();
    assert!(
        String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101"),
        "{:?}",
        String::from_utf8_lossy(&head[..n])
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    c.write_all(b"still here").await.unwrap();
    let mut buf = [0u8; 10];
    tokio::time::timeout(Duration::from_secs(5), c.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"still here");
}

#[tokio::test]
async fn p3d_headers_past_go_max_header_bytes_are_refused() {
    let s = start(plain(Listener::Public, DEFAULT_READ_TIMEOUT)).await;
    let ok_pad = "a".repeat(7 << 10);
    let got = raw(
        s.addr,
        format!("GET /x HTTP/1.1\r\nHost: h\r\nX-Pad: {ok_pad}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .await;
    assert!(
        got.starts_with("HTTP/1.1 200"),
        "{}",
        &got[..got.len().min(80)]
    );
    let big_pad = "a".repeat(16 << 10);
    let got = raw(
        s.addr,
        format!("GET /x HTTP/1.1\r\nHost: h\r\nX-Pad: {big_pad}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .await;
    assert!(
        got.starts_with("HTTP/1.1 431"),
        "{}",
        &got[..got.len().min(80)]
    );
}

#[tokio::test]
async fn p3d_shutdown_lets_the_request_in_flight_finish_then_closes() {
    let s = start(plain(Listener::Public, DEFAULT_READ_TIMEOUT)).await;
    let mut c = TcpStream::connect(s.addr).await.unwrap();
    c.write_all(b"GET /slow HTTP/1.1\r\nHost: h\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), s.relay.slow_started.notified())
        .await
        .expect("the handler never started");
    s.stop.send(true).unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    let out = String::from_utf8_lossy(&out);
    assert!(
        out.starts_with("HTTP/1.1 200") && out.ends_with("slow done"),
        "{out}"
    );
    tokio::time::timeout(Duration::from_secs(5), s.done)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn p3d_tls_connections_are_served_and_marked_tls() {
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cf, kf) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cf, ck.cert.pem()).unwrap();
    std::fs::write(&kf, ck.signing_key.serialize_pem()).unwrap();
    let cfg = super::super::tls::static_server_config(&cf, &kf).unwrap();
    let s = start(ConnSettings {
        listener: Listener::Public,
        tls: Some(TlsAcceptor::from(cfg)),
        read_timeout: DEFAULT_READ_TIMEOUT,
        write_timeout: Some(WRITE_TIMEOUT),
    })
    .await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ck.cert.der().clone()).unwrap();
    let mut client = rustls::ClientConfig::builder_with_provider(super::super::tls::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
    let tcp = TcpStream::connect(s.addr).await.unwrap();
    let name = rustls_pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let mut tls = connector.connect(name, tcp).await.unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    tls.write_all(b"GET /x HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    assert!(String::from_utf8_lossy(&out).ends_with("public"));
    assert!(s.relay.peers.lock().unwrap()[0].0.tls);
}

#[tokio::test]
async fn p3d_a_stalled_tls_handshake_does_not_hold_shutdown() {
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cf, kf) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cf, ck.cert.pem()).unwrap();
    std::fs::write(&kf, ck.signing_key.serialize_pem()).unwrap();
    let cfg = super::super::tls::static_server_config(&cf, &kf).unwrap();
    let s = start(ConnSettings {
        listener: Listener::Public,
        tls: Some(TlsAcceptor::from(cfg)),
        read_timeout: DEFAULT_READ_TIMEOUT,
        write_timeout: Some(WRITE_TIMEOUT),
    })
    .await;
    let _silent = TcpStream::connect(s.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    s.stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), s.done)
        .await
        .unwrap()
        .unwrap();
}
