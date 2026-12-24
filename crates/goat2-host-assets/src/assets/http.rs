//! The HTTP routes that serve assets and receive attachment uploads.

use super::*;

/// Cache-Control of an asset URL whose bytes never change ([AssetSource::is_content_addressed], P14-2): a year,
/// and `immutable` so the browser does not ask again on reload either. `private` keeps shared caches out of
/// a person's thread files.
pub const IMMUTABLE_CACHE_CONTROL: &str = "private, max-age=31536000, immutable";
/// Cache-Control of an asset whose bytes can change under its URL (v1 http.ts:118-145): an hour, then the
/// browser revalidates against the strong `ETag`.
pub const REVALIDATED_CACHE_CONTROL: &str = "private, max-age=3600";

/// The Cache-Control an opened local asset answers with.
fn cache_control_for(immutable: bool) -> &'static str {
    if immutable {
        IMMUTABLE_CACHE_CONTROL
    } else {
        REVALIDATED_CACHE_CONTROL
    }
}

/// v1 http.ts:118-145 response headers for an inline asset (with [REVALIDATED_CACHE_CONTROL]; the route
/// answers [IMMUTABLE_CACHE_CONTROL] instead for a content-addressed source).
pub fn response_headers(content_type: &str) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("cache-control", REVALIDATED_CACHE_CONTROL.to_string()),
        ("x-content-type-options", "nosniff".to_string()),
    ];
    let base = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if base == "text/html" {
        headers.push(("content-type", "text/html; charset=utf-8".to_string()));
        headers.push(("content-security-policy", HTML_CSP.to_string()));
    } else {
        headers.push(("content-type", base.clone()));
        if base.ends_with("/xml") || base.ends_with("+xml") || base.contains("/xml-") {
            headers.push(("content-security-policy", XML_CSP.to_string()));
        }
    }
    headers
}

/// GET /api/assets/{token}/{name}: no auth header (iframes and <img> cannot send one); the
/// unguessable token is the capability, as in v1.
///
/// CORS as v1's browser API layer for packaged servers (apps/server/src/httpBrowserCors.ts @916b5ccc1b2,
/// the non-credentialed wildcard): the app page is served from the desktop's own scheme, so the large-text
/// viewer's fetch() of a workspace file (a Range request, reading Content-Range) is cross-origin to this
/// port. No credentials are allowed, so the token stays the only capability; <img>/<iframe> loads are
/// unaffected.
pub(super) fn with_cors(mut response: axum::response::Response) -> axum::response::Response {
    use axum::http::HeaderValue;
    let headers = response.headers_mut();
    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    headers.insert(
        "access-control-expose-headers",
        HeaderValue::from_static("content-range, accept-ranges, content-length, etag"),
    );
    response
}

pub(super) fn refusal(status: axum::http::StatusCode) -> axum::response::Response {
    use axum::response::IntoResponse;
    with_cors(
        (
            status,
            [
                ("cache-control", "no-store"),
                ("x-content-type-options", "nosniff"),
            ],
        )
            .into_response(),
    )
}

pub(super) fn stream_file_range(
    file: StreamedFile,
    length: u64,
    expected_etag: Option<String>,
    #[cfg(test)] test_bytes_read: Arc<std::sync::atomic::AtomicU64>,
) -> axum::body::Body {
    use std::io::Read as _;

    if length == 0 {
        return axum::body::Body::empty();
    }
    let buf_len = STREAM_CHUNK_SIZE.min(length as usize).max(1);
    let stream = futures_util::stream::try_unfold(
        (file, length, vec![0u8; buf_len], expected_etag),
        move |(file, left, mut buf, expected_etag)| {
            #[cfg(test)]
            let counter = test_bytes_read.clone();
            async move {
                if left == 0 {
                    return Ok::<_, std::io::Error>(None);
                }
                let (n, buf, meta) = file
                    .run(move |file| {
                        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                        let n = file.read(&mut buf[..want])?;
                        let last = n as u64 == left;
                        let meta = last.then(|| file.metadata()).transpose()?;
                        Ok((n, buf, meta))
                    })
                    .await?;
                if n == 0 {
                    return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
                }
                let left = left - n as u64;
                // Re-check the open descriptor's strong ETag before emitting the final chunk
                // so an in-place modification mid-transfer aborts the stream before
                // Content-Length completes instead of letting clients commit mixed bytes.
                if let Some(meta) = meta
                    && let Some(expected) = expected_etag.as_deref()
                    && strong_etag_from_metadata(&meta).as_deref() != Some(expected)
                {
                    return Err(std::io::Error::other("asset modified during read"));
                }
                #[cfg(test)]
                counter.fetch_add(n as u64, std::sync::atomic::Ordering::SeqCst);
                let chunk = axum::body::Bytes::copy_from_slice(&buf[..n]);
                Ok(Some((chunk, (file, left, buf, expected_etag))))
            }
        },
    );
    axum::body::Body::from_stream(stream)
}

