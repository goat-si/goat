//! Lean read-only loopback adapter for a verified local OpenCodex router (`opencodex`).
//!
//! Security boundary (zero secret extraction, connected-socket peer binding):
//! - Reads ONLY `hostname`, `port`, and `pid` from `$OPENCODEX_HOME/runtime-port.json` (fallback
//!   `~/.opencodex/runtime-port.json`; optional `ocx.pid`) via anchored `openat` + `O_NOFOLLOW` +
//!   `fstat` verifying regular file, current-UID ownership, and non-world-writable permissions.
//!   NEVER reads `attestationSecret`, `auth.json`, or any token/OAuth file.
//! - Connects a dedicated loopback `TcpStream` to the exact IPv4 (`127.0.0.1`) or IPv6 (`::1`)
//!   `SocketAddr`, then verifies via [LoopbackPeerVerifier] that `pid` (owned by current UID) owns
//!   that EXACT established TCP 4-tuple `(server_peer -> client_local)` BEFORE writing a single
//!   HTTP byte over that same stream. A listener swap, port reuse, or address-family mismatch
//!   fails closed before any prompt or reference image leaves the process.
//! - Image generate (`POST /v1/images/generations`) & image edit (`POST /v1/images/edits` with
//!   JSON `images: [{ image_url: "data:..." }]`) only; video is unsupported (OpenCodex returns 404).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaKind, MediaModelCapability, MediaOperation,
    MediaRouteKind,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::byos::user_home_dir;
use crate::error::MediaGenError;
use crate::inputs::{AdmittedMediaInput, open_confined_file_under_root, sniff_image_mime};
use crate::providers::{
    IMAGE_JSON_MAX_BYTES, METADATA_JSON_MAX_BYTES, ProviderMediaOutput, classify_http_error,
    data_url,
};
use crate::validate::ValidatedImageRequest;

pub const OPENCODEX_PROVIDER: &str = "opencodex";
const OPENCODEX_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const OPENCODEX_IMAGE_TIMEOUT: Duration = Duration::from_secs(180);
const RUNTIME_PORT_MAX_BYTES: usize = 64 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const OPENCODEX_ASPECT_RATIOS: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"];

/// Verified live OpenCodex loopback router snapshot bound to an exact loopback `SocketAddr` + PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodexLiveInfo {
    pub addr: SocketAddr,
    pub base_url: String,
    pub port: u16,
    pub pid: u32,
    pub image_models: Vec<String>,
}

/// Dependency-injection seam verifying that `pid` owns the exact established loopback TCP socket
/// whose local address is `server_peer` and remote address is `client_local`.
#[async_trait]
pub trait LoopbackPeerVerifier: Send + Sync {
    async fn verify_connected_peer(
        &self,
        pid: u32,
        client_local: SocketAddr,
        server_peer: SocketAddr,
    ) -> bool;
}

/// Production kernel-backed connected-socket loopback peer verifier.
#[derive(Debug, Default)]
pub struct SystemLoopbackPeerVerifier;

#[async_trait]
impl LoopbackPeerVerifier for SystemLoopbackPeerVerifier {
    async fn verify_connected_peer(
        &self,
        pid: u32,
        client_local: SocketAddr,
        server_peer: SocketAddr,
    ) -> bool {
        if pid == 0
            || client_local.port() == 0
            || server_peer.port() == 0
            || !client_local.ip().is_loopback()
            || !server_peer.ip().is_loopback()
            || client_local.is_ipv4() != server_peer.is_ipv4()
        {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            verify_linux_connected_peer(pid, client_local, server_peer)
        }
        #[cfg(target_os = "macos")]
        {
            verify_macos_connected_peer(pid, client_local, server_peer).await
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (pid, client_local, server_peer);
            false
        }
    }
}

#[derive(Debug, Deserialize)]
struct RuntimePortFile {
    hostname: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    pid: Option<u32>,
}

/// Parse a strictly loopback `SocketAddr` from `hostname` + `port` with deterministic family.
pub fn normalize_loopback_addr(hostname: &str, port: u16) -> Option<SocketAddr> {
    if port == 0 {
        return None;
    }
    match hostname.trim().to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" => Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)),
        "::1" | "[::1]" => Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)),
        _ => None,
    }
}

