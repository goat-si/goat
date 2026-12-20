//! P3-D --autocert: the HTTP client instant-acme talks to the CA through (AcmeHttpClient: hyper http1 over
//! tokio-rustls, TLS 1.2+, no redirects followed, bounded bodies, a per-request deadline), against loopback hyper
//! servers with their own test CA.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use goat2_pen_relay::serve::acme::AcmeHttpClient;
use http_body_util::{BodyExt as _, Full};
use hyper::{Request, Response, StatusCode};
use instant_acme::{BodyWrapper, HttpClient as _};
use rcgen::{CertificateParams, IsCa, Issuer, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// A test CA and a server certificate for 127.0.0.1 and localhost.
fn test_pki() -> (
    CertificateDer<'static>,
    CertificateDer<'static>,
    PrivateKeyDer<'static>,
) {
    let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let params =
        CertificateParams::new(vec!["127.0.0.1".to_owned(), "localhost".to_owned()]).unwrap();
    let cert = params.signed_by(&key, &issuer).unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    (ca_cert.der().clone(), cert.der().clone(), key)
}

fn roots(ca: &CertificateDer<'static>) -> Arc<rustls::RootCertStore> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.clone()).unwrap();
    Arc::new(roots)
}

async fn handle(req: Request<hyper::body::Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_owned();
    let reply = |status: StatusCode, body: Vec<u8>| {
        Response::builder()
            .status(status)
            .header("x-test", "yes")
            .body(Full::new(Bytes::from(body)))
            .unwrap()
    };
    Ok(match path.as_str() {
        "/hello" => reply(StatusCode::OK, b"hi".to_vec()),
        "/echo" => {
            let target = req.uri().to_string();
            let host = req
                .headers()
                .get("host")
                .map(|h| h.to_str().unwrap().to_owned())
                .unwrap_or_default();
            let content_type = req
                .headers()
                .get("content-type")
                .map(|h| h.to_str().unwrap().to_owned())
                .unwrap_or_default();
            let method = req.method().to_string();
            let body = req.into_body().collect().await.unwrap().to_bytes();
            let json = serde_json::json!({
                "method": method, "target": target, "host": host, "contentType": content_type,
                "body": String::from_utf8(body.to_vec()).unwrap(),
            });
            reply(StatusCode::OK, serde_json::to_vec(&json).unwrap())
        }
        "/redirect" => Response::builder()
            .status(StatusCode::FOUND)
            .header("location", "/hello")
            .body(Full::new(Bytes::new()))
            .unwrap(),
        "/big" => reply(StatusCode::OK, vec![b'x'; 2048]),
        "/slow" => {
            // discipline-allow: test-fixed-sleep the fake server stalls past the client's request timeout
            tokio::time::sleep(Duration::from_secs(30)).await;
            reply(StatusCode::OK, Vec::new())
        }
        _ => reply(StatusCode::NOT_FOUND, Vec::new()),
    })
}

/// A loopback HTTPS server; returns its address and the CA that signed it.
async fn server() -> (SocketAddr, CertificateDer<'static>) {
    let (ca, cert, key) = test_pki();
    let mut config =
        rustls::ServerConfig::builder_with_provider(goat2_pen_relay::serve::tls::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(
                        hyper_util::rt::TokioIo::new(tls),
                        hyper::service::service_fn(handle),
                    )
                    .await;
            });
        }
    });
    (addr, ca)
}

fn get(url: &str) -> Request<BodyWrapper<Bytes>> {
    Request::builder()
        .uri(url)
        .body(BodyWrapper::default())
        .unwrap()
}

