//! A fake push gateway for tests: an in-process HTTPS server on 127.0.0.1 with a fresh rcgen certificate (for
//! `127.0.0.1` and `localhost`) that speaks HTTP/2, HTTP/1.1 or both (by ALPN), records every request and answers
//! each with a test's responder. Clients trust it through [`Gateway::roots`], so the providers' production rule
//! (https only, verified certificates) holds in tests too. Uses no crate-internal paths, so the integration tests
//! include this file with `#[path]`.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{HeaderMap, Request, Response, Version};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::RootCertStore;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

/// One request the gateway saw.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub version: Version,
    pub path: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Seen {
    /// A header's value, empty when absent.
    pub fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

/// The gateway's answer to one request.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Waits this long before answering (response header timeouts).
    pub delay: Duration,
}

impl Reply {
    pub fn status(status: u16) -> Self {
        Reply {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            delay: Duration::ZERO,
        }
    }

    pub fn body(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Reply {
            body: body.into(),
            ..Reply::status(status)
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// Answers a request; the number is how many earlier requests went to the same path.
pub type Responder = Arc<dyn Fn(&Seen, usize) -> Reply + Send + Sync>;

pub fn responder(f: impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static) -> Responder {
    Arc::new(f)
}

/// What the gateway offers in ALPN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpn {
    H2,
    Http1,
    Both,
    /// No ALPN at all: the connection speaks HTTP/1.1.
    None,
}

/// A running fake gateway; dropping it (or [`Gateway::close`]) stops the listener and every connection.
pub struct Gateway {
    /// `https://127.0.0.1:<port>`.
    pub url: String,
    /// Trusts this gateway's certificate only.
    pub roots: RootCertStore,
    seen: Arc<Mutex<Vec<Seen>>>,
    connections: Arc<AtomicUsize>,
    stall: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Gateway {
    pub async fn start(alpn: Alpn, respond: Responder) -> Gateway {
        let cert = rcgen::generate_simple_self_signed(vec![
            "127.0.0.1".to_string(),
            "localhost".to_string(),
        ])
        .expect("test certificate");
        let cert_der: CertificateDer<'static> = cert.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let mut roots = RootCertStore::empty();
        roots.add(cert_der.clone()).expect("test root");

        #[allow(deprecated)]
        // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key)
            .expect("server certificate");
        config.alpn_protocols = match alpn {
            Alpn::H2 => vec![b"h2".to_vec()],
            Alpn::Http1 => vec![b"http/1.1".to_vec()],
            Alpn::Both => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
            Alpn::None => Vec::new(),
        };
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("https://{}", listener.local_addr().expect("addr"));

        let seen = Arc::new(Mutex::new(Vec::new()));
        let per_path = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let stall = Arc::new(AtomicBool::new(false));
        let task = {
            let seen = seen.clone();
            let connections = connections.clone();
            let stall = stall.clone();
            tokio::spawn(async move {
                // Connection tasks live in this set, so aborting the accept task ends them all.
                let mut conns = JoinSet::new();
                loop {
                    let Ok((tcp, _)) = listener.accept().await else {
                        return;
                    };
                    connections.fetch_add(1, Ordering::SeqCst);
                    if stall.load(Ordering::SeqCst) {
                        // Held open without a TLS handshake until the gateway stops.
                        conns.spawn(async move {
                            let _held = tcp;
                            std::future::pending::<()>().await;
                        });
                        continue;
                    }
                    let acceptor = acceptor.clone();
                    let respond = respond.clone();
                    let seen = seen.clone();
                    let per_path = per_path.clone();
                    conns.spawn(async move {
                        let Ok(tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
                        let svc = service_fn(move |req: Request<Incoming>| {
                            let respond = respond.clone();
                            let seen = seen.clone();
                            let per_path = per_path.clone();
                            async move {
                                let method = req.method().to_string();
                                let version = req.version();
                                let path = req.uri().path().to_string();
                                let headers = req.headers().clone();
                                let body = req
                                    .into_body()
                                    .collect()
                                    .await
                                    .map(|b| b.to_bytes().to_vec())
                                    .unwrap_or_default();
                                let s = Seen {
                                    method,
                                    version,
                                    path,
                                    headers,
                                    body,
                                };
                                let n = {
                                    let mut m = per_path.lock().expect("lock");
                                    let n = m.entry(s.path.clone()).or_insert(0);
                                    *n += 1;
                                    *n - 1
                                };
                                seen.lock().expect("lock").push(s.clone());
                                let reply = respond(&s, n);
                                if !reply.delay.is_zero() {
                                    tokio::time::sleep(reply.delay).await;
                                }
                                let mut resp = Response::builder().status(reply.status);
                                for (k, v) in &reply.headers {
                                    resp = resp.header(k.as_str(), v.as_str());
                                }
                                Ok::<_, std::convert::Infallible>(
                                    resp.body(Full::new(Bytes::from(reply.body)))
                                        .expect("response"),
                                )
                            }
                        });
                        let io = TokioIo::new(tls);
                        if h2 {
                            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(io, svc)
                                .await;
                        } else {
                            let _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(io, svc)
                                .await;
                        }
                    });
                }
            })
        };
        Gateway {
            url,
            roots,
            seen,
            connections,
            stall,
            task,
        }
    }

    /// A gateway that answers 200 to everything; redirect and SSRF tests assert it sees nothing.
    pub async fn counting() -> Gateway {
        Gateway::start(Alpn::Both, responder(|_, _| Reply::status(200))).await
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("lock").clone()
    }

    /// Requests to paths starting with `prefix`.
    pub fn count(&self, prefix: &str) -> usize {
        self.seen()
            .iter()
            .filter(|s| s.path.starts_with(prefix))
            .count()
    }

    /// TCP connections accepted so far.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// Connections accepted from now on never get a TLS handshake (a dial stuck in it).
    pub fn stall_new_connections(&self) {
        self.stall.store(true, Ordering::SeqCst);
    }

    /// Stops the listener and drops every open connection.
    pub fn close(&self) {
        self.task.abort();
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A settable wall clock (Go's `pushTestClock`, starting at Unix 1 800 000 000).
pub struct TestClock {
    t: Mutex<SystemTime>,
}

impl TestClock {
    pub fn new() -> Arc<TestClock> {
        Arc::new(TestClock {
            t: Mutex::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
        })
    }

    pub fn get(&self) -> SystemTime {
        *self.t.lock().expect("lock")
    }

    pub fn unix(&self) -> i64 {
        self.get()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("after 1970")
            .as_secs() as i64
    }

    pub fn advance(&self, d: Duration) {
        let mut t = self.t.lock().expect("lock");
        *t += d;
    }
}

/// Decodes one unpadded base64url JWT segment as JSON.
pub fn decode_segment(seg: &str) -> serde_json::Value {
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(seg)
        .expect("jwt segment is base64url");
    serde_json::from_slice(&raw).expect("jwt segment is JSON")
}

/// Fails when `text` holds any of the secrets (Go's `pushAssertNoSecret`).
#[track_caller]
pub fn assert_no_secret(text: &str, secrets: &[&str]) {
    for s in secrets {
        assert!(
            s.is_empty() || !text.contains(s),
            "error text leaks a secret ({} bytes)",
            s.len()
        );
    }
}
