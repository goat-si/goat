//! Wire efficiency for read-heavy snapshot routes: a weak `ETag` over the uncompressed body with
//! `If-None-Match` -> `304 Not Modified`, and zstd (level 5) when the client accepts it. Only
//! exact-sized `200` bodies are buffered. These pass through untouched (no buffering, no `ETag`,
//! no encoding): any other status, `Cache-Control: no-store` (secrets and one-shot reads never get a
//! compression side channel or a validator), a body that already has `Content-Encoding` or a
//! `Content-Range`, streams (`text/event-stream`, `multipart/x-mixed-replace`), already-compressed
//! media ([PASS_THROUGH_TYPES]) and bodies of unknown size. Bodies under [MIN_COMPRESS_BYTES], and
//! bodies zstd does not shrink, keep their `ETag` and go out as they are.
//!
//! URLs whose bytes never change (content-addressed or write-once blobs, P14-2) answer
//! [IMMUTABLE_CACHE_CONTROL] instead of revalidating: the browser's private copy is a hit for a year and is
//! not asked for again on reload. `tests/route_wire_classification.rs` allows it only on routes classified
//! `Immutable` or `Media` (the asset route, for its content-addressed sources only).

use axum::{
    body::{Body, HttpBody, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};

/// `private, max-age=31536000, immutable`: one value for every immutable answer of the host.
pub use goat2_host_assets::assets::IMMUTABLE_CACHE_CONTROL;

/// Optional HTTP header carrying a client's persisted `eventLogId` on conditional snapshot reads.
pub const EVENT_LOG_ID_HEADER: &str = "x-goat-event-log-id";

/// Response extension carrying the host's active `eventLogId`.
///
/// [`snapshot`] computes the weak `ETag` and evaluates `If-None-Match` strictly BEFORE injecting
/// `eventLogId` into a JSON object body, so ordinary host restarts (which rotate `eventLogId`
/// without changing snapshot content) preserve `304 Not Modified`.
#[derive(Debug, Clone)]
pub struct SnapshotEventLogId(pub String);

/// Callback validating whether a client's presented `eventLogId` is held by the host's lineage.
pub type LineageCheckFn = std::sync::Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;

/// Optional response extension validating whether the client's presented `eventLogId` is still
/// held by the host's event-log lineage (returns `false` after a backup rollback, bypassing `304`
/// so the client receives a fresh `200 OK` snapshot).
#[derive(Clone)]
pub struct SnapshotLineageGuard(pub LineageCheckFn);

/// Attach `event_log_id` to an HTTP snapshot response so [`snapshot`] injects it after ETag
/// calculation.
pub fn attach_event_log_id(response: &mut Response, event_log_id: String) {
    response
        .extensions_mut()
        .insert(SnapshotEventLogId(event_log_id));
}

/// Bodies smaller than this are sent as they are: the frame overhead outweighs the saving.
pub const MIN_COMPRESS_BYTES: usize = 512;
/// Bodies from this size on are hashed and compressed on Tokio's blocking pool, so a large
/// snapshot (up to [MAX_BUFFER_BYTES]) never holds an async worker thread for the SHA-256 and
/// zstd passes.
pub const OFFLOAD_BYTES: usize = 64 * 1024;
const ZSTD_LEVEL: i32 = 5;
/// A snapshot larger than this is passed through unbuffered rather than held twice in memory.
const MAX_BUFFER_BYTES: u64 = 64 * 1024 * 1024;
/// Media types that pass through untouched: streams, and bodies that are already compressed.
/// A trailing `/` matches the whole family.
const PASS_THROUGH_TYPES: [&str; 9] = [
    "text/event-stream",
    "multipart/x-mixed-replace",
    "image/png",
    "image/jpeg",
    "image/webp",
    "video/",
    "audio/",
    "application/zstd",
    "application/wasm",
];

/// The snapshot middleware (`axum::middleware::from_fn(snapshot)`). Methods other than `GET` and
/// `HEAD` go straight through, so it may sit on a router that also has write routes.
pub async fn snapshot(request: Request, next: Next) -> Response {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return next.run(request).await;
    }
    let wants_zstd = accepts_zstd(request.headers());
    let validators: Vec<_> = request
        .headers()
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .cloned()
        .collect();
    let client_event_log_id = extract_client_event_log_id(&request);
    let response = next.run(request).await;
    if passes_through(&response)
        || response
            .body()
            .size_hint()
            .exact()
            .is_none_or(|len| len > MAX_BUFFER_BYTES)
    {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    finish_snapshot(
        parts,
        bytes,
        &validators,
        client_event_log_id.as_deref(),
        wants_zstd,
    )
    .await
}

/// The `ETag`, the `304` answer and the zstd encoding of a buffered `200` body; from
/// [OFFLOAD_BYTES] on, the hash and the encoding run on the blocking pool.
async fn finish_snapshot(
    mut parts: axum::http::response::Parts,
    bytes: axum::body::Bytes,
    validators: &[HeaderValue],
    client_event_log_id: Option<&str>,
    wants_zstd: bool,
) -> Response {
    let event_log_id = parts
        .extensions
        .remove::<SnapshotEventLogId>()
        .map(|ext| ext.0);
    let lineage_valid = parts
        .extensions
        .remove::<SnapshotLineageGuard>()
        .is_none_or(|guard| (guard.0)(client_event_log_id));
    if !parts.headers.contains_key(header::ETAG) {
        let body = bytes.clone();
        if let Some(digest) = off_worker(bytes.len(), move || Sha256::digest(&body)).await
            && let Ok(tag) = HeaderValue::from_str(&format!("W/\"{digest:x}\""))
        {
            parts.headers.insert(header::ETAG, tag);
        }
    }
    add_vary(&mut parts.headers);
    if lineage_valid
        && parts
            .headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|etag| {
                validators
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .any(|value| matches_etag(value, etag))
            })
    {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    let bytes = match event_log_id.as_deref() {
        Some(id) if is_json_content_type(&parts.headers) => {
            inject_event_log_id_into_json_bytes(bytes, id)
        }
        _ => bytes,
    };
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    let compressible = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(compressible_type);
    if wants_zstd && compressible && bytes.len() >= MIN_COMPRESS_BYTES {
        // An encoder error leaves the identity body: compression is an optimisation only.
        let body = bytes.clone();
        let encoded = off_worker(bytes.len(), move || {
            zstd::encode_all(body.as_ref(), ZSTD_LEVEL).ok()
        })
        .await
        .flatten();
        if let Some(compressed) = encoded
            && compressed.len() < bytes.len()
        {
            parts
                .headers
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("zstd"));
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(compressed.len()));
            return Response::from_parts(parts, Body::from(compressed));
        }
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// Runs `work` in place for a body under [OFFLOAD_BYTES], else on the blocking pool. None when
/// the blocking task did not finish (cancelled at runtime shutdown, or it panicked, which is
/// logged): the caller then leaves that optional step out (no `ETag`, or the identity body), as
/// it does for an encoder error.
async fn off_worker<T: Send + 'static>(
    len: usize,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if len < OFFLOAD_BYTES {
        return Some(work());
    }
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => Some(done),
        Err(err) if err.is_panic() => {
            tracing::error!(target: "goat2_host_ws::http_wire", %err, len, "snapshot hash or encode panicked");
            None
        }
        Err(_) => None,
    }
}

