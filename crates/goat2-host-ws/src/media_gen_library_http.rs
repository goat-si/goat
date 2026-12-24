//! HTTP boundary for the media library and its short-lived file capabilities.
use super::*;
use axum::{
    extract::{Path, RawQuery},
    http::{HeaderValue, header},
};
use goat2_contracts::{MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaKind, MediaLibraryUpdateArgs};
use goat2_host_kit::streamed_file::StreamedFile;
use goat2_host_media_gen::{
    file_tokens::{FileTokens, FileVariant},
    library::MediaLibrary,
};

fn not_found(state: &MediaGenHttpState, headers: &HeaderMap) -> Response {
    finish(
        state,
        headers,
        json_response(
            StatusCode::NOT_FOUND,
            json!({"error":{"code":"not_found","message":"Media item not found."}}),
        ),
    )
}
fn failure(state: &MediaGenHttpState, headers: &HeaderMap, error: MediaGenError) -> Response {
    error_response(state, headers, error)
}
fn bad(s: &str) -> MediaGenError {
    MediaGenError::InvalidRequest(s.into())
}

// Test seam: file bytes the file route loaded into memory on this thread (the route's own reads).
#[cfg(test)]
thread_local! {
    static FILE_BYTES_LOADED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
pub(super) fn reset_file_bytes_loaded() {
    FILE_BYTES_LOADED.with(|c| c.set(0));
}
#[cfg(test)]
pub(super) fn file_bytes_loaded() -> u64 {
    FILE_BYTES_LOADED.with(std::cell::Cell::get)
}
fn note_file_bytes_loaded(_n: usize) {
    #[cfg(test)]
    FILE_BYTES_LOADED.with(|c| c.set(c.get() + _n as u64));
}

pub(super) async fn list(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    if state.allow_peer_proxy {
        match crate::peer_http_proxy::extract_remote_machine(&*state.host, query.as_deref()) {
            Ok(Some((machine_id, remaining))) => {
                let target = if remaining.is_empty() {
                    "/api/media-gen/library".to_owned()
                } else {
                    format!("/api/media-gen/library?{remaining}")
                };
                return match crate::peer_http_proxy::proxy_peer_http(
                    &*state.host,
                    &machine_id,
                    crate::peer_http_proxy::PeerHttpRequest {
                        method: "GET",
                        path_and_query: &target,
                        content_type: None,
                        body: &[],
                        max_response_bytes: MAX_PEER_JSON_RESPONSE_BYTES,
                        timeout: PEER_MEDIA_QUERY_TIMEOUT,
                    },
                )
                .await
                {
                    Ok(resp) => finish_peer_media_json(
                        &state,
                        &headers,
                        resp,
                        "Update GOAT 2 on that machine to load its media library remotely.",
                    ),
                    Err(err) => finish(
                        &state,
                        &headers,
                        json_response(
                            err.status(),
                            json!({"error": {"code": err.code(), "message": err.message()}}),
                        ),
                    ),
                };
            }
            Ok(None) => {}
            Err(msg) => return failure(&state, &headers, bad(msg)),
        }
    }
    let mut kind = None;
    let mut saved = None;
    let mut cursor = None;
    let mut attachment = None;
    let mut thread = None;
    let mut limit = 60usize;
    let mut seen = std::collections::HashSet::new();
    for (k, v) in url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes()) {
        if !seen.insert(k.to_string()) {
            return failure(&state, &headers, bad("Duplicate query parameter."));
        }
        match k.as_ref() {
            "kind" => {
                kind = match v.as_ref() {
                    "image" => Some(MediaKind::Image),
                    "video" => Some(MediaKind::Video),
                    _ => return failure(&state, &headers, bad("Invalid kind.")),
                }
            }
            "saved" => {
                saved = match v.as_ref() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => return failure(&state, &headers, bad("Invalid saved filter.")),
                }
            }
            "cursor" => cursor = Some(v.to_string()),
            "attachmentId" => {
                if v.is_empty()
                    || v.len() > 128
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                    || v.contains("..")
                {
                    return failure(&state, &headers, bad("Invalid attachmentId."));
                }
                attachment = Some(v.to_string());
            }
            "threadId" => {
                let id = ThreadId::new(v.to_string());
                if validate_thread_id(&id).is_err() {
                    return failure(&state, &headers, bad("Invalid threadId."));
                }
                thread = Some(v.to_string());
            }
            "limit" => {
                limit = match v.parse::<usize>() {
                    Ok(n) if (1..=100).contains(&n) => n,
                    _ => return failure(&state, &headers, bad("Invalid limit.")),
                }
            }
            _ => return failure(&state, &headers, bad("Invalid query parameter.")),
        }
    }
    let data = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        let lib = MediaLibrary::new(&data)?;
        let mut page = lib.list_matching(
            kind,
            saved,
            cursor.as_deref(),
            limit,
            attachment.as_deref(),
            thread.as_deref(),
        )?;
        let tokens = FileTokens::new(&data);
        for item in &mut page.items {
            tokens.decorate(item);
        }
        Ok::<_, MediaGenError>(page)
    })
    .await;
    match result {
        Ok(Ok(page)) => finish(&state, &headers, json_response(StatusCode::OK, page)),
        Ok(Err(e)) => failure(&state, &headers, e),
        Err(_) => failure(
            &state,
            &headers,
            MediaGenError::Storage("Library task failed.".into()),
        ),
    }
}
pub(super) async fn patch(
    State(state): State<MediaGenHttpState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(r) => return finish(&state, &headers, *r),
    };
    let args: MediaLibraryUpdateArgs = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return failure(&state, &headers, bad("Invalid update body.")),
    };
    let Some(saved) = args.saved else {
        return failure(&state, &headers, bad("Missing saved value."));
    };
    let data = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        let lib = MediaLibrary::new(&data)?;
        let mut item = lib.set_saved(&id, saved)?;
        if let Some(i) = &mut item {
            FileTokens::new(&data).decorate(i);
        }
        Ok::<_, MediaGenError>(item)
    })
    .await;
    match result {
        Ok(Ok(Some(item))) => finish(&state, &headers, json_response(StatusCode::OK, item)),
        Ok(Ok(None)) => not_found(&state, &headers),
        Ok(Err(e)) => failure(&state, &headers, e),
        Err(_) => failure(
            &state,
            &headers,
            MediaGenError::Storage("Library task failed.".into()),
        ),
    }
}
pub(super) async fn delete(
    State(state): State<MediaGenHttpState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    let data = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || MediaLibrary::new(&data)?.delete(&id)).await {
        Ok(Ok(true)) => finish(
            &state,
            &headers,
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(Body::empty())
                .unwrap(),
        ),
        Ok(Ok(false)) => not_found(&state, &headers),
        Ok(Err(e)) => failure(&state, &headers, e),
        Err(_) => failure(
            &state,
            &headers,
            MediaGenError::Storage("Library task failed.".into()),
        ),
    }
}
pub(super) async fn upload(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    if !matches!(
        content_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return failure(&state, &headers, bad("Unsupported content type."));
    }
    let bytes = match read_bounded_body(&headers, body, MEDIA_GENERATED_IMAGE_MAX_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return finish(
                &state,
                &headers,
                json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error":{"code":"payload_too_large","message":"Image exceeds size limit."}}),
                ),
            );
        }
    };
    if goat2_host_media_gen::inputs::sniff_image_mime(&bytes) != Some(content_type.as_str()) {
        return failure(
            &state,
            &headers,
            bad("Image content does not match content type."),
        );
    }
    let data = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || MediaLibrary::new(&data)?.save_input(&bytes)).await {
        Ok(Ok(result)) => finish(&state, &headers, json_response(StatusCode::OK, result)),
        Ok(Err(e)) => failure(&state, &headers, e),
        Err(_) => failure(
            &state,
            &headers,
            MediaGenError::Storage("Library task failed.".into()),
        ),
    }
}
fn range(raw: &str, len: usize) -> Option<(usize, usize)> {
    let v = raw.strip_prefix("bytes=")?;
    if v.contains(',') || len == 0 {
        return None;
    }
    let (a, b) = v.split_once('-')?;
    if a.is_empty() {
        let suffix: usize = b.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((len.saturating_sub(suffix), len - 1));
    }
    let start: usize = a.parse().ok()?;
    if start >= len {
        return None;
    }
    let end = if b.is_empty() {
        len - 1
    } else {
        b.parse::<usize>().ok()?.min(len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}
/// Every file answer (200, 206, 416): never sniffed into another type, and a sandboxed document if
/// a browser opens the capability URL as a page (as the asset route, assets/http.rs).
fn attach_file_security_headers(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
}
/// The download name inside a quoted Content-Disposition: letters, digits, '.', '-' and '_' only,
/// so a quote, backslash, ';' or non-ASCII character can never end or bend the parameter.
fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .take(128)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "media".into()
    } else {
        cleaned
    }
}
const FILE_STREAM_CHUNK: u64 = 64 * 1024;
/// Streams `length` bytes from the file's current offset in bounded chunks, so a range of a large
/// video never loads the whole file. A file that ends early fails the body instead of answering short.
fn stream_file(file: StreamedFile, length: u64) -> Body {
    use std::io::Read as _;
    if length == 0 {
        return Body::empty();
    }
    let buf_len = FILE_STREAM_CHUNK.min(length) as usize;
    let stream = futures_util::stream::try_unfold(
        (file, length, vec![0u8; buf_len]),
        |(file, left, mut buf)| async move {
            if left == 0 {
                return Ok(None);
            }
            let (n, buf) = file
                .run(move |file| {
                    let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                    file.read(&mut buf[..want]).map(|n| (n, buf))
                })
                .await?;
            if n == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
            }
            note_file_bytes_loaded(n);
            let chunk = axum::body::Bytes::copy_from_slice(&buf[..n]);
            Ok::<_, std::io::Error>(Some((chunk, (file, left - n as u64, buf))))
        },
    );
    Body::from_stream(stream)
}
enum FileSource {
    /// The full file, opened and checked, not read.
    Disk(std::fs::File, u64),
    /// A small generated thumbnail.
    Memory(Vec<u8>),
}
pub(super) async fn file(
    State(state): State<MediaGenHttpState>,
    Path(token): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if state.allow_peer_proxy {
        match crate::peer_http_proxy::extract_remote_machine(&*state.host, query.as_deref()) {
            Ok(Some((machine_id, _))) => {
                if token.is_empty()
                    || token.len() > 256
                    || !token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                    || token.contains("..")
                {
                    return not_found(&state, &headers);
                }
                let target = format!("/api/media-gen/file/{token}");
                let max_bytes = MEDIA_GENERATED_IMAGE_MAX_BYTES;
                return match crate::peer_http_proxy::proxy_peer_http(
                    &*state.host,
                    &machine_id,
                    crate::peer_http_proxy::PeerHttpRequest {
                        method: "GET",
                        path_and_query: &target,
                        content_type: None,
                        body: &[],
                        max_response_bytes: max_bytes,
                        timeout: PEER_MEDIA_QUERY_TIMEOUT,
                    },
                )
                .await
                {
                    Ok(resp) if resp.status == StatusCode::OK => {
                        let Some(mime) = goat2_host_media_gen::inputs::sniff_image_mime(&resp.body)
                        else {
                            return not_found(&state, &headers);
                        };
                        let mut response = Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, mime)
                            .header(header::CONTENT_LENGTH, resp.body.len())
                            .header(header::CACHE_CONTROL, "private, max-age=3600")
                            .body(Body::from(resp.body))
                            .unwrap_or_else(|_| Response::new(Body::empty()));
                        attach_file_security_headers(&mut response);
                        if let Some(g) = &state.http_guard {
                            attach_origin_cors(g, &headers, &mut response);
                        }
                        response
                    }
                    Ok(resp) if resp.status == StatusCode::NOT_FOUND => not_found(&state, &headers),
                    Ok(_) => finish(
                        &state,
                        &headers,
                        json_response(
                            StatusCode::BAD_GATEWAY,
                            json!({"error": {"code": "remote_error", "message": "Failed to load remote media file."}}),
                        ),
                    ),
                    Err(err) => finish(
                        &state,
                        &headers,
                        json_response(
                            err.status(),
                            json!({"error": {"code": err.code(), "message": err.message()}}),
                        ),
                    ),
                };
            }
            Ok(None) => {}
            Err(msg) => return failure(&state, &headers, bad(msg)),
        }
    }
    let Some((id, variant)) = FileTokens::new(&state.data_dir).resolve(&token) else {
        return not_found(&state, &headers);
    };
    let data = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        let lib = MediaLibrary::new(&data)?;
        let Some(item) = lib.get(&id)? else {
            return Ok(None);
        };
        let (source, mime) = match variant {
            FileVariant::Full => {
                let (file, len) = lib.open_item(&item)?;
                (FileSource::Disk(file, len), item.mime_type.clone())
            }
            FileVariant::Thumb => {
                let (b, m) = lib.thumbnail(&item)?;
                (FileSource::Memory(b), m.to_owned())
            }
        };
        Ok::<_, MediaGenError>(Some((item, source, mime)))
    })
    .await;
    let (item, source, mime) = match result {
        Ok(Ok(Some(v))) => v,
        Ok(Ok(None)) => return not_found(&state, &headers),
        Ok(Err(_)) => return not_found(&state, &headers),
        Err(_) => return not_found(&state, &headers),
    };
    let len = match &source {
        FileSource::Disk(_, len) => *len as usize,
        FileSource::Memory(bytes) => bytes.len(),
    };
    let selection = match headers.get(header::RANGE) {
        None => None,
        Some(h) => match h.to_str().ok().and_then(|v| range(v, len)) {
            Some(r) => Some(r),
            None => {
                let mut response = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                    .body(Body::empty())
                    .unwrap();
                attach_file_security_headers(&mut response);
                if let Some(g) = &state.http_guard {
                    attach_origin_cors(g, &headers, &mut response);
                }
                return response;
            }
        },
    };
    let (status, start, end) = match selection {
        Some((start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let body = match source {
        FileSource::Memory(bytes) => {
            note_file_bytes_loaded(bytes.len());
            Body::from(axum::body::Bytes::from(bytes).slice(start..start + count))
        }
        FileSource::Disk(mut file, _) => {
            use std::io::Seek as _;
            // Only moves the file's position: no disk access.
            if (file.seek(std::io::SeekFrom::Start(start as u64))).is_err() {
                return not_found(&state, &headers);
            }
            let path = std::path::Path::new(&item.input_path);
            let file = StreamedFile::new(file, Some(path));
            stream_file(file, count as u64)
        }
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, count)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ACCEPT_RANGES, "bytes");
    if let Ok(value) = HeaderValue::from_str(&format!(
        "inline; filename=\"{}\"",
        safe_file_name(&item.file_name)
    )) {
        builder = builder.header(header::CONTENT_DISPOSITION, value);
    }
    if let Some((start, end)) = selection {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    let mut response = builder
        .body(body)
        .unwrap_or_else(|_| Response::new(Body::empty()));
    attach_file_security_headers(&mut response);
    if let Some(g) = &state.http_guard {
        attach_origin_cors(g, &headers, &mut response);
    }
    response
}