#[tokio::test]
async fn p3d_acme_http_gets_and_posts_over_tls() {
    let (addr, ca) = server().await;
    let client = AcmeHttpClient::new(roots(&ca)).unwrap();

    let rsp = client
        .request(get(&format!("https://{addr}/hello")))
        .await
        .unwrap();
    assert_eq!(rsp.parts.status, StatusCode::OK);
    assert_eq!(rsp.parts.headers.get("x-test").unwrap(), "yes");
    let mut body = rsp.body;
    assert_eq!(body.into_bytes().await.unwrap(), Bytes::from_static(b"hi"));

    // instant-acme posts JWS bodies to absolute URLs; the server sees origin-form, a Host header and the body.
    let req = Request::builder()
        .method("POST")
        .uri(format!("https://localhost:{}/echo?x=1", addr.port()))
        .header("content-type", "application/jose+json")
        .body(BodyWrapper::from(b"{\"a\":1}".to_vec()))
        .unwrap();
    let rsp = client.request(req).await.unwrap();
    assert_eq!(rsp.parts.status, StatusCode::OK);
    let mut body = rsp.body;
    let echo: serde_json::Value =
        serde_json::from_slice(&body.into_bytes().await.unwrap()).unwrap();
    assert_eq!(echo["method"], "POST");
    assert_eq!(echo["target"], "/echo?x=1");
    assert_eq!(echo["host"], format!("localhost:{}", addr.port()));
    assert_eq!(echo["contentType"], "application/jose+json");
    assert_eq!(echo["body"], "{\"a\":1}");
}

#[tokio::test]
async fn p3d_acme_http_does_not_follow_redirects() {
    let (addr, ca) = server().await;
    let client = AcmeHttpClient::new(roots(&ca)).unwrap();
    let rsp = client
        .request(get(&format!("https://{addr}/redirect")))
        .await
        .unwrap();
    assert_eq!(rsp.parts.status, StatusCode::FOUND);
    assert_eq!(rsp.parts.headers.get("location").unwrap(), "/hello");
}

#[tokio::test]
async fn p3d_acme_http_bounds_the_response_body() {
    let (addr, ca) = server().await;
    let client = AcmeHttpClient::with_limits(roots(&ca), Duration::from_secs(10), 1024).unwrap();
    let err = client
        .request(get(&format!("https://{addr}/big")))
        .await
        .err()
        .expect("a 2 KiB body passed a 1 KiB bound");
    assert!(err.to_string().contains("larger than 1024 bytes"), "{err}");
    // At the bound exactly is fine.
    let client = AcmeHttpClient::with_limits(roots(&ca), Duration::from_secs(10), 2048).unwrap();
    assert!(
        client
            .request(get(&format!("https://{addr}/big")))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn p3d_acme_http_gives_up_at_its_deadline() {
    let (addr, ca) = server().await;
    let client = AcmeHttpClient::with_limits(roots(&ca), Duration::from_millis(300), 1024).unwrap();
    let started = std::time::Instant::now();
    let err = client
        .request(get(&format!("https://{addr}/slow")))
        .await
        .err()
        .expect("a stalled server answered");
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn p3d_acme_http_refuses_plain_http_and_untrusted_servers() {
    let (addr, ca) = server().await;
    let client = AcmeHttpClient::new(roots(&ca)).unwrap();
    let err = client
        .request(get(&format!("http://{addr}/hello")))
        .await
        .err()
        .expect("plain http was used");
    assert!(err.to_string().contains("https"), "{err}");

    // A server whose certificate does not chain to the client's roots.
    let (_, other_ca, _) = test_pki();
    let client = AcmeHttpClient::new(roots(&other_ca)).unwrap();
    let err = client
        .request(get(&format!("https://{addr}/hello")))
        .await
        .err()
        .expect("an untrusted server was used");
    assert!(err.to_string().contains("certificate"), "{err}");

    // The default roots (webpki-roots) do not trust a test CA either.
    let client =
        AcmeHttpClient::new(goat2_pen_relay::serve::acme::AutocertOptions::default().roots)
            .unwrap();
    assert!(
        client
            .request(get(&format!("https://{addr}/hello")))
            .await
            .is_err()
    );
}
