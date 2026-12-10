//! Wire efficiency for read-heavy snapshot routes: a weak `ETag` over the uncompressed body with
//! `If-None-Match` -> `304 Not Modified`, and zstd (level 5) when the client accepts it. Only
//! exact-sized `200` bodies are buffered; streams, media, already-encoded and tiny bodies pass
//! through untouched.

use axum::{
    body::{Body, HttpBody, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};

/// Bodies smaller than this are sent as they are: the frame overhead outweighs the saving.
const MIN_COMPRESS_BYTES: usize = 1024;
const ZSTD_LEVEL: i32 = 5;
/// A snapshot larger than this is passed through unbuffered rather than held twice in memory.
const MAX_BUFFER_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) async fn snapshot(request: Request, next: Next) -> Response {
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
    let response = next.run(request).await;
    if response.status() != StatusCode::OK
        || response.headers().contains_key(header::CONTENT_ENCODING)
        || response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
            })
        || response
            .body()
            .size_hint()
            .exact()
            .is_none_or(|len| len > MAX_BUFFER_BYTES)
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if !parts.headers.contains_key(header::ETAG) {
        let digest = Sha256::digest(&bytes);
        if let Ok(tag) = HeaderValue::from_str(&format!("W/\"{digest:x}\"")) {
            parts.headers.insert(header::ETAG, tag);
        }
    }
    add_vary(&mut parts.headers);
    if parts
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
    let compressible = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(compressible_type);
    if wants_zstd && compressible && bytes.len() >= MIN_COMPRESS_BYTES {
        // An encoder error leaves the identity body: compression is an optimisation only.
        if let Ok(compressed) = zstd::encode_all(bytes.as_ref(), ZSTD_LEVEL)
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
    !["image/", "video/", "audio/"]
        .iter()
        .any(|prefix| mime.starts_with(prefix))
        && ![
            "font/woff2",
            "application/zip",
            "application/gzip",
            "application/zstd",
            "application/octet-stream",
            "application/pdf",
        ]
        .contains(&mime.as_str())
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
}
