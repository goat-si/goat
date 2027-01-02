//! Explicit TLS 1.2+ client configuration, structured handshake failure classification,
//! and per-key rate-limited failure logging for Pen outbound connections.

use crate::clock::{SharedClock, system_clock};
use rustls::{AlertDescription, Error as RustlsError, InvalidMessage, PeerIncompatible};
use std::collections::HashMap;
use std::error::Error as StdError;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Supported protocol versions enforcing the explicit TLS 1.2 minimum floor.
pub const TLS_12_PLUS_VERSIONS: &[&rustls::SupportedProtocolVersion] =
    &[&rustls::version::TLS13, &rustls::version::TLS12];

/// Default per-key suppression window for repeated TLS handshake failure logs.
pub const DEFAULT_TLS_LOG_WINDOW: Duration = Duration::from_secs(60);

/// Maximum distinct `(endpoint, kind)` keys tracked by a rate limiter before oldest eviction.
pub const DEFAULT_TLS_LOG_MAX_KEYS: usize = 256;

/// Structured classification of an outbound TLS handshake failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsHandshakeFailureKind {
    ProtocolVersion,
    Certificate,
    ClosedBeforeHandshake,
    Other,
}

impl TlsHandshakeFailureKind {
    /// Stable low-cardinality wire/log label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProtocolVersion => "protocol_version",
            Self::Certificate => "certificate",
            Self::ClosedBeforeHandshake => "closed_before_handshake",
            Self::Other => "other",
        }
    }
}

impl std::fmt::Display for TlsHandshakeFailureKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Builds a `rustls::ClientConfig` pinned to ring and explicit TLS 1.2+ (`TLS1.3` and `TLS1.2`).
pub fn build_tls_config(
    roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, RustlsError> {
    #[allow(deprecated)] // -- rustls 0.23.48+ deprecates ring::default_provider; GOAT 2 pins ring
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(TLS_12_PLUS_VERSIONS)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

/// Default TLS client settings: webpki roots, ring, and explicit TLS 1.2+ floor.
pub fn default_tls() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    match build_tls_config(roots) {
        Ok(cfg) => cfg,
        Err(err) => panic!("ring TLS 1.2+ defaults: {err}"),
    }
}

/// Classifies a `rustls::Error` into a structured handshake failure kind.
pub fn classify_rustls_error(err: &RustlsError) -> TlsHandshakeFailureKind {
    match err {
        RustlsError::InvalidCertificate(_)
        | RustlsError::NoCertificatesPresented
        | RustlsError::UnsupportedNameType => TlsHandshakeFailureKind::Certificate,
        RustlsError::AlertReceived(alert) => match alert {
            AlertDescription::ProtocolVersion
            | AlertDescription::InappropriateFallback
            | AlertDescription::InsufficientSecurity
            | AlertDescription::HandshakeFailure => TlsHandshakeFailureKind::ProtocolVersion,
            AlertDescription::BadCertificate
            | AlertDescription::UnsupportedCertificate
            | AlertDescription::CertificateRevoked
            | AlertDescription::CertificateExpired
            | AlertDescription::CertificateUnknown
            | AlertDescription::UnknownCA
            | AlertDescription::BadCertificateStatusResponse
            | AlertDescription::CertificateRequired => TlsHandshakeFailureKind::Certificate,
            _ => TlsHandshakeFailureKind::Other,
        },
        RustlsError::PeerIncompatible(
            PeerIncompatible::Tls12NotOfferedOrEnabled
            | PeerIncompatible::Tls13RequiredForQuic
            | PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig
            | PeerIncompatible::ServerDoesNotSupportTls12Or13,
        ) => TlsHandshakeFailureKind::ProtocolVersion,
        RustlsError::InvalidMessage(InvalidMessage::InvalidContentType) => {
            TlsHandshakeFailureKind::Other
        }
        RustlsError::InappropriateHandshakeMessage { .. }
        | RustlsError::InappropriateMessage { .. } => {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("protocol version") || text.contains("tls") {
                TlsHandshakeFailureKind::ProtocolVersion
            } else {
                TlsHandshakeFailureKind::Other
            }
        }
        _ => classify_error_text(&err.to_string()),
    }
}

/// Classifies an `std::io::Error` returned by `tokio_rustls::TlsConnector::connect`.
pub fn classify_io_tls_error(err: &std::io::Error) -> TlsHandshakeFailureKind {
    if let Some(inner) = err.get_ref() {
        let kind = classify_error_chain(inner);
        if kind != TlsHandshakeFailureKind::Other {
            return kind;
        }
    }
    match err.kind() {
        ErrorKind::UnexpectedEof
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe => TlsHandshakeFailureKind::ClosedBeforeHandshake,
        _ => classify_error_text(&err.to_string()),
    }
}

/// Walks an arbitrary `std::error::Error` chain to classify a TLS handshake failure.
pub fn classify_error_chain(err: &(dyn StdError + 'static)) -> TlsHandshakeFailureKind {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(node) = current {
        if let Some(rustls_err) = node.downcast_ref::<RustlsError>() {
            return classify_rustls_error(rustls_err);
        }
        if let Some(io_err) = node.downcast_ref::<std::io::Error>() {
            if let Some(inner) = io_err.get_ref()
                && let Some(rustls_err) = inner.downcast_ref::<RustlsError>()
            {
                return classify_rustls_error(rustls_err);
            }
            if matches!(
                io_err.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
            ) {
                return TlsHandshakeFailureKind::ClosedBeforeHandshake;
            }
        }
        current = node.source();
    }
    let mut fallback = Some(err);
    while let Some(node) = fallback {
        let kind = classify_error_text(&node.to_string());
        if kind != TlsHandshakeFailureKind::Other {
            return kind;
        }
        fallback = node.source();
    }
    TlsHandshakeFailureKind::Other
}

fn classify_error_text(raw: &str) -> TlsHandshakeFailureKind {
    let text = raw.to_ascii_lowercase();
    if text.contains("protocol version")
        || text.contains("protocol_version")
        || text.contains("unsupported protocol")
        || text.contains("inappropriate fallback")
        || text.contains("tls 1.0")
        || text.contains("tls 1.1")
        || text.contains("tls v1.0")
        || text.contains("tls v1.1")
        || text.contains("tls v1.2")
        || text.contains("tls12notoffered")
        || text.contains("server does not support tls")
        || text.contains("does not support tls 1.2")
        || text.contains("serverdoesnotsupporttls12or13")
        || text.contains("version is disabled")
    {
        return TlsHandshakeFailureKind::ProtocolVersion;
    }
    if text.contains("certificate")
        || text.contains("unknown issuer")
        || text.contains("unknown ca")
        || text.contains("self-signed")
        || text.contains("self signed")
        || text.contains("not valid for name")
        || text.contains("expired")
        || text.contains("badcert")
    {
        return TlsHandshakeFailureKind::Certificate;
    }
    if text.contains("unexpected eof")
        || text.contains("closed before")
        || text.contains("handshake eof")
        || text.contains("connection reset")
        || text.contains("early eof")
    {
        return TlsHandshakeFailureKind::ClosedBeforeHandshake;
    }
    TlsHandshakeFailureKind::Other
}

/// Whether a rate-limited TLS failure event should be emitted now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogDecision {
    Emit { suppressed_since_last: u64 },
    Suppress,
}