/// Whether a response must leave exactly as the handler built it (see the module docs).
fn passes_through(response: &Response) -> bool {
    let headers = response.headers();
    response.status() != StatusCode::OK
        || headers.contains_key(header::CONTENT_ENCODING)
        || headers.contains_key(header::CONTENT_RANGE)
        || headers
            .get_all(header::CACHE_CONTROL)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|directive| directive.trim().eq_ignore_ascii_case("no-store"))
        || headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                let mime = v
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                PASS_THROUGH_TYPES.iter().any(|kind| {
                    if kind.ends_with('/') {
                        mime.starts_with(kind)
                    } else {
                        mime == *kind
                    }
                })
            })
}

fn accepts_zstd(headers: &HeaderMap) -> bool {
    let mut explicit = None;
    let mut wildcard = None;
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(value) = value.to_str() else { continue };
        for item in value.split(',') {
            let mut parts = item.trim().split(';');
            let coding = parts.next().unwrap_or("").trim();
            let mut quality = 1.0_f32;
            for parameter in parts {
                let Some((name, value)) = parameter.trim().split_once('=') else {
                    quality = 0.0;
                    break;
                };
                if name.trim().eq_ignore_ascii_case("q") {
                    quality = value
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|q| (0.0..=1.0).contains(q))
                        .unwrap_or(0.0);
                }
            }
            if coding.eq_ignore_ascii_case("zstd") {
                explicit = Some(quality);
            } else if coding == "*" {
                wildcard = Some(quality);
            }
        }
    }
    explicit.or(wildcard).is_some_and(|q| q > 0.0)
}

