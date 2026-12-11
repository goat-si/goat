//! Lean read-only loopback adapter for a verified local OpenCodex router (`opencodex`).
//!
//! Security boundary (zero secret extraction, fail-closed peer identity):
//! - Reads ONLY `hostname`, `port`, and `pid` from `$OPENCODEX_HOME/runtime-port.json` (fallback
//!   `~/.opencodex/runtime-port.json`; optional `ocx.pid` for `pid`) using anchored `openat` +
//!   `O_NOFOLLOW` + `fstat` verifying regular file, current-UID ownership, and non-world-writable
//!   permissions. NEVER reads `attestationSecret`, `auth.json`, or any token/OAuth file.
//! - Verifies kernel socket-to-PID ownership via [LoopbackPeerVerifier] before sending any HTTP
//!   request: on Linux via `/proc/net/tcp{,6}` + `/proc/<pid>/fd`, on macOS via `/usr/sbin/lsof`
//!   (`-F pun` pid/uid/addr only), and fail-closed on unsupported platforms.
//! - Strict loopback-only HTTP URL (`127.0.0.1` / `localhost` / `::1`, non-zero port) using a
//!   `Policy::none()` + `.no_proxy()` client; verifies JSON `/healthz` and JSON `/v1/models`
//!   (`object == "list"`).
//! - Image generate (`POST /v1/images/generations`) & image edit (`POST /v1/images/edits` with
//!   JSON `images: [{ image_url: "data:..." }]`) only; video is unsupported (OpenCodex returns 404).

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

use crate::byos::user_home_dir;
use crate::error::MediaGenError;
use crate::inputs::{AdmittedMediaInput, open_confined_file_under_root, sniff_image_mime};
use crate::providers::{
    IMAGE_JSON_MAX_BYTES, METADATA_JSON_MAX_BYTES, ProviderMediaOutput, classify_http_error,
    data_url, read_body_limited,
};
use crate::validate::ValidatedImageRequest;

pub const OPENCODEX_PROVIDER: &str = "opencodex";
const OPENCODEX_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const OPENCODEX_IMAGE_TIMEOUT: Duration = Duration::from_secs(180);
const RUNTIME_PORT_MAX_BYTES: usize = 64 * 1024;
const OPENCODEX_ASPECT_RATIOS: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"];

/// Verified live OpenCodex loopback router snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodexLiveInfo {
    pub base_url: String,
    pub port: u16,
    pub pid: u32,
    pub image_models: Vec<String>,
}

/// Dependency-injection seam verifying that `pid` owns the loopback TCP listening socket on `port`.
#[async_trait]
pub trait LoopbackPeerVerifier: Send + Sync {
    async fn verify_pid_owns_loopback_port(&self, pid: u32, port: u16) -> bool;
}

/// Production kernel-backed loopback peer verifier.
#[derive(Debug, Default)]
pub struct SystemLoopbackPeerVerifier;

#[async_trait]
impl LoopbackPeerVerifier for SystemLoopbackPeerVerifier {
    async fn verify_pid_owns_loopback_port(&self, pid: u32, port: u16) -> bool {
        if pid == 0 || port == 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            verify_linux_pid_owns_loopback_port(pid, port)
        }
        #[cfg(target_os = "macos")]
        {
            verify_macos_pid_owns_loopback_port(pid, port).await
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (pid, port);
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

/// Build an HTTP client strictly for loopback endpoints (no redirects, no system/env proxies).
fn loopback_http_client(timeout: Duration) -> Result<reqwest::Client, MediaGenError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|e| MediaGenError::Storage(format!("Failed to build loopback HTTP client: {e}")))
}

/// Validate and normalize a strictly loopback HTTP base URL from `hostname` + `port`.
pub fn normalize_loopback_base_url(hostname: &str, port: u16) -> Option<String> {
    if port == 0 {
        return None;
    }
    match hostname.trim().to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" => Some(format!("http://127.0.0.1:{port}")),
        "::1" | "[::1]" => Some(format!("http://[::1]:{port}")),
        _ => None,
    }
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
        if meta.uid() != my_uid {
            return None;
        }
        if (meta.mode() & 0o002) != 0 {
            return None;
        }
    }
    let _ = meta;
    use std::io::Read as _;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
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
    let base_url = normalize_loopback_base_url(raw_host, port)?;

    let pid = parsed.pid.or_else(|| {
        read_owner_verified_file(&home, "ocx.pid").and_then(|s| s.trim().parse::<u32>().ok())
    })?;
    if !peer_verifier.verify_pid_owns_loopback_port(pid, port).await {
        return None;
    }

    let client = loopback_http_client(OPENCODEX_PROBE_TIMEOUT).ok()?;
    // 1. Verify /healthz returns HTTP 200 with a JSON object (rejects arbitrary HTML/text servers).
    let health_resp = client
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .ok()?;
    if !health_resp.status().is_success() {
        return None;
    }
    let health_body = read_body_limited(health_resp, METADATA_JSON_MAX_BYTES)
        .await
        .ok()?;
    let health_json: Value = serde_json::from_str(&health_body).ok()?;
    if !health_json.is_object() {
        return None;
    }

    // 2. Verify /v1/models returns HTTP 200 JSON list and extract image-capable models.
    let models_resp = client
        .get(format!("{base_url}/v1/models"))
        .send()
        .await
        .ok()?;
    if !models_resp.status().is_success() {
        return None;
    }
    let models_body = read_body_limited(models_resp, METADATA_JSON_MAX_BYTES)
        .await
        .ok()?;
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
        base_url,
        port,
        pid,
        image_models,
    })
}