/// Format a strictly loopback HTTP base URL from `SocketAddr`.
pub fn format_loopback_base_url(addr: SocketAddr) -> Option<String> {
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return None;
    }
    Some(match addr {
        SocketAddr::V4(v4) => format!("http://{v4}"),
        SocketAddr::V6(v6) => format!("http://[{}]:{}", v6.ip(), v6.port()),
    })
}

/// Resolve `$OPENCODEX_HOME` (default `$HOME/.opencodex`).
pub fn resolve_opencodex_home(override_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = override_home {
        return Some(dir.to_path_buf());
    }
    if let Some(env_home) = std::env::var_os("OPENCODEX_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(env_home));
    }
    user_home_dir().map(|h| h.join(".opencodex"))
}

/// Read an owner-verified non-world-writable regular file inside `opencodex_home`.
fn read_owner_verified_file(home: &Path, filename: &str) -> Option<String> {
    let (mut file, meta) =
        open_confined_file_under_root(home, &[filename.to_owned()], RUNTIME_PORT_MAX_BYTES).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: geteuid() is a read-only syscall with no preconditions.
        let my_uid = unsafe { libc::geteuid() };
        if meta.uid() != my_uid || (meta.mode() & 0o002) != 0 {
            return None;
        }
    }
    let _ = meta;
    use std::io::Read as _;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Retry connected-peer kernel verification briefly (0 bytes sent) in case server `accept()` lags a few ms.
async fn verify_connected_peer_with_retry(
    verifier: &dyn LoopbackPeerVerifier,
    pid: u32,
    client_local: SocketAddr,
    server_peer: SocketAddr,
) -> bool {
    for delay_ms in [0u64, 15, 40] {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        if verifier
            .verify_connected_peer(pid, client_local, server_peer)
            .await
        {
            return true;
        }
    }
    false
}

struct LoopbackHttpReq<'a> {
    method: &'a str,
    path: &'a str,
    body: Option<&'a [u8]>,
    timeout: Duration,
    max_response_bytes: usize,
}

/// Send one HTTP/1.1 request over a freshly connected loopback `TcpStream` ONLY AFTER verifying
/// that `pid` owns the exact established 4-tuple `(server_peer -> client_local)`.
async fn verified_loopback_http(
    addr: SocketAddr,
    pid: u32,
    verifier: &dyn LoopbackPeerVerifier,
    req: LoopbackHttpReq<'_>,
) -> Result<(reqwest::StatusCode, String), MediaGenError> {
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err(MediaGenError::SsrfBlocked(
            "Refused non-loopback OpenCodex endpoint.".into(),
        ));
    }
    tokio::time::timeout(req.timeout, async {
        let mut stream = TcpStream::connect(addr).await.map_err(|e| {
            MediaGenError::Provider(format!("Failed to connect to local OpenCodex router: {e}"))
        })?;
        let client_local = stream.local_addr().map_err(|e| {
            MediaGenError::Provider(format!("Could not inspect local loopback socket: {e}"))
        })?;
        let server_peer = stream.peer_addr().map_err(|e| {
            MediaGenError::Provider(format!("Could not inspect peer loopback socket: {e}"))
        })?;
        if server_peer != addr || client_local.is_ipv4() != server_peer.is_ipv4() {
            return Err(MediaGenError::SsrfBlocked(
                "OpenCodex peer address did not match expected loopback family.".into(),
            ));
        }
        if !verify_connected_peer_with_retry(verifier, pid, client_local, server_peer).await {
            return Err(MediaGenError::Provider(
                "Local OpenCodex router is no longer verified on its connected loopback socket."
                    .into(),
            ));
        }

        let host_header = match addr {
            SocketAddr::V4(v4) => v4.to_string(),
            SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
        };
        let mut req_buf = Vec::with_capacity(256 + req.body.map_or(0, <[u8]>::len));
        req_buf.extend_from_slice(
            format!(
                "{} {} HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: close\r\n",
                req.method, req.path
            )
            .as_bytes(),
        );
        if let Some(payload) = req.body {
            req_buf.extend_from_slice(
                format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                    payload.len()
                )
                .as_bytes(),
            );
            req_buf.extend_from_slice(payload);
        } else {
            req_buf.extend_from_slice(b"\r\n");
        }
        stream.write_all(&req_buf).await.map_err(|e| {
            MediaGenError::Provider(format!("Failed writing OpenCodex loopback request: {e}"))
        })?;
        stream.flush().await.map_err(|e| {
            MediaGenError::Provider(format!("Failed flushing OpenCodex loopback request: {e}"))
        })?;
        read_http1_response(&mut stream, req.max_response_bytes).await
    })
    .await
    .map_err(|_| MediaGenError::Timeout("Local OpenCodex loopback request timed out.".into()))?
}

