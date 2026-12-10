//! HTTP boundary for the media library and its short-lived file capabilities.
use super::*;
use axum::{
    extract::{Path, RawQuery},
    http::{HeaderValue, header},
};
use goat2_contracts::{MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaKind, MediaLibraryUpdateArgs};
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

pub(super) async fn list(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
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
pub(super) async fn file(
    State(state): State<MediaGenHttpState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some((id, variant)) = FileTokens::new(&state.data_dir).resolve(&token) else {
        return not_found(&state, &headers);
    };
    let data = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        let lib = MediaLibrary::new(&data)?;
        let Some(item) = lib.get(&id)? else {
            return Ok(None);
        };
        let (bytes, mime) = match variant {
            FileVariant::Full => (lib.read_item(&item)?, item.mime_type.clone()),
            FileVariant::Thumb => {
                let (b, m) = lib.thumbnail(&item)?;
                (b, m.to_owned())
            }
        };
        Ok::<_, MediaGenError>(Some((item, bytes, mime)))
    })
    .await;
    let (item, bytes, mime) = match result {
        Ok(Ok(Some(v))) => v,
        Ok(Ok(None)) => return not_found(&state, &headers),
        Ok(Err(_)) => return not_found(&state, &headers),
        Err(_) => return not_found(&state, &headers),
    };
    let len = bytes.len();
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
                if let Some(g) = &state.http_guard {
                    attach_origin_cors(g, &headers, &mut response);
                }
                return response;
            }
        },
    };
    let (status, body) = if let Some((start, end)) = selection {
        (StatusCode::PARTIAL_CONTENT, bytes[start..=end].to_vec())
    } else {
        (StatusCode::OK, bytes)
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ACCEPT_RANGES, "bytes");
    if let Ok(value) = HeaderValue::from_str(&format!("inline; filename=\"{}\"", item.file_name)) {
        builder = builder.header(header::CONTENT_DISPOSITION, value);
    }
    if let Some((start, end)) = selection {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    let mut response = builder
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::empty()));
    if let Some(g) = &state.http_guard {
        attach_origin_cors(g, &headers, &mut response);
    }
    response
}
