//! Persistent per-endpoint HTTP/2 -> HTTP/1.1 fallback for incompatible corporate proxies.
//!
//! When an outbound HTTPS endpoint fails with an HTTP/2 framing/protocol error (such as
//! `GOAWAY`, `PROTOCOL_ERROR`, `ENHANCE_YOUR_CALM`, or `HTTP_1_1_REQUIRED`), the endpoint's
//! origin (`https://host:port`) is recorded in a bounded on-disk JSON file written atomically
//! via `durable_fs::write_file_atomic`. Subsequent requests build with `.http1_only()`.

use super::tls::{apply_tls_floor, endpoint_key_from_url, shared_tls_log_limiter};
use crate::durable_fs::write_file_atomic_create_dirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

/// Maximum distinct endpoints remembered in the persistent H2->H1 fallback table.
pub const DEFAULT_H2_FALLBACK_MAX_ENTRIES: usize = 256;

/// Default retention window for a recorded H2->H1 fallback entry (7 days).
pub const DEFAULT_H2_FALLBACK_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct H2FallbackEntry {
    pub reason: String,
    pub recorded_at_unix_secs: u64,
    pub hits: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct H2FallbackFile {
    version: u32,
    entries: BTreeMap<String, H2FallbackEntry>,
}

impl Default for H2FallbackFile {
    fn default() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }
}

/// Persistent per-endpoint HTTP/2 -> HTTP/1.1 fallback store.
pub struct H2FallbackStore {
    path: Option<PathBuf>,
    max_entries: usize,
    ttl: Duration,
    state: Mutex<H2FallbackFile>,
    io_lock: Mutex<()>,
}

impl std::fmt::Debug for H2FallbackStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("H2FallbackStore")
            .field("path", &self.path)
            .field("max_entries", &self.max_entries)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

/// Default on-disk H2->H1 fallback file path for production host processes.
/// Returns `None` in unit tests unless configured explicitly via [`H2FallbackStore::new`].
pub fn default_h2_fallback_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Ok(dir) = std::env::var("GOAT2_DATA_DIR")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("h2-fallback.json"));
    }
    if let Ok(dir) = std::env::var("XDG_STATE_HOME")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("goat2").join("h2-fallback.json"));
    }
    #[cfg(windows)]
    if let Ok(dir) = std::env::var("LOCALAPPDATA")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("goat2").join("h2-fallback.json"));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|h| {
            PathBuf::from(h)
                .join(".cache")
                .join("goat2")
                .join("h2-fallback.json")
        })
}

impl H2FallbackStore {
    /// Opens or creates an H2->H1 fallback store backed by `path` (or memory-only when `None`).
    pub fn new(path: Option<PathBuf>) -> Self {
        Self::with_limits(
            path,
            DEFAULT_H2_FALLBACK_MAX_ENTRIES,
            DEFAULT_H2_FALLBACK_TTL,
        )
    }

    /// Opens an H2->H1 fallback store with explicit entry cap and retention TTL.
    pub fn with_limits(path: Option<PathBuf>, max_entries: usize, ttl: Duration) -> Self {
        let mut initial = path
            .as_deref()
            .and_then(load_fallback_file)
            .unwrap_or_default();
        prune_expired(&mut initial.entries, now_unix_secs(), ttl);
        Self {
            path,
            max_entries: max_entries.max(1),
            ttl,
            state: Mutex::new(initial),
            io_lock: Mutex::new(()),
        }
    }