#[derive(Debug, Clone, Copy)]
struct KeyEntry {
    last_emitted: Instant,
    suppressed: u64,
}

/// Bounded per-`(endpoint, failure_kind)` rate limiter for TLS handshake failure logs.
pub struct TlsFailureLogLimiter {
    clock: SharedClock,
    window: Duration,
    max_keys: usize,
    entries: Mutex<HashMap<(String, TlsHandshakeFailureKind), KeyEntry>>,
}

impl std::fmt::Debug for TlsFailureLogLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsFailureLogLimiter")
            .field("window", &self.window)
            .field("max_keys", &self.max_keys)
            .finish_non_exhaustive()
    }
}

impl Default for TlsFailureLogLimiter {
    fn default() -> Self {
        Self::new(
            system_clock(),
            DEFAULT_TLS_LOG_WINDOW,
            DEFAULT_TLS_LOG_MAX_KEYS,
        )
    }
}

impl TlsFailureLogLimiter {
    pub fn new(clock: SharedClock, window: Duration, max_keys: usize) -> Self {
        Self {
            clock,
            window,
            max_keys: max_keys.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Records one failure for `(endpoint, kind)` and returns whether to log it now.
    pub fn record(&self, endpoint: &str, kind: TlsHandshakeFailureKind) -> LogDecision {
        let now = self.clock.now();
        let key = (endpoint.to_owned(), kind);
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = map.get_mut(&key) {
            if now.saturating_duration_since(entry.last_emitted) < self.window {
                entry.suppressed = entry.suppressed.saturating_add(1);
                return LogDecision::Suppress;
            }
            let suppressed = entry.suppressed;
            entry.last_emitted = now;
            entry.suppressed = 0;
            return LogDecision::Emit {
                suppressed_since_last: suppressed,
            };
        }
        if map.len() >= self.max_keys
            && let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, entry)| entry.last_emitted)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        }
        map.insert(
            key,
            KeyEntry {
                last_emitted: now,
                suppressed: 0,
            },
        );
        LogDecision::Emit {
            suppressed_since_last: 0,
        }
    }

    /// Classifies `err`, applies per-key rate limiting, and emits a structured warning when permitted.
    pub fn log_io_failure(&self, endpoint: &str, err: &std::io::Error) -> TlsHandshakeFailureKind {
        let kind = classify_io_tls_error(err);
        if let LogDecision::Emit {
            suppressed_since_last,
        } = self.record(endpoint, kind)
        {
            tracing::warn!(
                target: "goat2_pen_net::tls",
                endpoint = %endpoint,
                failure_kind = kind.as_str(),
                suppressed = suppressed_since_last,
                error = %err,
                "outbound TLS handshake failed"
            );
        }
        kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Minimal TLS 1.1 (`0x03, 0x02`) ServerHello record to prove the TLS 1.2+ floor refuses it.
    fn tls11_server_hello_record() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x02]); // TLS 1.1
        body.extend_from_slice(&[0x42; 32]); // server random
        body.push(0x00); // empty session_id
        body.extend_from_slice(&[0x00, 0x2f]); // TLS_RSA_WITH_AES_128_CBC_SHA
        body.push(0x00); // null compression
        let len = body.len();
        let mut handshake = vec![
            0x02,
            ((len >> 16) & 0xff) as u8,
            ((len >> 8) & 0xff) as u8,
            (len & 0xff) as u8,
        ];
        handshake.extend_from_slice(&body);
        let rlen = handshake.len() as u16;
        let mut record = vec![0x16, 0x03, 0x02, (rlen >> 8) as u8, (rlen & 0xff) as u8];
        record.extend_from_slice(&handshake);
        record
    }

    #[tokio::test]
    async fn default_tls_refuses_tls_below_1_2_and_classifies_protocol_version() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(&tls11_server_hello_record()).await;
            let _ = sock.shutdown().await;
        });

        let tcp = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let name = rustls::pki_types::ServerName::try_from("relay.example".to_owned())
            .expect("server name");
        let err = tokio_rustls::TlsConnector::from(default_tls())
            .connect(name, tcp)
            .await
            .expect_err("TLS 1.1 server must be refused");
        assert_eq!(
            classify_io_tls_error(&err),
            TlsHandshakeFailureKind::ProtocolVersion,
            "error was: {err}"
        );
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn closed_before_handshake_and_untrusted_certificate_are_classified() {
        let eof_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let eof_addr = eof_listener.local_addr().expect("addr");
        let eof_server = tokio::spawn(async move {
            let (sock, _) = eof_listener.accept().await.expect("accept");
            drop(sock);
        });
        let tcp = tokio::net::TcpStream::connect(eof_addr)
            .await
            .expect("connect");
        let name =
            rustls::pki_types::ServerName::try_from("relay.example".to_owned()).expect("sni");
        let err = tokio_rustls::TlsConnector::from(default_tls())
            .connect(name, tcp)
            .await
            .expect_err("EOF before ServerHello must fail");
        assert_eq!(
            classify_io_tls_error(&err),
            TlsHandshakeFailureKind::ClosedBeforeHandshake
        );
        eof_server.await.expect("eof join");

        let ck = rcgen::generate_simple_self_signed(vec!["relay.example".to_owned()])
            .expect("self-signed cert");
        #[allow(deprecated)] // -- ring provider pinned in workspace
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server_cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(TLS_12_PLUS_VERSIONS)
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![ck.cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()),
                ),
            )
            .expect("server cfg");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));
        let cert_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let cert_addr = cert_listener.local_addr().expect("addr");
        let cert_server = tokio::spawn(async move {
            let (sock, _) = cert_listener.accept().await.expect("accept");
            let _ = acceptor.accept(sock).await;
        });
        let tcp = tokio::net::TcpStream::connect(cert_addr)
            .await
            .expect("connect");
        let name =
            rustls::pki_types::ServerName::try_from("relay.example".to_owned()).expect("sni");
        let err = tokio_rustls::TlsConnector::from(default_tls())
            .connect(name, tcp)
            .await
            .expect_err("untrusted self-signed cert must fail");
        assert_eq!(
            classify_io_tls_error(&err),
            TlsHandshakeFailureKind::Certificate
        );
        cert_server.await.expect("cert join");
    }

    #[test]
    fn rate_limiter_suppresses_within_window_and_bounds_key_count() {
        let clock = ManualClock::new();
        let limiter = TlsFailureLogLimiter::new(clock.clone(), Duration::from_secs(30), 2);
        assert_eq!(
            limiter.record("a.example:443", TlsHandshakeFailureKind::ProtocolVersion),
            LogDecision::Emit {
                suppressed_since_last: 0
            }
        );
        assert_eq!(
            limiter.record("a.example:443", TlsHandshakeFailureKind::ProtocolVersion),
            LogDecision::Suppress
        );
        assert_eq!(
            limiter.record("a.example:443", TlsHandshakeFailureKind::ProtocolVersion),
            LogDecision::Suppress
        );
        assert_eq!(
            limiter.record("a.example:443", TlsHandshakeFailureKind::Certificate),
            LogDecision::Emit {
                suppressed_since_last: 0
            }
        );
        clock.advance(Duration::from_secs(31));
        assert_eq!(
            limiter.record("a.example:443", TlsHandshakeFailureKind::ProtocolVersion),
            LogDecision::Emit {
                suppressed_since_last: 2
            }
        );
        // Third distinct key evicts oldest key so map stays bounded at max_keys = 2.
        assert_eq!(
            limiter.record("b.example:443", TlsHandshakeFailureKind::Other),
            LogDecision::Emit {
                suppressed_since_last: 0
            }
        );
        assert_eq!(limiter.entries.lock().expect("lock").len(), 2);
    }
}