pub fn router(assets: Arc<AssetService>) -> axum::Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderName, HeaderValue, StatusCode};
    use axum::response::{IntoResponse, Response};
    use std::io::{Seek as _, SeekFrom};

    fn map_open_error(
        err: Result<Result<OpenedAsset, AssetError>, tokio::task::JoinError>,
    ) -> Response {
        match err {
            Ok(Err(AssetError::TooLarge)) => refusal(StatusCode::PAYLOAD_TOO_LARGE),
            Ok(Err(AssetError::Unsatisfiable(total))) => {
                let mut r = refusal(StatusCode::RANGE_NOT_SATISFIABLE);
                r.headers_mut()
                    .insert("accept-ranges", HeaderValue::from_static("bytes"));
                if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    r.headers_mut().insert("content-range", value);
                }
                r
            }
            Ok(Err(AssetError::Busy)) => {
                let mut r = refusal(StatusCode::SERVICE_UNAVAILABLE);
                r.headers_mut()
                    .insert("retry-after", HeaderValue::from_static("1"));
                r
            }
            _ => refusal(StatusCode::NOT_FOUND),
        }
    }

    fn build_asset_response(
        body: axum::body::Body,
        content_type: &str,
        etag: Option<&str>,
        total: u64,
        partial: Option<(u64, u64)>,
        cache_control: &'static str,
    ) -> Response {
        let content_length = match partial {
            Some((start, end)) => end - start + 1,
            None => total,
        };
        let mut response = Response::new(body);
        if let Some((start, end)) = partial {
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                response.headers_mut().insert("content-range", value);
            }
        }
        response.headers_mut().insert(
            axum::http::header::CONTENT_LENGTH,
            HeaderValue::from(content_length),
        );
        response
            .headers_mut()
            .insert("accept-ranges", HeaderValue::from_static("bytes"));
        if let Some(tag) = etag
            && let Ok(value) = HeaderValue::from_str(tag)
        {
            response
                .headers_mut()
                .insert(axum::http::header::ETAG, value);
        }
        for (name, value) in response_headers(content_type) {
            if let Ok(value) = HeaderValue::from_str(&value) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static(name), value);
            }
        }
        response.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        with_cors(response)
    }

    /// Preflight for a Range request Chromium does not treat as simple (several ranges, or a
    /// worker's explicit header set): GET with the Range header, cached 10 minutes as in v1.
    async fn preflight() -> Response {
        let mut response = with_cors(StatusCode::NO_CONTENT.into_response());
        let headers = response.headers_mut();
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("GET, HEAD, OPTIONS"),
        );
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("range, if-range, if-none-match"),
        );
        headers.insert("access-control-max-age", HeaderValue::from_static("600"));
        response
    }

    fn valid_asset_name(name: &str) -> bool {
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
    }

    /// A 304 carries the same Cache-Control as the 200 it stands for, so it renews the stored copy as such.
    fn build_not_modified_response(etag: Option<&str>, cache_control: &'static str) -> Response {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let headers = response.headers_mut();
        headers.insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        headers.insert(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Some(tag) = etag
            && let Ok(value) = HeaderValue::from_str(tag)
        {
            headers.insert(axum::http::header::ETAG, value);
        }
        with_cors(response)
    }

    async fn head(
        State(assets): State<Arc<AssetService>>,
        UrlPath((token, name)): UrlPath<(String, String)>,
        headers: axum::http::HeaderMap,
    ) -> Response {
        if !valid_asset_name(&name) {
            return refusal(StatusCode::BAD_REQUEST);
        }
        let range = headers
            .get(axum::http::header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_range = headers
            .get(axum::http::header::IF_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_none_match = headers
            .get(axum::http::header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if let Some(response) =
            remote::serve_remote(&assets, &token, true, range.as_deref(), if_range.as_deref()).await
        {
            return response;
        }
        let opened = tokio::task::spawn_blocking(move || {
            assets.open_for_http(&token, range.as_deref(), if_range.as_deref())
        })
        .await;
        match opened {
            Ok(Ok(opened)) => {
                drop(opened.file);
                let cache_control = cache_control_for(opened.immutable);
                if if_none_match_matches(if_none_match.as_deref(), opened.etag.as_deref()) {
                    return build_not_modified_response(opened.etag.as_deref(), cache_control);
                }
                build_asset_response(
                    axum::body::Body::empty(),
                    &opened.content_type,
                    opened.etag.as_deref(),
                    opened.total,
                    opened.range,
                    cache_control,
                )
            }
            other => map_open_error(other),
        }
    }

    async fn get(
        State(assets): State<Arc<AssetService>>,
        UrlPath((token, name)): UrlPath<(String, String)>,
        headers: axum::http::HeaderMap,
    ) -> Response {
        if !valid_asset_name(&name) {
            return refusal(StatusCode::BAD_REQUEST);
        }
        let range = headers
            .get(axum::http::header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_range = headers
            .get(axum::http::header::IF_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_none_match = headers
            .get(axum::http::header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if let Some(response) = remote::serve_remote(
            &assets,
            &token,
            false,
            range.as_deref(),
            if_range.as_deref(),
        )
        .await
        {
            return response;
        }
        #[cfg(test)]
        let test_counter = assets.test_body_bytes_read.clone();
        let opened = tokio::task::spawn_blocking(move || {
            assets.open_for_http(&token, range.as_deref(), if_range.as_deref())
        })
        .await;
        match opened {
            Ok(Ok(mut opened)) => {
                let cache_control = cache_control_for(opened.immutable);
                if if_none_match_matches(if_none_match.as_deref(), opened.etag.as_deref()) {
                    drop(opened.file);
                    return build_not_modified_response(opened.etag.as_deref(), cache_control);
                }
                let (start, length) = match opened.range {
                    Some((start, end)) => (start, end - start + 1),
                    None => (0, opened.total),
                };
                // Only moves the file's position: no disk access.
                if start > 0 && opened.file.seek(SeekFrom::Start(start)).is_err() {
                    return refusal(StatusCode::NOT_FOUND);
                }
                let file = StreamedFile::new(opened.file, opened.within.as_deref());
                let body = stream_file_range(
                    file,
                    length,
                    opened.etag.clone(),
                    #[cfg(test)]
                    test_counter,
                );
                build_asset_response(
                    body,
                    &opened.content_type,
                    opened.etag.as_deref(),
                    opened.total,
                    opened.range,
                    cache_control,
                )
            }
            other => map_open_error(other),
        }
    }

    axum::Router::new()
        .route(
            "/api/assets/{token}/{name}",
            axum::routing::get(get).head(head).options(preflight),
        )
        .with_state(assets)
}

/// PUT or POST /api/attachments/upload/{token} (C5-36, [uploads]; v1's web client POSTs,
/// apps/web/src/lib/attachmentUploadQueue.ts:166, the contract names PUT: both behave the same).
/// The Content-Type is not read (v1 http.ts:651-688 checks only Content-Length). The body is exactly the upload's
/// `sizeBytes` raw bytes, streamed (the route reads the raw body, so axum's 2 MB default limit
/// does not apply; the upload's own size is the limit). 200 answers the [goat2_contracts::ChatAttachment]
/// JSON to name in send_input; 400, 404, 409, 413 and 503 (Retry-After: 1) as
/// [uploads::UploadError::status]. CORS as `/api/assets` (no credentials: the token is the only
/// capability), with a preflight for PUT, POST and a Content-Type.
pub fn upload_router(uploads: Arc<uploads::AttachmentUploads>) -> axum::Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderValue, StatusCode};
    use axum::response::{IntoResponse, Response};
    async fn preflight() -> Response {
        let mut response = with_cors(StatusCode::NO_CONTENT.into_response());
        let headers = response.headers_mut();
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("PUT, POST, OPTIONS"),
        );
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("content-type"),
        );
        headers.insert("access-control-max-age", HeaderValue::from_static("600"));
        response
    }
    async fn put(
        State(uploads): State<Arc<uploads::AttachmentUploads>>,
        UrlPath(token): UrlPath<String>,
        headers: axum::http::HeaderMap,
        body: axum::body::Body,
    ) -> Response {
        let content_length = headers
            .get(axum::http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        match uploads.put(token, content_length, body).await {
            Ok(attachment) => with_cors(
                (
                    StatusCode::OK,
                    [
                        ("cache-control", "no-store"),
                        ("x-content-type-options", "nosniff"),
                    ],
                    axum::Json(attachment),
                )
                    .into_response(),
            ),
            Err(e) => {
                let status =
                    StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut r = refusal(status);
                if e == uploads::UploadError::Busy {
                    r.headers_mut()
                        .insert("retry-after", HeaderValue::from_static("1"));
                }
                r
            }
        }
    }
    axum::Router::new()
        .route(
            "/api/attachments/upload/{token}",
            axum::routing::put(put).post(put).options(preflight),
        )
        .with_state(uploads)
}
