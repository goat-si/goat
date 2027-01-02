//! Explicit TLS 1.2+ floor, structured handshake failure classification,
//! and per-key rate-limited failure logging for host outbound HTTP/WS/MCP clients.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use url::Url;

/// Minimum TLS version enforced across all outbound host HTTP/WS/MCP clients.
pub const MIN_TLS_VERSION: reqwest::tls::Version = reqwest::tls::Version::TLS_1_2;

/// Default per-key suppression window for repeated TLS handshake failure logs.
pub const DEFAULT_TLS_LOG_WINDOW: Duration = Duration::from_secs(60);

/// Maximum distinct `(endpoint, kind)` keys tracked before oldest eviction.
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

/// Applies the explicit TLS 1.2 minimum protocol version to a `reqwest::ClientBuilder`.
pub fn apply_tls_floor(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    builder.min_tls_version(MIN_TLS_VERSION)
}

/// Formats a credential-free, query-free `host:port` key suitable for logs and rate-limit maps.
pub fn endpoint_key_from_url(url: &Url) -> String {
    let host = url
        .host_str()
        .unwrap_or("unknown")
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap_or(443);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Classifies any `std::error::Error` chain into a structured TLS handshake failure kind.
pub fn classify_error_chain(err: &(dyn StdError + 'static)) -> TlsHandshakeFailureKind {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    let mut saw_closed_io = false;
    while let Some(node) = current {
        let text_kind = classify_error_text(&node.to_string());
        if matches!(
            text_kind,
            TlsHandshakeFailureKind::ProtocolVersion | TlsHandshakeFailureKind::Certificate
        ) {
            return text_kind;
        }
        if let Some(io_err) = node.downcast_ref::<std::io::Error>() {
            if let Some(inner) = io_err.get_ref() {
                let inner_kind = classify_error_text(&inner.to_string());
                if matches!(
                    inner_kind,
                    TlsHandshakeFailureKind::ProtocolVersion | TlsHandshakeFailureKind::Certificate
                ) {
                    return inner_kind;
                }
            }
            if matches!(
                io_err.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
            ) {
                saw_closed_io = true;
            }
        }
        if text_kind == TlsHandshakeFailureKind::ClosedBeforeHandshake {
            saw_closed_io = true;
        }
        current = node.source();
    }
    if saw_closed_io {
        TlsHandshakeFailureKind::ClosedBeforeHandshake
    } else {
        TlsHandshakeFailureKind::Other
    }
}

/// Classifies a `reqwest::Error` when its underlying cause chain represents a TLS handshake failure.
/// Walks `err.source()` directly so URL query/path tokens in `reqwest::Error::Display` never affect classification.
pub fn classify_reqwest_tls_error(err: &reqwest::Error) -> Option<TlsHandshakeFailureKind> {
    let source = err.source()?;
    if !mentions_tls_in_chain(source) {
        if err.is_connect()
            && err
                .url()
                .is_some_and(|u| u.scheme().eq_ignore_ascii_case("https"))
        {
            let kind = classify_error_chain(source);
            if kind != TlsHandshakeFailureKind::Other {
                return Some(kind);
            }
        }
        return None;
    }
    Some(classify_error_chain(source))
}

fn mentions_tls_in_chain(err: &(dyn StdError + 'static)) -> bool {
    let mut current = Some(err);
    while let Some(node) = current {
        let lower = node.to_string().to_ascii_lowercase();
        if lower.contains("tls")
            || lower.contains("ssl")
            || lower.contains("handshake")
            || lower.contains("certificate")
            || lower.contains("protocol version")
            || lower.contains("protocolversion")
            || lower.contains("unknownca")
            || lower.contains("unknown ca")
            || lower.contains("unknown issuer")
            || lower.contains("peer is incompatible")
            || lower.contains("peerincompatible")
            || lower.contains("rustls")
        {
            return true;
        }
        current = node.source();
    }
    false
}

fn classify_error_text(raw: &str) -> TlsHandshakeFailureKind {
    let text = raw.to_ascii_lowercase();
    if text.contains("protocol version")
        || text.contains("protocol_version")
        || text.contains("protocolversion")
        || text.contains("unsupported protocol")
        || text.contains("inappropriate fallback")
        || text.contains("inappropriatefallback")
        || text.contains("insufficient security")
        || text.contains("insufficientsecurity")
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
        || text.contains("handshakefailure")
        || text.contains("handshake failure")
    {
        return TlsHandshakeFailureKind::ProtocolVersion;
    }
    if text.contains("certificate")
        || text.contains("unknown issuer")
        || text.contains("unknownissuer")
        || text.contains("unknown ca")
        || text.contains("unknownca")
        || text.contains("self-signed")
        || text.contains("self signed")
        || text.contains("not valid for name")
        || text.contains("expired")
        || text.contains("badcert")
        || text.contains("badcertificate")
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

/// Clock callback for deterministic unit testing without wall-clock sleeps.
pub type NowFn = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Bounded per-`(endpoint, failure_kind)` rate limiter for TLS handshake failure logs.
pub struct TlsFailureLogLimiter {
    now: NowFn,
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
            Arc::new(Instant::now),
            DEFAULT_TLS_LOG_WINDOW,
            DEFAULT_TLS_LOG_MAX_KEYS,
        )
    }
}

impl TlsFailureLogLimiter {
    pub fn new(now: NowFn, window: Duration, max_keys: usize) -> Self {
        Self {
            now,
            window,
            max_keys: max_keys.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Records one failure for `(endpoint, kind)` and returns whether to emit a log line.
    pub fn record(&self, endpoint: &str, kind: TlsHandshakeFailureKind) -> LogDecision {
        let now = (self.now)();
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

    /// Classifies `err`, applies per-key rate limiting, and logs a structured warning when allowed.
    /// Never logs URL credentials or query strings.
    pub fn log_error_chain(
        &self,
        endpoint: &str,
        err: &(dyn StdError + 'static),
    ) -> TlsHandshakeFailureKind {
        let kind = classify_error_chain(err);
        if let LogDecision::Emit {
            suppressed_since_last,
        } = self.record(endpoint, kind)
        {
            tracing::warn!(
                target: "goat2_host_kit::outbound::tls",
                endpoint = %endpoint,
                failure_kind = kind.as_str(),
                suppressed = suppressed_since_last,
                "outbound TLS handshake failed"
            );
        }
        kind
    }

    /// Logs a `reqwest::Error` if it is a TLS/connect failure, returning the classified kind.
    pub fn log_reqwest_error(
        &self,
        url: &Url,
        err: &reqwest::Error,
    ) -> Option<TlsHandshakeFailureKind> {
        let kind = classify_reqwest_tls_error(err)?;
        let endpoint = endpoint_key_from_url(url);
        if let LogDecision::Emit {
            suppressed_since_last,
        } = self.record(&endpoint, kind)
        {
            tracing::warn!(
                target: "goat2_host_kit::outbound::tls",
                endpoint = %endpoint,
                failure_kind = kind.as_str(),
                suppressed = suppressed_since_last,
                "outbound HTTP TLS handshake failed"
            );
        }
        Some(kind)
    }
}

/// Process-wide TLS handshake failure log rate limiter shared across outbound host clients.
pub fn shared_tls_log_limiter() -> &'static TlsFailureLogLimiter {
    static LIMITER: OnceLock<TlsFailureLogLimiter> = OnceLock::new();
    LIMITER.get_or_init(TlsFailureLogLimiter::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn tls11_server_hello_record() -> Vec<u8> {
        let mut body = vec![0x03, 0x02];
        body.extend_from_slice(&[0x77; 32]);
        body.extend_from_slice(&[0x00, 0x00, 0x2f, 0x00]);
        let len = body.len();
        let mut hs = vec![0x02, 0x00, ((len >> 8) & 0xff) as u8, (len & 0xff) as u8];
        hs.extend_from_slice(&body);
        let rlen = hs.len() as u16;
        let mut rec = vec![0x16, 0x03, 0x02, (rlen >> 8) as u8, (rlen & 0xff) as u8];
        rec.extend_from_slice(&hs);
        rec
    }

    #[tokio::test]
    async fn hardened_reqwest_client_refuses_tls_below_1_2_and_classifies_protocol_version() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(&tls11_server_hello_record()).await;
            let _ = sock.shutdown().await;
        });

        let url = Url::parse(&format!("https://127.0.0.1:{}/probe", addr.port())).expect("url");
        let client = apply_tls_floor(reqwest::Client::builder())
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("build client");
        let err = client
            .get(url)
            .send()
            .await
            .expect_err("TLS 1.1 server must be refused");
        assert_eq!(
            classify_reqwest_tls_error(&err),
            Some(TlsHandshakeFailureKind::ProtocolVersion),
            "reqwest error was: {err:?}"
        );
        server.await.expect("server join");
    }

    #[test]
    fn tls_rate_limiter_enforces_per_key_window_and_reports_suppressed() {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let clock_fn = {
            let c = Arc::clone(&clock);
            Arc::new(move || *c.lock().expect("clock"))
        };
        let limiter = TlsFailureLogLimiter::new(clock_fn, Duration::from_secs(60), 16);
        assert_eq!(
            limiter.record("api.corp:443", TlsHandshakeFailureKind::Certificate),
            LogDecision::Emit {
                suppressed_since_last: 0
            }
        );
        assert_eq!(
            limiter.record("api.corp:443", TlsHandshakeFailureKind::Certificate),
            LogDecision::Suppress
        );
        assert_eq!(
            limiter.record("api.corp:443", TlsHandshakeFailureKind::ProtocolVersion),
            LogDecision::Emit {
                suppressed_since_last: 0
            }
        );
        *clock.lock().expect("clock") += Duration::from_secs(61);
        assert_eq!(
            limiter.record("api.corp:443", TlsHandshakeFailureKind::Certificate),
            LogDecision::Emit {
                suppressed_since_last: 1
            }
        );
    }
}