    /// Returns `true` when `url`'s endpoint has persistently fallen back to HTTP/1.1.
    pub fn prefers_http1(&self, url: &Url) -> bool {
        let key = origin_key(url);
        let now = now_unix_secs();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entry) = guard.entries.get(&key) else {
            return false;
        };
        if is_expired(entry, now, self.ttl) {
            guard.entries.remove(&key);
            return false;
        }
        true
    }

    /// Records an HTTP/2 protocol failure for `url`'s endpoint and persists the fallback atomically.
    /// The persisted `reason` is normalized to a fixed low-cardinality label so no URLs or queries leak.
    pub fn record_h2_failure(&self, url: &Url, reason: &str) {
        let key = origin_key(url);
        let now = now_unix_secs();
        let label = classify_h2_reason_label(reason).unwrap_or("h2_protocol_error");
        let _io_guard = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snapshot = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            prune_expired(&mut guard.entries, now, self.ttl);
            if let Some(existing) = guard.entries.get_mut(&key) {
                existing.recorded_at_unix_secs = now;
                existing.hits = existing.hits.saturating_add(1);
                existing.reason = label.to_owned();
            } else {
                while guard.entries.len() >= self.max_entries {
                    let Some(oldest) = guard
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.recorded_at_unix_secs)
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    guard.entries.remove(&oldest);
                }
                guard.entries.insert(
                    key.clone(),
                    H2FallbackEntry {
                        reason: label.to_owned(),
                        recorded_at_unix_secs: now,
                        hits: 1,
                    },
                );
            }
            guard.clone()
        };

        tracing::warn!(
            target: "goat2_host_kit::outbound::h2_fallback",
            endpoint = %key,
            reason = label,
            "latched endpoint to HTTP/1.1 after HTTP/2 protocol error"
        );

        if let Some(path) = &self.path
            && let Err(err) = persist_fallback_file(path, &snapshot)
        {
            tracing::warn!(
                target: "goat2_host_kit::outbound::h2_fallback",
                error = %err,
                "failed to persist H2->H1 fallback table"
            );
        }
    }

    /// Inspects `err`'s cause chain (excluding the URL-bearing outer `reqwest::Error` display);
    /// if it is an HTTP/2 protocol error, records the endpoint with a fixed label.
    pub fn record_if_h2_error(&self, url: &Url, err: &reqwest::Error) -> bool {
        let Some(label) = classify_h2_reqwest_error(err) else {
            return false;
        };
        self.record_h2_failure(url, label);
        true
    }

    /// Applies the TLS 1.2+ floor and `.http1_only()` when `url` is latched to HTTP/1.1.
    pub fn configure_builder(
        &self,
        url: &Url,
        builder: reqwest::ClientBuilder,
    ) -> reqwest::ClientBuilder {
        let builder = apply_tls_floor(builder);
        if self.prefers_http1(url) {
            builder.http1_only()
        } else {
            builder
        }
    }

    /// Removes one endpoint from the fallback table and updates disk atomically.
    pub fn clear_endpoint(&self, url: &Url) {
        let key = origin_key(url);
        let _io_guard = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snapshot = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.entries.remove(&key).is_none() {
                return;
            }
            guard.clone()
        };
        if let Some(path) = &self.path {
            let _ = persist_fallback_file(path, &snapshot);
        }
    }

    /// Returns a snapshot of all currently active fallback entries.
    pub fn entries(&self) -> BTreeMap<String, H2FallbackEntry> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        prune_expired(&mut guard.entries, now_unix_secs(), self.ttl);
        guard.entries.clone()
    }
}

/// Process-wide persistent H2->H1 fallback store backed by [`default_h2_fallback_path`].
pub fn shared_h2_fallback_store() -> &'static H2FallbackStore {
    static STORE: OnceLock<H2FallbackStore> = OnceLock::new();
    STORE.get_or_init(|| H2FallbackStore::new(default_h2_fallback_path()))
}

/// Classifies a `reqwest::Error`'s underlying source chain (skipping the outer URL-bearing display)
/// into a fixed low-cardinality HTTP/2 error label.
pub fn classify_h2_reqwest_error(err: &reqwest::Error) -> Option<&'static str> {
    let source = err.source()?;
    classify_h2_error(source)
}

