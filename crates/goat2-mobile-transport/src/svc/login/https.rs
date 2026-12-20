//! The crate's HTTPS client: one connection per request, TCP plus the platform TLS (native-tls on Apple, rustls
//! with the webpki roots elsewhere), plain `http` only to a loopback host and only when the caller allows it (tests).

use super::*;

/// The header buffer of an HTTPS exchange.
const HTTPS_HEADER_BUFFER: usize = 64 << 10;

/// Whether plain `http` to a loopback host is allowed (tests only; production is https only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoginPolicy {
    pub allow_loopback_http: bool,
}

/// A loopback host: `localhost`, `127.0.0.0/8` or `::1`.
pub(crate) fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Why an HTTPS exchange failed. The texts carry no URL, header or body.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HttpsError {
    #[error("https: invalid URL")]
    InvalidUrl,
    #[error("https: plain http is refused")]
    PlainHttpRefused,
    #[error("https: connect failed: {0}")]
    Connect(String),
    #[error("https: TLS failed: {0}")]
    Tls(String),
    #[error("https: {0}")]
    Http(String),
    #[error("https: response exceeds the limit")]
    TooLarge,
    #[error("https: timed out")]
    Timeout,
}

/// A TCP or TLS connection to one origin.
pub(crate) enum OriginStream {
    Plain(TcpStream),
    #[cfg(target_vendor = "apple")]
    Tls(Box<tokio_native_tls::TlsStream<TcpStream>>),
    #[cfg(not(target_vendor = "apple"))]
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for OriginStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for OriginStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// The URL's scheme is `https` (or `http` to a loopback host when `allow_loopback_http`), with a host.
pub(crate) fn check_origin(url: &Url, allow_loopback_http: bool) -> Result<(), HttpsError> {
    if url.host_str().is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(HttpsError::InvalidUrl);
    }
    match url.scheme() {
        "https" => Ok(()),
        "http" if allow_loopback_http && is_loopback_host(url) => Ok(()),
        "http" => Err(HttpsError::PlainHttpRefused),
        _ => Err(HttpsError::InvalidUrl),
    }
}

/// The `Host` header value of `url` (host, and the port when it is not the scheme's default).
pub(crate) fn host_header(url: &Url) -> Result<String, HttpsError> {
    let host = match url.host().ok_or(HttpsError::InvalidUrl)? {
        url::Host::Ipv6(ip) => format!("[{ip}]"),
        h => h.to_string(),
    };
    Ok(match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

/// The request target of `url`: its path and query.
pub(crate) fn request_target(url: &Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    }
}

#[cfg(target_vendor = "apple")]
async fn tls_connect(host: &str, tcp: TcpStream) -> Result<OriginStream, HttpsError> {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    let connector = builder
        .build()
        .map_err(|e| HttpsError::Tls(e.to_string()))?;
    let stream = tokio_native_tls::TlsConnector::from(connector)
        .connect(host, tcp)
        .await
        .map_err(|e| HttpsError::Tls(e.to_string()))?;
    Ok(OriginStream::Tls(Box::new(stream)))
}

#[cfg(not(target_vendor = "apple"))]
fn rustls_client_config() -> Result<std::sync::Arc<rustls::ClientConfig>, HttpsError> {
    static TLS: std::sync::OnceLock<Result<std::sync::Arc<rustls::ClientConfig>, HttpsError>> =
        std::sync::OnceLock::new();
    TLS.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)]
        // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| HttpsError::Tls(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(std::sync::Arc::new(config))
    })
    .clone()
}

#[cfg(not(target_vendor = "apple"))]
async fn tls_connect(host: &str, tcp: TcpStream) -> Result<OriginStream, HttpsError> {
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| HttpsError::InvalidUrl)?;
    let stream = tokio_rustls::TlsConnector::from(rustls_client_config()?)
        .connect(name, tcp)
        .await
        .map_err(|e| HttpsError::Tls(e.to_string()))?;
    Ok(OriginStream::Tls(Box::new(stream)))
}

/// Connect to `url`'s origin (checked with [`check_origin`] first).
pub(crate) async fn connect_origin(
    url: &Url,
    allow_loopback_http: bool,
) -> Result<OriginStream, HttpsError> {
    check_origin(url, allow_loopback_http)?;
    let host = url.host_str().ok_or(HttpsError::InvalidUrl)?;
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url.port_or_known_default().ok_or(HttpsError::InvalidUrl)?;
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| HttpsError::Connect(e.kind().to_string()))?;
    let _ = tcp.set_nodelay(true);
    if url.scheme() == "https" {
        tls_connect(&host, tcp).await
    } else {
        Ok(OriginStream::Plain(tcp))
    }
}

/// One request: method, URL, extra headers (a header named `authorization` is marked sensitive), an optional JSON
/// body (zeroized after use).
pub(crate) struct HttpsRequest<'a> {
    pub method: hyper::Method,
    pub url: &'a Url,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub json_body: Option<Zeroizing<Vec<u8>>>,
    pub cap: usize,
    pub timeout: Duration,
    pub allow_loopback_http: bool,
}

/// One answer: status and body (zeroized when dropped). A redirect is an answer like any other; it is never followed.
pub(crate) struct HttpsResponse {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

/// Send one request on a new connection and read the whole answer, at most `cap` body bytes.
pub(crate) async fn https_request(req: HttpsRequest<'_>) -> Result<HttpsResponse, HttpsError> {
    let run = async {
        let stream = connect_origin(req.url, req.allow_loopback_http).await?;
        let mut conn = http1_connect(stream, HTTPS_HEADER_BUFFER)
            .await
            .map_err(HttpsError::Http)?;
        let mut builder = hyper::Request::builder()
            .method(req.method.clone())
            .uri(request_target(req.url))
            .header(hyper::header::HOST, host_header(req.url)?);
        let body = match req.json_body {
            Some(b) => {
                builder = builder
                    .header(hyper::header::CONTENT_TYPE, "application/json")
                    .header(hyper::header::CONTENT_LENGTH, b.len());
                Full::new(zeroizing_bytes(b))
            }
            None => Full::new(hyper::body::Bytes::new()),
        };
        for (name, mut value) in req.headers {
            if name == hyper::header::AUTHORIZATION {
                value.set_sensitive(true);
            }
            builder = builder.header(name, value);
        }
        let request = builder
            .body(body)
            .map_err(|e| HttpsError::Http(e.to_string()))?;
        conn.sender
            .ready()
            .await
            .map_err(|e| HttpsError::Http(e.to_string()))?;
        let resp = conn
            .sender
            .send_request(request)
            .await
            .map_err(|e| HttpsError::Http(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = read_body_capped(resp.into_body(), req.cap)
            .await
            .map_err(|e| match e {
                BodyError::TooLarge => HttpsError::TooLarge,
                BodyError::Http(e) => HttpsError::Http(e),
            })?;
        Ok(HttpsResponse { status, body })
    };
    tokio::time::timeout(req.timeout, run)
        .await
        .unwrap_or(Err(HttpsError::Timeout))
}
