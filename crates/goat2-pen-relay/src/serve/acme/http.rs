//! The HTTP client instant-acme talks to the CA through (instant_acme::HttpClient). instant-acme's own client
//! (hyper-rustls with the platform verifier) is off in Cargo.toml, so the relay uses the stack it already has:
//! hyper's http1 client over tokio-rustls, TLS 1.2 and 1.3 on ring, roots from webpki-roots (or the test's).
//! Go's acme.Client uses net/http's default client; the differences are deliberate and safer:
//!
//! - https only: a directory, nonce, order or certificate URL with another scheme is refused, so a hostile or broken
//!   directory cannot send JWS-signed requests or certificate downloads over plain HTTP;
//! - redirects are returned to instant-acme as they are, never followed (instant-acme reads Location headers itself);
//! - each response body is read up to a bound (MAX_RESPONSE_BODY, 1 MiB: directories, orders and PEM chains are
//!   a few KiB), and each request has a deadline (REQUEST_TIMEOUT) covering connect, TLS, request and body;
//! - one connection per request: ACME traffic is a handful of requests a day.
//!
//! Errors name the URL's authority and what failed, never a header or a body.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt as _;
use hyper::header::{HOST, HeaderValue};
use hyper::{Request, Uri};
use hyper_util::rt::TokioIo;
use instant_acme::{BodyWrapper, BytesResponse};
use rustls::pki_types::ServerName;

use crate::Error;

/// The largest response body accepted from the CA.
pub const MAX_RESPONSE_BODY: usize = 1 << 20;
/// The deadline of one request, connect to last body byte.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// instant-acme's HTTP client for the relay. Cheap to clone.
#[derive(Clone)]
pub struct AcmeHttpClient {
    tls: tokio_rustls::TlsConnector,
    timeout: Duration,
    max_body: usize,
}

impl std::fmt::Debug for AcmeHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcmeHttpClient")
            .field("timeout", &self.timeout)
            .field("max_body", &self.max_body)
            .finish()
    }
}

impl AcmeHttpClient {
    /// A client trusting roots, with REQUEST_TIMEOUT and MAX_RESPONSE_BODY.
    pub fn new(roots: Arc<rustls::RootCertStore>) -> Result<Self, Error> {
        Self::with_limits(roots, REQUEST_TIMEOUT, MAX_RESPONSE_BODY)
    }

    /// A client trusting roots with its own deadline and body bound.
    pub fn with_limits(
        roots: Arc<rustls::RootCertStore>,
        timeout: Duration,
        max_body: usize,
    ) -> Result<Self, Error> {
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| Error::Config(format!("ACME client TLS configuration: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            tls: tokio_rustls::TlsConnector::from(Arc::new(config)),
            timeout,
            max_body,
        })
    }

    async fn send(self, req: Request<BodyWrapper<Bytes>>) -> Result<BytesResponse, String> {
        let uri = req.uri().clone();
        let authority = uri
            .authority()
            .map(|a| a.as_str().to_owned())
            .unwrap_or_default();
        match tokio::time::timeout(self.timeout, self.exchange(&uri, req)).await {
            Ok(result) => result.map_err(|e| format!("ACME request to {authority}: {e}")),
            Err(_) => Err(format!(
                "ACME request to {authority} timed out after {:?}",
                self.timeout
            )),
        }
    }

    async fn exchange(
        &self,
        uri: &Uri,
        req: Request<BodyWrapper<Bytes>>,
    ) -> Result<BytesResponse, String> {
        if uri.scheme_str() != Some("https") {
            return Err("only https URLs are allowed".into());
        }
        let authority = uri.authority().ok_or("URL without a host")?;
        if authority.as_str().contains('@') {
            return Err("URL with user information".into());
        }
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = authority.port_u16().unwrap_or(443);
        let server_name =
            ServerName::try_from(host.to_owned()).map_err(|_| "invalid host name".to_owned())?;

        let tcp = tokio::net::TcpStream::connect((host, port))
            .await
            .map_err(|e| format!("connect: {e}"))?;
        let _ = tcp.set_nodelay(true);
        let tls = self
            .tls
            .connect(server_name, tcp)
            .await
            .map_err(|e| format!("TLS: {e}"))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| format!("HTTP: {e}"))?;
        let conn = AbortOnDrop(tokio::spawn(conn));

        // The connection is to the origin, so the request target is origin-form with a Host header.
        let (mut parts, body) = req.into_parts();
        let target = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
        parts.uri = target
            .parse::<Uri>()
            .map_err(|_| "invalid request target".to_owned())?;
        let host_header =
            HeaderValue::from_str(authority.as_str()).map_err(|_| "invalid host".to_owned())?;
        parts.headers.insert(HOST, host_header);
        let rsp = sender
            .send_request(Request::from_parts(parts, body))
            .await
            .map_err(|e| format!("HTTP: {e}"))?;
        let (parts, body) = rsp.into_parts();
        let body = http_body_util::Limited::new(body, self.max_body)
            .collect()
            .await
            .map_err(|e| {
                if e.downcast_ref::<http_body_util::LengthLimitError>()
                    .is_some()
                {
                    format!("response larger than {} bytes", self.max_body)
                } else {
                    format!("reading the response: {e}")
                }
            })?;
        drop(conn);
        Ok(BytesResponse {
            parts,
            body: Box::new(body.to_bytes()),
        })
    }
}

/// Ends the connection task when the exchange is over or abandoned.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl instant_acme::HttpClient for AcmeHttpClient {
    fn request(
        &self,
        req: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        let client = self.clone();
        Box::pin(async move {
            client
                .send(req)
                .await
                .map_err(|e| instant_acme::Error::Other(e.into()))
        })
    }
}