/// Walks an error cause chain and returns a fixed low-cardinality label for HTTP/2 protocol errors.
pub fn classify_h2_error(err: &(dyn StdError + 'static)) -> Option<&'static str> {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(node) = current {
        if let Some(label) = classify_h2_reason_label(&node.to_string()) {
            return Some(label);
        }
        current = node.source();
    }
    None
}

/// Returns `true` when `err`'s cause chain indicates an HTTP/2 framing, stream, or proxy incompatibility error.
pub fn is_h2_protocol_error(err: &(dyn StdError + 'static)) -> bool {
    classify_h2_error(err).is_some()
}

/// Classifies an error text into a fixed low-cardinality HTTP/2 failure label.
pub fn classify_h2_reason_label(raw: &str) -> Option<&'static str> {
    let lower = raw.to_ascii_lowercase();
    if lower == "h2_http_1_1_required" || lower.contains("http_1_1_required") {
        return Some("h2_http_1_1_required");
    }
    if lower == "h2_enhance_your_calm" || lower.contains("enhance_your_calm") {
        return Some("h2_enhance_your_calm");
    }
    if lower == "h2_refused_stream" || lower.contains("refused_stream") {
        return Some("h2_refused_stream");
    }
    if lower == "h2_frame_size_error" || lower.contains("frame_size_error") {
        return Some("h2_frame_size_error");
    }
    if lower == "h2_compression_error" || lower.contains("compression_error") {
        return Some("h2_compression_error");
    }
    if lower == "h2_connect_error" || lower.contains("connect_error") {
        return Some("h2_connect_error");
    }
    if lower == "h2_goaway" || lower.contains("goaway") {
        return Some("h2_goaway");
    }
    if lower == "h2_protocol_error"
        || lower.contains("protocol_error")
        || lower.contains("invalid http/2")
        || lower.contains("http2 general error")
    {
        return Some("h2_protocol_error");
    }
    if lower == "h2_stream_error" || (lower.contains("http2") && lower.contains("stream error")) {
        return Some("h2_stream_error");
    }
    if lower == "h2_connection_error"
        || (lower.contains("http2")
            && (lower.contains("connection error")
                || lower.contains("protocol error")
                || lower.contains("internal error")
                || lower.contains("frame")))
        || lower.contains("http2 error")
        || lower.contains("http/2 error")
    {
        return Some("h2_connection_error");
    }
    None
}

/// Classifies a lowercased error message for HTTP/2 protocol/framing failure signatures.
pub fn is_h2_error_message(lower: &str) -> bool {
    classify_h2_reason_label(lower).is_some()
}

/// Sends a request using `store`: if the endpoint is already latched to HTTP/1.1, uses HTTP/1.1 directly;
/// otherwise attempts HTTP/2 and, on an HTTP/2 protocol error, persistently latches to HTTP/1.1 and
/// optionally retries once over HTTP/1.1 when `allow_retry` is true.
pub async fn send_with_h2_fallback<B, R>(
    store: &H2FallbackStore,
    url: &Url,
    allow_retry: bool,
    build_client: B,
    build_request: R,
) -> Result<reqwest::Response, reqwest::Error>
where
    B: Fn(bool) -> Result<reqwest::Client, reqwest::Error>,
    R: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
{
    let force_h1 = store.prefers_http1(url);
    let client = build_client(force_h1)?;
    match build_request(&client).send().await {
        Ok(resp) => Ok(resp),
        Err(err) => {
            if !force_h1 && store.record_if_h2_error(url, &err) && allow_retry {
                let h1_client = build_client(true)?;
                return build_request(&h1_client)
                    .send()
                    .await
                    .inspect_err(|retry_err| {
                        let _ = shared_tls_log_limiter().log_reqwest_error(url, retry_err);
                    });
            }
            let _ = shared_tls_log_limiter().log_reqwest_error(url, &err);
            Err(err)
        }
    }
}

fn origin_key(url: &Url) -> String {
    format!(
        "{}://{}",
        url.scheme().to_ascii_lowercase(),
        endpoint_key_from_url(url)
    )
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_expired(entry: &H2FallbackEntry, now: u64, ttl: Duration) -> bool {
    now.saturating_sub(entry.recorded_at_unix_secs) > ttl.as_secs()
}

fn prune_expired(entries: &mut BTreeMap<String, H2FallbackEntry>, now: u64, ttl: Duration) {
    entries.retain(|_, entry| !is_expired(entry, now, ttl));
}

fn load_fallback_file(path: &Path) -> Option<H2FallbackFile> {
    let raw = fs::read_to_string(path).ok()?;
    let parsed: H2FallbackFile = serde_json::from_str(&raw).ok()?;
    (parsed.version == 1).then_some(parsed)
}

fn persist_fallback_file(path: &Path, state: &H2FallbackFile) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_file_atomic_create_dirs(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn h2_protocol_error_falls_back_to_h1_and_persists_across_restart() {
        let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])
            .expect("generate loopback cert");
        let cert_der = ck.cert.der().clone();
        let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()),
        );

        #[allow(deprecated)] // -- ring provider pinned in workspace
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut server_cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key_der)
            .expect("server cfg");
        server_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let h2_attempts = Arc::new(AtomicUsize::new(0));
        let h1_attempts = Arc::new(AtomicUsize::new(0));
        let h2_clone = Arc::clone(&h2_attempts);
        let h1_clone = Arc::clone(&h1_attempts);

        let server = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let h2_clone = Arc::clone(&h2_clone);
                let h1_clone = Arc::clone(&h1_clone);
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let alpn = tls
                        .get_ref()
                        .1
                        .alpn_protocol()
                        .map(|p| p.to_vec())
                        .unwrap_or_default();
                    if alpn == b"h2" {
                        h2_clone.fetch_add(1, Ordering::SeqCst);
                        let mut buf = [0u8; 24];
                        let _ = tls.read_exact(&mut buf).await;
                        let empty_settings: [u8; 9] = [0, 0, 0, 0x04, 0x00, 0, 0, 0, 0];
                        let goaway_protocol_error: [u8; 17] =
                            [0, 0, 8, 0x07, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
                        let _ = tls.write_all(&empty_settings).await;
                        let _ = tls.write_all(&goaway_protocol_error).await;
                        let _ = tls.flush().await;
                        let _ = tls.shutdown().await;
                    } else {
                        h1_clone.fetch_add(1, Ordering::SeqCst);
                        let mut req = [0u8; 1024];
                        let _ = tls.read(&mut req).await;
                        let resp =
                            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nh1-ok";
                        let _ = tls.write_all(resp).await;
                        let _ = tls.flush().await;
                    }
                });
            }
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir
            .path()
            .join("nested")
            .join("state")
            .join("h2-fallback.json");
        let store = H2FallbackStore::new(Some(store_path.clone()));
        let url = Url::parse(&format!(
            "https://127.0.0.1:{}/v1/data?sig=do-not-persist",
            addr.port()
        ))
        .expect("url");
        let reqwest_cert = reqwest::Certificate::from_der(cert_der.as_ref()).expect("reqwest cert");

        let build_client = |http1_only: bool| {
            let mut b = apply_tls_floor(reqwest::Client::builder())
                .no_proxy()
                .add_root_certificate(reqwest_cert.clone())
                .timeout(Duration::from_secs(5));
            if http1_only {
                b = b.http1_only();
            }
            b.build()
        };

        let resp = send_with_h2_fallback(&store, &url, true, build_client, |c| c.get(url.clone()))
            .await
            .expect("should succeed after falling back to HTTP/1.1");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.text().await.expect("body"), "h1-ok");
        assert_eq!(h2_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(h1_attempts.load(Ordering::SeqCst), 1);
        assert!(store.prefers_http1(&url));
        assert!(store_path.exists());
        let persisted = fs::read_to_string(&store_path).expect("read persisted fallback");
        assert!(!persisted.contains("do-not-persist"));
        assert!(persisted.contains("\"h2_"));

        let restarted = H2FallbackStore::new(Some(store_path));
        assert!(restarted.prefers_http1(&url));
        let resp2 =
            send_with_h2_fallback(&restarted, &url, true, build_client, |c| c.get(url.clone()))
                .await
                .expect("restarted store should go straight to HTTP/1.1");
        assert_eq!(resp2.text().await.expect("body2"), "h1-ok");
        assert_eq!(h2_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(h1_attempts.load(Ordering::SeqCst), 2);

        server.abort();
    }
}