fn compressible_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    // Text images (SVG) compress well; every other image format is already compressed.
    let compressed_image = mime.starts_with("image/") && mime != "image/svg+xml";
    let binary = [
        "font/woff2",
        "application/zip",
        "application/gzip",
        "application/octet-stream",
        "application/pdf",
    ]
    .contains(&mime.as_str());
    !compressed_image && !binary
}

fn matches_etag(value: &str, etag: &str) -> bool {
    fn weak(s: &str) -> &str {
        s.trim().strip_prefix("W/").unwrap_or(s.trim())
    }
    let tag = weak(etag);
    let mut quoted = false;
    let mut start = 0;
    for (index, ch) in value.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        }
        if ch == ',' && !quoted {
            let candidate = value[start..index].trim();
            if candidate == "*" || weak(candidate) == tag {
                return true;
            }
            start = index + 1;
        }
    }
    let candidate = value[start..].trim();
    candidate == "*" || weak(candidate) == tag
}

fn extract_client_event_log_id(request: &Request) -> Option<String> {
    if let Some(header_val) = request
        .headers()
        .get(EVENT_LOG_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(header_val.to_owned());
    }
    let query = request.uri().query()?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "eventLogId"
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let mime = v
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            mime == "application/json" || mime.ends_with("+json")
        })
}

/// Inject `"eventLogId":"<id>"` into a top-level JSON object outside ETag calculation without
/// re-parsing large snapshot payloads. Leaves non-object JSON or payloads already carrying the
/// field unchanged.
fn inject_event_log_id_into_json_bytes(
    bytes: axum::body::Bytes,
    event_log_id: &str,
) -> axum::body::Bytes {
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return bytes;
    };
    let trimmed = text.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return bytes;
    }
    if trimmed.contains("\"eventLogId\"")
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
        && map.contains_key("eventLogId")
    {
        return bytes;
    }
    let Ok(encoded_id) = serde_json::to_string(event_log_id) else {
        return bytes;
    };
    let inner = trimmed[1..trimmed.len() - 1].trim();
    let mut out = String::with_capacity(trimmed.len() + encoded_id.len() + 18);
    out.push('{');
    if !inner.is_empty() {
        out.push_str(inner);
        out.push(',');
    }
    out.push_str("\"eventLogId\":");
    out.push_str(&encoded_id);
    out.push('}');
    axum::body::Bytes::from(out)
}