/// Convert a discovered OpenCodex image model into a wire [MediaModelCapability].
pub fn to_capability(model_id: &str, port: u16) -> MediaModelCapability {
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
        route_detail: Some(format!("127.0.0.1:{port}")),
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

/// Execute image generate or edit against a verified loopback OpenCodex router.
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    info: &OpenCodexLiveInfo,
    peer_verifier: &dyn LoopbackPeerVerifier,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if !peer_verifier
        .verify_pid_owns_loopback_port(info.pid, info.port)
        .await
    {
        return Err(MediaGenError::Provider(
            "Local OpenCodex router is no longer verified on its loopback port.".into(),
        ));
    }
    let parsed_url = url::Url::parse(&info.base_url)
        .map_err(|_| MediaGenError::SsrfBlocked("Invalid OpenCodex loopback URL.".into()))?;
    let host_str = parsed_url.host_str().unwrap_or("");
    let port = parsed_url.port().unwrap_or(0);
    let base = normalize_loopback_base_url(host_str, port).ok_or_else(|| {
        MediaGenError::SsrfBlocked("Refused non-loopback OpenCodex endpoint.".into())
    })?;

    let client = loopback_http_client(OPENCODEX_IMAGE_TIMEOUT)?;
    let resp = if req.is_edit || !references.is_empty() {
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
        if let Some(size) = &req.resolution {
            body["size"] = json!(size);
        }
        client
            .post(format!("{base}/v1/images/edits"))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "OpenCodex image edit request failed: {e}"
                )))
            })?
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
        if let Some(size) = &req.resolution {
            body["size"] = json!(size);
        }
        client
            .post(format!("{base}/v1/images/generations"))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "OpenCodex image generation request failed: {e}"
                )))
            })?
    };

    let status = resp.status();
    let text = read_body_limited(
        resp,
        if status.is_success() {
            IMAGE_JSON_MAX_BYTES
        } else {
            METADATA_JSON_MAX_BYTES
        },
    )
    .await?;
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
async fn verify_macos_pid_owns_loopback_port(pid: u32, port: u16) -> bool {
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
        &format!("-iTCP:{port}"),
        "-sTCP:LISTEN",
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
    let mut saw_pid = false;
    let mut saw_uid = false;
    let mut saw_addr = false;
    for line in text.lines() {
        if line == expected_pid {
            saw_pid = true;
        } else if line == expected_uid {
            saw_uid = true;
        } else if let Some(addr) = line.strip_prefix('n') {
            let suffix = format!(":{port}");
            if addr.ends_with(&suffix)
                && (addr.starts_with("127.0.0.1:")
                    || addr.starts_with("[::1]:")
                    || addr.starts_with("*:"))
            {
                saw_addr = true;
            }
        }
    }
    saw_pid && saw_uid && saw_addr
}

#[cfg(target_os = "linux")]
fn verify_linux_pid_owns_loopback_port(pid: u32, port: u16) -> bool {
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

    let mut listening_inodes = HashSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(content) = std::fs::read_to_string(table) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            // Column 3 = state ("0A" = TCP_LISTEN), Column 7 = uid, Column 9 = inode.
            if cols[3] != "0A" || cols[7].parse::<u32>().ok() != Some(my_uid) {
                continue;
            }
            let Some((hex_ip, hex_port)) = cols[1].split_once(':') else {
                continue;
            };
            if u16::from_str_radix(hex_port, 16).ok() != Some(port) {
                continue;
            }
            let is_loopback = matches!(
                hex_ip,
                "0100007F"
                    | "00000000"
                    | "00000000000000000000000001000000"
                    | "00000000000000000000000000000000"
            );
            if is_loopback {
                listening_inodes.insert(cols[9].to_owned());
            }
        }
    }
    if listening_inodes.is_empty() {
        return false;
    }

    let Ok(fds) = std::fs::read_dir(proc_dir.join("fd")) else {
        return false;
    };
    for fd in fds.flatten() {
        if let Ok(target) = std::fs::read_link(fd.path())
            && let Some(s) = target.to_str()
            && let Some(inode) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']'))
            && listening_inodes.contains(inode)
        {
            return true;
        }
    }
    false
}