async fn read_http1_response(
    stream: &mut TcpStream,
    max_body_bytes: usize,
) -> Result<(reqwest::StatusCode, String), MediaGenError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err(MediaGenError::Provider(
                "OpenCodex loopback response headers exceeded limit.".into(),
            ));
        }
        let n = stream.read(&mut chunk).await.map_err(|e| {
            MediaGenError::Provider(format!("Failed reading OpenCodex response: {e}"))
        })?;
        if n == 0 {
            return Err(MediaGenError::Provider(
                "OpenCodex closed connection before completing HTTP headers.".into(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| {
        MediaGenError::Provider("OpenCodex returned non-UTF-8 HTTP headers.".into())
    })?;
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .and_then(|c| reqwest::StatusCode::from_u16(c).ok())
        .ok_or_else(|| {
            MediaGenError::Provider("OpenCodex returned malformed HTTP status line.".into())
        })?;

    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let val = val.trim();
            if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            } else if key == "content-length" {
                content_length = val.parse::<usize>().ok();
            }
        }
    }

    let mut rest = buf.split_off(header_end + 4);
    let body_bytes = if is_chunked {
        read_chunked_body(stream, rest, max_body_bytes).await?
    } else if let Some(len) = content_length {
        if len > max_body_bytes {
            return Err(MediaGenError::Provider(
                "OpenCodex response exceeded size limit.".into(),
            ));
        }
        while rest.len() < len {
            let n = stream.read(&mut chunk).await.map_err(|e| {
                MediaGenError::Provider(format!("Failed reading OpenCodex body: {e}"))
            })?;
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&chunk[..n]);
        }
        rest.truncate(len);
        rest
    } else {
        if rest.len() > max_body_bytes {
            return Err(MediaGenError::Provider(
                "OpenCodex response exceeded size limit.".into(),
            ));
        }
        loop {
            let n = stream.read(&mut chunk).await.map_err(|e| {
                MediaGenError::Provider(format!("Failed reading OpenCodex body: {e}"))
            })?;
            if n == 0 {
                break;
            }
            if rest.len() + n > max_body_bytes {
                return Err(MediaGenError::Provider(
                    "OpenCodex response exceeded size limit.".into(),
                ));
            }
            rest.extend_from_slice(&chunk[..n]);
        }
        rest
    };

    Ok((
        status_code,
        String::from_utf8_lossy(&body_bytes).into_owned(),
    ))
}

async fn read_chunked_body(
    stream: &mut TcpStream,
    mut raw: Vec<u8>,
    max_body_bytes: usize,
) -> Result<Vec<u8>, MediaGenError> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut cursor = 0usize;
    loop {
        let crlf = loop {
            if let Some(rel) = raw[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            let n = stream.read(&mut tmp).await.map_err(|e| {
                MediaGenError::Provider(format!("Failed reading chunked OpenCodex body: {e}"))
            })?;
            if n == 0 {
                return Err(MediaGenError::Provider(
                    "Unexpected EOF reading chunked OpenCodex response.".into(),
                ));
            }
            raw.extend_from_slice(&tmp[..n]);
            if raw.len() > max_body_bytes + MAX_HTTP_HEADER_BYTES {
                return Err(MediaGenError::Provider(
                    "OpenCodex chunked response exceeded size limit.".into(),
                ));
            }
        };
        let size_line = std::str::from_utf8(&raw[cursor..crlf])
            .ok()
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            .ok_or_else(|| {
                MediaGenError::Provider("Invalid chunk size in OpenCodex response.".into())
            })?;
        let chunk_len = usize::from_str_radix(size_line, 16).map_err(|_| {
            MediaGenError::Provider("Invalid hex chunk size in OpenCodex response.".into())
        })?;
        cursor = crlf + 2;
        if chunk_len == 0 {
            break;
        }
        if out.len().saturating_add(chunk_len) > max_body_bytes {
            return Err(MediaGenError::Provider(
                "OpenCodex response exceeded size limit.".into(),
            ));
        }
        let needed_end = cursor + chunk_len + 2;
        while raw.len() < needed_end {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| MediaGenError::Provider(format!("Failed reading chunk data: {e}")))?;
            if n == 0 {
                return Err(MediaGenError::Provider(
                    "Unexpected EOF in chunked OpenCodex response.".into(),
                ));
            }
            raw.extend_from_slice(&tmp[..n]);
        }
        out.extend_from_slice(&raw[cursor..cursor + chunk_len]);
        cursor = needed_end;
    }
    Ok(out)
}