fn add_vary(headers: &mut HeaderMap) {
    if !headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim() == "*" || v.trim().eq_ignore_ascii_case("accept-encoding"))
    {
        headers.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        http::{StatusCode, header},
        routing::get,
    };

    async fn server() -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/json",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        "x".repeat(4096),
                    )
                }),
            )
            .route("/tiny", get(|| async { "tiny" }))
            .route(
                "/image",
                get(|| async { ([(header::CONTENT_TYPE, "image/png")], "x".repeat(4096)) }),
            )
            .route(
                "/stream",
                get(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from_stream(futures_util::stream::pending::<
                            Result<axum::body::Bytes, std::io::Error>,
                        >()))
                        .unwrap()
                }),
            )
            .route("/unauthorized", get(|| async { StatusCode::UNAUTHORIZED }))
            .route(
                "/mid",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        "y".repeat(600),
                    )
                }),
            )
            .route(
                "/secret",
                get(|| async {
                    (
                        [
                            (header::CONTENT_TYPE, "application/json"),
                            (header::CACHE_CONTROL, "private, No-Store"),
                        ],
                        "s".repeat(4096),
                    )
                }),
            )
            .route(
                "/range",
                get(|| async {
                    (
                        [
                            (header::CONTENT_TYPE, "text/plain"),
                            (header::CONTENT_RANGE, "bytes 0-4095/8192"),
                        ],
                        "r".repeat(4096),
                    )
                }),
            )
            .route(
                "/mjpeg",
                get(|| async {
                    (
                        [(
                            header::CONTENT_TYPE,
                            "multipart/x-mixed-replace; boundary=f",
                        )],
                        "m".repeat(4096),
                    )
                }),
            )
            .route(
                "/wasm",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/wasm")],
                        "w".repeat(4096),
                    )
                }),
            )
            .route(
                "/svg",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "image/svg+xml")],
                        "<g/>".repeat(1024),
                    )
                }),
            )
            .layer(axum::middleware::from_fn(snapshot));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, task)
    }

    #[tokio::test]
    async fn compression_and_etag_round_trip() {
        let (url, task) = server().await;
        let client = reqwest::Client::new();
        let res = client
            .get(format!("{url}/json"))
            .header("accept-encoding", "gzip, zstd;q=0.5")
            .send()
            .await
            .unwrap();
        assert_eq!(res.headers().get("content-encoding").unwrap(), "zstd");
        let tag = res.headers().get("etag").unwrap().clone();
        let bytes = res.bytes().await.unwrap();
        assert_eq!(
            zstd::decode_all(bytes.as_ref()).unwrap(),
            "x".repeat(4096).as_bytes()
        );
        let res = client
            .get(format!("{url}/json"))
            .header("if-none-match", tag)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
        assert!(res.headers().contains_key("etag"));
        assert!(res.bytes().await.unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn bypasses_tiny_media_stream_identity_and_unauthorized() {
        let (url, task) = server().await;
        let client = reqwest::Client::new();
        for path in ["tiny", "image", "stream", "unauthorized"] {
            let res = client
                .get(format!("{url}/{path}"))
                .header("accept-encoding", "zstd")
                .send()
                .await
                .unwrap();
            assert!(!res.headers().contains_key("content-encoding"), "{path}");
            if path == "stream" || path == "unauthorized" {
                assert!(!res.headers().contains_key("etag"), "{path}");
            }
        }
        for encoding in [None, Some("zstd;q=0"), Some("*;q=1, zstd;q=0")] {
            let mut req = client.get(format!("{url}/json"));
            if let Some(value) = encoding {
                req = req.header("accept-encoding", value);
            }
            let res = req.send().await.unwrap();
            assert!(!res.headers().contains_key("content-encoding"));
            assert_eq!(res.bytes().await.unwrap(), "x".repeat(4096));
        }
        task.abort();
    }

    #[tokio::test]
    async fn no_store_range_streams_and_compressed_media_pass_through_untouched() {
        let (url, task) = server().await;
        let client = reqwest::Client::new();
        for path in ["secret", "range", "mjpeg", "wasm", "image"] {
            let res = client
                .get(format!("{url}/{path}"))
                .header("accept-encoding", "zstd")
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert!(!res.headers().contains_key("content-encoding"), "{path}");
            assert!(!res.headers().contains_key("etag"), "{path}");
            assert!(!res.headers().contains_key("vary"), "{path}");
            assert_eq!(res.bytes().await.unwrap().len(), 4096, "{path}");
        }
        // A no-store body never answers 304 either, whatever validator the client sends.
        let res = client
            .get(format!("{url}/secret"))
            .header("if-none-match", "*")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        task.abort();
    }

    #[tokio::test]
    async fn compresses_from_512_bytes_and_text_images() {
        assert_eq!(MIN_COMPRESS_BYTES, 512);
        let (url, task) = server().await;
        let client = reqwest::Client::new();
        for (path, expected) in [("mid", "y".repeat(600)), ("svg", "<g/>".repeat(1024))] {
            let res = client
                .get(format!("{url}/{path}"))
                .header("accept-encoding", "zstd")
                .send()
                .await
                .unwrap();
            assert_eq!(
                res.headers().get("content-encoding").unwrap(),
                "zstd",
                "{path}"
            );
            let bytes = res.bytes().await.unwrap();
            assert!(bytes.len() < expected.len(), "{path}");
            assert_eq!(
                zstd::decode_all(bytes.as_ref()).unwrap(),
                expected.as_bytes()
            );
        }
        task.abort();
    }

    #[tokio::test]
    async fn conditional_lists_wildcard_and_head() {
        let (url, task) = server().await;
        let client = reqwest::Client::new();
        let res = client.get(format!("{url}/json")).send().await.unwrap();
        let tag = res.headers().get("etag").unwrap().to_str().unwrap();
        let strong = tag.strip_prefix("W/").unwrap();
        for value in [format!("\"other\", {strong}"), "*".into()] {
            let res = client
                .get(format!("{url}/json"))
                .header("if-none-match", value)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
            assert!(
                res.headers()
                    .get("vary")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .contains("Accept-Encoding")
            );
        }
        let res = client
            .head(format!("{url}/json"))
            .header("accept-encoding", "zstd")
            .send()
            .await
            .unwrap();
        assert_eq!(res.headers().get("etag").unwrap(), tag);
        assert_eq!(res.headers().get("content-encoding").unwrap(), "zstd");
        assert!(res.bytes().await.unwrap().is_empty());
        task.abort();
    }

    /// A snapshot body from 64 KiB on is hashed and compressed on the blocking pool: the async
    /// worker that serves it stays free meanwhile (another task on a single-thread runtime runs
    /// before the answer is ready).
    #[tokio::test(flavor = "current_thread")]
    async fn large_snapshot_bodies_hash_and_compress_off_the_async_worker() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let body =
            serde_json::json!({ "rows": "row of a large snapshot body\n".repeat(16 * 1024) })
                .to_string();
        assert!(body.len() >= 256 * 1024);
        let (mut parts, ()) = Response::new(()).into_parts();
        parts.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let answered = Arc::new(AtomicBool::new(false));
        let seen_before_answer = Arc::new(AtomicBool::new(false));
        // Runs at the first point the snapshot gives the thread back.
        let observer = {
            let (answered, seen) = (answered.clone(), seen_before_answer.clone());
            tokio::spawn(async move {
                seen.store(!answered.load(Ordering::SeqCst), Ordering::SeqCst);
            })
        };
        let response = finish_snapshot(parts, body.clone().into(), &[], None, true).await;
        answered.store(true, Ordering::SeqCst);
        observer.await.unwrap();
        assert!(
            seen_before_answer.load(Ordering::SeqCst),
            "a 256 KiB body was hashed and compressed on the async worker"
        );
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "zstd");
        assert!(response.headers().contains_key(header::ETAG));
        let packed = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(zstd::decode_all(packed.as_ref()).unwrap(), body.as_bytes());

        // A small body is answered in place, with no hop.
        let (mut parts, ()) = Response::new(()).into_parts();
        parts.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let small = "s".repeat(4096);
        let response = finish_snapshot(parts, small.into(), &[], None, true).await;
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "zstd");
    }

    #[tokio::test]
    async fn http_snapshot_event_log_id_preserves_304_on_ordinary_restart_and_bypasses_on_rollback()
    {
        use std::sync::{Arc, Mutex};

        let active_boot = Arc::new(Mutex::new("boot111111111111".to_owned()));
        let valid_client_ids = Arc::new(Mutex::new(vec!["boot111111111111".to_owned()]));
        let boot_for_route = active_boot.clone();
        let valid_for_route = valid_client_ids.clone();

        let app = Router::new()
            .route(
                "/snapshot",
                get(move || {
                    let boot = boot_for_route.lock().unwrap().clone();
                    let valid = valid_for_route.clone();
                    async move {
                        let mut resp = Response::builder()
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(
                                r#"{"cards":[{"id":"t-1"}],"snapshotSequence":7}"#,
                            ))
                            .unwrap();
                        attach_event_log_id(&mut resp, boot);
                        resp.extensions_mut().insert(SnapshotLineageGuard(Arc::new(
                            move |client_id| match client_id {
                                None => true,
                                Some(id) => valid.lock().unwrap().iter().any(|k| k == id),
                            },
                        )));
                        resp
                    }
                }),
            )
            .layer(axum::middleware::from_fn(snapshot));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();

        // Boot 1: 200 OK injects eventLogId outside the ETag hash.
        let res1 = client.get(format!("{url}/snapshot")).send().await.unwrap();
        assert_eq!(res1.status(), StatusCode::OK);
        let etag1 = res1
            .headers()
            .get("etag")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let body1: serde_json::Value = res1.json().await.unwrap();
        assert_eq!(body1["eventLogId"], "boot111111111111");
        assert_eq!(body1["snapshotSequence"], 7);

        // Ordinary host restart rotates active eventLogId to boot2, while boot1 stays in lineage.
        *active_boot.lock().unwrap() = "boot222222222222".to_owned();
        valid_client_ids
            .lock()
            .unwrap()
            .push("boot222222222222".to_owned());

        let res_restart = client
            .get(format!("{url}/snapshot"))
            .header("if-none-match", &etag1)
            .header(EVENT_LOG_ID_HEADER, "boot111111111111")
            .send()
            .await
            .unwrap();
        assert_eq!(
            res_restart.status(),
            StatusCode::NOT_MODIFIED,
            "ordinary restart rotating eventLogId must preserve 304 Not Modified"
        );
        assert_eq!(res_restart.headers().get("etag").unwrap(), &etag1);

        // Backup rollback: client holds a rolled-back ghost boot ID not present in valid_client_ids.
        let res_rollback = client
            .get(format!("{url}/snapshot?eventLogId=ghost99999999999"))
            .header("if-none-match", &etag1)
            .send()
            .await
            .unwrap();
        assert_eq!(
            res_rollback.status(),
            StatusCode::OK,
            "backup rollback invalidating eventLogId must bypass 304 and force full snapshot"
        );
        let body_rollback: serde_json::Value = res_rollback.json().await.unwrap();
        assert_eq!(body_rollback["eventLogId"], "boot222222222222");

        task.abort();
    }
}