/// Discover and verify a live local OpenCodex router and its image-capable models.
pub async fn discover_loopback(
    opencodex_home_override: Option<&Path>,
    peer_verifier: &dyn LoopbackPeerVerifier,
) -> Option<OpenCodexLiveInfo> {
    let home = resolve_opencodex_home(opencodex_home_override)?;
    let raw = read_owner_verified_file(&home, "runtime-port.json")?;
    let parsed: RuntimePortFile = serde_json::from_str(&raw).ok()?;
    let port = parsed.port.filter(|&p| p > 0)?;
    let raw_host = parsed
        .hostname
        .as_deref()
        .or(parsed.host.as_deref())
        .unwrap_or("127.0.0.1");
    let addr = normalize_loopback_addr(raw_host, port)?;
    let base_url = format_loopback_base_url(addr)?;
    let pid = parsed.pid.or_else(|| {
        read_owner_verified_file(&home, "ocx.pid").and_then(|s| s.trim().parse::<u32>().ok())
    })?;

    // 1. Connected-socket verified GET /healthz (JSON object required).
    let (health_status, health_body) = verified_loopback_http(
        addr,
        pid,
        peer_verifier,
        LoopbackHttpReq {
            method: "GET",
            path: "/healthz",
            body: None,
            timeout: OPENCODEX_PROBE_TIMEOUT,
            max_response_bytes: METADATA_JSON_MAX_BYTES,
        },
    )
    .await
    .ok()?;
    if !health_status.is_success() {
        return None;
    }
    let health_json: Value = serde_json::from_str(&health_body).ok()?;
    if !health_json.is_object() {
        return None;
    }

    // 2. Connected-socket verified GET /v1/models (JSON list required).
    let (models_status, models_body) = verified_loopback_http(
        addr,
        pid,
        peer_verifier,
        LoopbackHttpReq {
            method: "GET",
            path: "/v1/models",
            body: None,
            timeout: OPENCODEX_PROBE_TIMEOUT,
            max_response_bytes: METADATA_JSON_MAX_BYTES,
        },
    )
    .await
    .ok()?;
    if !models_status.is_success() {
        return None;
    }
    let models_json: Value = serde_json::from_str(&models_body).ok()?;
    if models_json.get("object").and_then(Value::as_str) != Some("list") {
        return None;
    }
    let data = models_json.get("data").and_then(Value::as_array)?;
    let mut image_models = Vec::new();
    for entry in data {
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if is_image_capable_model(id, entry) && !image_models.iter().any(|m| m == id) {
            image_models.push(id.to_owned());
        }
    }
    if image_models.is_empty() {
        return None;
    }
    Some(OpenCodexLiveInfo {
        addr,
        base_url,
        port,
        pid,
        image_models,
    })
}

/// Convert a discovered OpenCodex image model into a wire [MediaModelCapability].
pub fn to_capability(model_id: &str, addr: SocketAddr) -> MediaModelCapability {
    let lower = model_id.to_ascii_lowercase();
    let supports_transparent = lower.contains("gpt-image") || lower.contains("nano-banana");
    MediaModelCapability {
        provider: OPENCODEX_PROVIDER.to_owned(),
        model_id: model_id.to_owned(),
        display_name: format_display_name(model_id),
        kind: MediaKind::Image,
        operations: vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured: true,
        route_kind: Some(MediaRouteKind::OpenCodex),
        route_detail: Some(addr.to_string()),
        required_secret_name: None,
        max_reference_images: 4,
        supports_transparent_background: supports_transparent,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: OPENCODEX_ASPECT_RATIOS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
    }
}

fn map_aspect_ratio_to_size(aspect_ratio: &str) -> Option<&'static str> {
    match aspect_ratio {
        "1:1" => Some("1024x1024"),
        "3:2" | "4:3" | "16:9" => Some("1536x1024"),
        "2:3" | "3:4" | "9:16" => Some("1024x1536"),
        _ => None,
    }
}

fn apply_dimensions(body: &mut Value, req: &ValidatedImageRequest) {
    if let Some(aspect_ratio) = &req.aspect_ratio {
        body["aspect_ratio"] = json!(aspect_ratio);
    }
    if let Some(size) = &req.resolution {
        body["size"] = json!(size);
    } else if let Some(mapped) = req
        .aspect_ratio
        .as_deref()
        .and_then(map_aspect_ratio_to_size)
    {
        body["size"] = json!(mapped);
    }
}

/// Execute image generate or edit against a connected-socket verified loopback OpenCodex router.
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    info: &OpenCodexLiveInfo,
    peer_verifier: &dyn LoopbackPeerVerifier,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let (path, body) = if req.is_edit || !references.is_empty() {
        let images: Vec<Value> = references
            .iter()
            .map(|img| json!({ "image_url": data_url(img.mime_type, &img.bytes) }))
            .collect();
        let mut body = json!({
            "model": req.model_id,
            "prompt": req.prompt,
            "images": images,
            "n": 1,
            "output_format": req.output_format,
        });
        if req.transparent_background {
            body["background"] = json!("transparent");
        }
        apply_dimensions(&mut body, req);
        ("/v1/images/edits", body)
    } else {
        let mut body = json!({
            "model": req.model_id,
            "prompt": req.prompt,
            "n": 1,
            "output_format": req.output_format,
        });
        if req.transparent_background {
            body["background"] = json!("transparent");
        }
        apply_dimensions(&mut body, req);
        ("/v1/images/generations", body)
    };
    let payload = serde_json::to_vec(&body)
        .map_err(|e| MediaGenError::InvalidRequest(format!("Failed encoding request: {e}")))?;

    let (status, text) = verified_loopback_http(
        info.addr,
        info.pid,
        peer_verifier,
        LoopbackHttpReq {
            method: "POST",
            path,
            body: Some(&payload),
            timeout: OPENCODEX_IMAGE_TIMEOUT,
            max_response_bytes: IMAGE_JSON_MAX_BYTES,
        },
    )
    .await
    .map_err(|e| match e {
        MediaGenError::Provider(msg) => {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&msg))
        }
        other => other,
    })?;

    if !status.is_success() {
        return Err(classify_http_error("OpenCodex", status, &text));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid OpenCodex JSON response: {e}")))?;
    let entry = parsed
        .get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| {
            MediaGenError::Provider("OpenCodex response contained no image data.".into())
        })?;
    let revised_prompt = entry
        .get("revised_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let b64 = entry
        .get("b64_json")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            MediaGenError::Provider("OpenCodex response did not include b64_json.".into())
        })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| MediaGenError::Provider("OpenCodex returned invalid base64 image.".into()))?;
    if bytes.len() > MEDIA_GENERATED_IMAGE_MAX_BYTES {
        return Err(MediaGenError::Provider(
            "OpenCodex image exceeded maximum allowed size.".into(),
        ));
    }
    let mime = sniff_image_mime(&bytes)
        .ok_or_else(|| MediaGenError::Provider("OpenCodex returned non-image bytes.".into()))?;
    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: mime.to_owned(),
        revised_prompt,
        duration_ms: None,
        has_audio: None,
    })
}

fn is_image_capable_model(id: &str, entry: &Value) -> bool {
    let lower = id.to_ascii_lowercase();
    if lower.contains("video") || lower.contains("sora") || lower.contains("veo") {
        return false;
    }
    if entry
        .pointer("/capabilities/image")
        .and_then(Value::as_bool)
        == Some(true)
        || entry.get("type").and_then(Value::as_str) == Some("image")
    {
        return true;
    }
    lower.contains("gpt-image")
        || lower.contains("dall-e")
        || lower.contains("imagen")
        || lower.contains("imagine-image")
        || lower.contains("nano-banana")
        || lower.contains("-image")
}

fn format_display_name(model_id: &str) -> String {
    model_id.rsplit('/').next().unwrap_or(model_id).to_owned()
}

#[cfg(target_os = "macos")]
async fn verify_macos_connected_peer(
    pid: u32,
    client_local: SocketAddr,
    server_peer: SocketAddr,
) -> bool {
    use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, ProcessTree, spawn_locked};
    use std::process::Stdio;
    // SAFETY: geteuid() is a read-only syscall with no preconditions.
    let my_uid = unsafe { libc::geteuid() };
    let mut cmd = tokio::process::Command::new("/usr/sbin/lsof");
    cmd.args([
        "-nP",
        "-a",
        "-p",
        &pid.to_string(),
        &format!("-iTCP:{}", server_peer.port()),
        "-sTCP:ESTABLISHED",
        "-F",
        "pun",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true)
    .no_console_window();
    let Ok((child, tree)) = ProcessTree::spawn(&mut cmd, |c| spawn_locked(|| c.spawn())) else {
        return false;
    };
    let Ok(Ok(out)) =
        tokio::time::timeout(Duration::from_millis(800), tree.wait_with_output(child)).await
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let expected_pid = format!("p{pid}");
    let expected_uid = format!("u{my_uid}");
    let exact_tuple = format!("{server_peer}->{client_local}");
    let mapped_v4_tuple = match (server_peer, client_local) {
        (SocketAddr::V4(s), SocketAddr::V4(c)) => Some(format!(
            "[::ffff:{}]:{}->[::ffff:{}]:{}",
            s.ip(),
            s.port(),
            c.ip(),
            c.port()
        )),
        _ => None,
    };

    let mut saw_pid = false;
    let mut saw_uid = false;
    let mut saw_tuple = false;
    for line in text.lines() {
        if line == expected_pid {
            saw_pid = true;
        } else if line == expected_uid {
            saw_uid = true;
        } else if let Some(addr_pair) = line.strip_prefix('n')
            && (addr_pair == exact_tuple || mapped_v4_tuple.as_deref() == Some(addr_pair))
        {
            saw_tuple = true;
        }
    }
    saw_pid && saw_uid && saw_tuple
}

#[cfg(target_os = "linux")]
fn verify_linux_connected_peer(
    pid: u32,
    client_local: SocketAddr,
    server_peer: SocketAddr,
) -> bool {
    use std::collections::HashSet;
    use std::os::unix::fs::MetadataExt as _;

    // SAFETY: geteuid() is a read-only syscall with no preconditions.
    let my_uid = unsafe { libc::geteuid() };
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    let Ok(proc_meta) = std::fs::metadata(&proc_dir) else {
        return false;
    };
    if proc_meta.uid() != my_uid {
        return false;
    }

    let (tables, expected_pairs): (&[&str], Vec<(String, String)>) =
        match (server_peer, client_local) {
            (SocketAddr::V4(s), SocketAddr::V4(c)) => {
                let sp = format!("{:04X}", s.port());
                let cp = format!("{:04X}", c.port());
                (
                    &["/proc/net/tcp", "/proc/net/tcp6"],
                    vec![
                        (format!("0100007F:{sp}"), format!("0100007F:{cp}")),
                        (
                            format!("0000000000000000FFFF00000100007F:{sp}"),
                            format!("0000000000000000FFFF00000100007F:{cp}"),
                        ),
                    ],
                )
            }
            (SocketAddr::V6(s), SocketAddr::V6(c)) => {
                let sp = format!("{:04X}", s.port());
                let cp = format!("{:04X}", c.port());
                (
                    &["/proc/net/tcp6"],
                    vec![(
                        format!("00000000000000000000000001000000:{sp}"),
                        format!("00000000000000000000000001000000:{cp}"),
                    )],
                )
            }
            _ => return false,
        };

    let mut matched_inodes = HashSet::new();
    for table in tables {
        let Ok(content) = std::fs::read_to_string(table) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            // Column 1 = local_address (server_peer), Column 2 = rem_address (client_local),
            // Column 3 = state ("01" = TCP_ESTABLISHED), Column 7 = uid, Column 9 = inode.
            if cols[3] != "01" || cols[7].parse::<u32>().ok() != Some(my_uid) {
                continue;
            }
            if expected_pairs.iter().any(|(exp_l, exp_r)| {
                cols[1].eq_ignore_ascii_case(exp_l) && cols[2].eq_ignore_ascii_case(exp_r)
            }) {
                matched_inodes.insert(cols[9].to_owned());
            }
        }
    }
    if matched_inodes.is_empty() {
        return false;
    }

    let Ok(fds) = std::fs::read_dir(proc_dir.join("fd")) else {
        return false;
    };
    for fd in fds.flatten() {
        if let Ok(target) = std::fs::read_link(fd.path())
            && let Some(s) = target.to_str()
            && let Some(inode) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']'))
            && matched_inodes.contains(inode)
        {
            return true;
        }
    }
    false
}
