//! Official `grok` (xAI / Grok Build) CLI BYOS image adapter.
//!
//! Security & isolation invariants (empirically verified against `grok 2.0.15`):
//! - Auth probe runs strictly `grok whoami` (bounded 2s timeout, never reads `~/.grok/auth.json`,
//!   `~/.progrok/auth.json`, or Keychain tokens, and never logs account emails or PII).
//! - Scrubs `OCX_*`, `OPENCODEX_*`, and proxy base-URL override environment variables before
//!   spawning so shell proxy vars cannot hijack execution, while passing `-m auto` so native
//!   Grok Build `GenerateImage` stays reachable even when `~/.grok/config.toml` has custom models.
//! - Enforces OS-backed `--sandbox enabled` plus `--disable-web-search --no-subagents --no-memory
//!   --no-plan --max-turns 4 --deny "Shell(*)" --disallowed-tools "Shell,Execute,Delete,Task"`
//!   inside an isolated `tempfile::TempDir` (`--cwd <workdir>`), with `stdin(Stdio::null())`,
//!   `kill_on_drop(true)`, and hard timeout.
//! - Reads generated images strictly under `<workdir>` via anchored `openat`/`O_NOFOLLOW`/`fstat`
//!   (`read_confined_file_under_root` / `find_and_read_generated_image`), bounded by
//!   `MEDIA_GENERATED_IMAGE_MAX_BYTES` and verified with `sniff_image_mime`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaKind, MediaModelCapability, MediaOperation,
    MediaRouteKind,
};
use serde_json::Value;

use crate::byos::{
    ByosCliRunner, CliCommandSpec, contains_http_status_code, find_and_read_generated_image,
    stage_reference_images,
};
use crate::error::MediaGenError;
use crate::inputs::{AdmittedMediaInput, read_confined_file_under_root, sniff_image_mime};
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedImageRequest;

pub const GROK_CLI_PROVIDER: &str = "grok_cli";
pub const GROK_CLI_MODEL_ID: &str = "grok-cli-image";
pub const GROK_CLI_DISPLAY_NAME: &str = "Grok CLI Image";
pub const GROK_CLI_MAX_REFS: u8 = 8;

const GROK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const GROK_EXEC_TIMEOUT: Duration = Duration::from_secs(165);
const GROK_ASPECT_RATIOS: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16"];
const GROK_DISALLOWED_TOOLS: &str = "Shell,Execute,Delete,Task";

/// Proxy override env vars scrubbed before spawning `grok` (matches `grok_slots` env hygiene).
pub(crate) const GROK_STRIPPED_ENV_VARS: &[&str] = &[
    "GROK_CLI_CHAT_PROXY_BASE_URL",
    "GROK_MODELS_BASE_URL",
    "GROK_XAI_API_BASE_URL",
    "CURSOR_API_BASE_URL",
];

pub(crate) const GROK_STRIPPED_ENV_PREFIXES: &[&str] = &["OCX_", "OPENCODEX_"];

/// Static capability record for the `grok` CLI BYOS image model.
pub fn capability(configured: bool) -> MediaModelCapability {
    MediaModelCapability {
        provider: GROK_CLI_PROVIDER.to_owned(),
        model_id: GROK_CLI_MODEL_ID.to_owned(),
        display_name: GROK_CLI_DISPLAY_NAME.to_owned(),
        kind: MediaKind::Image,
        operations: vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured,
        route_kind: Some(MediaRouteKind::ByosCli),
        route_detail: Some("grok CLI".to_owned()),
        required_secret_name: None,
        max_reference_images: GROK_CLI_MAX_REFS,
        supports_transparent_background: false,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: GROK_ASPECT_RATIOS.iter().map(|s| (*s).to_owned()).collect(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
    }
}

/// Probe whether `grok` is installed and signed in (`grok whoami`).
/// Never logs stdout/stderr so account email/PII is never exposed.
pub async fn probe(runner: &dyn ByosCliRunner) -> bool {
    if runner.which("grok").is_none() {
        return false;
    }
    let spec = CliCommandSpec {
        program: "grok".to_owned(),
        args: vec!["whoami".to_owned()],
        cwd: None,
        env_remove: GROK_STRIPPED_ENV_VARS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_remove_prefixes: GROK_STRIPPED_ENV_PREFIXES
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_set: BTreeMap::new(),
        timeout: GROK_PROBE_TIMEOUT,
    };
    match runner.run(spec).await {
        Ok(out) => {
            if !out.success() {
                return false;
            }
            let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
            combined.contains("logged in") || combined.contains("signed in")
        }
        Err(_) => false,
    }
}

/// Execute image generation or editing via sandboxed `grok -p` (`GenerateImage` built-in tool).
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    runner: &dyn ByosCliRunner,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if req.transparent_background {
        return Err(MediaGenError::UnsupportedCapability(
            "Grok CLI image generation does not support transparentBackground.".into(),
        ));
    }
    if req.mask_path.is_some() {
        return Err(MediaGenError::UnsupportedCapability(
            "Grok CLI image generation does not support mask inpainting.".into(),
        ));
    }
    if matches!(req.output_format.as_str(), "svg" | "gif") {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Grok CLI image generation does not support '{}' output.",
            req.output_format
        )));
    }
    if references.len() > usize::from(GROK_CLI_MAX_REFS) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Grok CLI accepts at most {GROK_CLI_MAX_REFS} reference images (got {}).",
            references.len()
        )));
    }

    let workdir = tempfile::tempdir().map_err(|e| {
        MediaGenError::Storage(format!("Failed to create isolated Grok CLI workdir: {e}"))
    })?;
    let staged_refs = stage_reference_images(workdir.path(), references)?;
    let started_at = SystemTime::now().checked_sub(Duration::from_secs(2));
    let prompt = build_grok_prompt(workdir.path(), req, &staged_refs);

    let spec = CliCommandSpec {
        program: "grok".to_owned(),
        args: vec![
            "--cwd".to_owned(),
            workdir.path().display().to_string(),
            "-m".to_owned(),
            "auto".to_owned(),
            "--sandbox".to_owned(),
            "enabled".to_owned(),
            "--permission-mode".to_owned(),
            "acceptEdits".to_owned(),
            "--disable-web-search".to_owned(),
            "--no-subagents".to_owned(),
            "--no-memory".to_owned(),
            "--no-plan".to_owned(),
            "--max-turns".to_owned(),
            "4".to_owned(),
            "--deny".to_owned(),
            "Shell(*)".to_owned(),
            "--disallowed-tools".to_owned(),
            GROK_DISALLOWED_TOOLS.to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "-p".to_owned(),
            prompt,
        ],
        cwd: Some(workdir.path().to_path_buf()),
        env_remove: GROK_STRIPPED_ENV_VARS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_remove_prefixes: GROK_STRIPPED_ENV_PREFIXES
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_set: BTreeMap::new(),
        timeout: GROK_EXEC_TIMEOUT,
    };

    let output = runner.run(spec).await?;
    let parsed = parse_grok_stream(&output.stdout);

    if !output.success() {
        return Err(classify_grok_error(&output.stderr, &output.stdout, &parsed));
    }

    // Prefer the exact file reported by `GenerateImage` when confined under `workdir`.
    if let Some(reported_path) = parsed.saved_path.as_deref()
        && let Some((bytes, mime)) =
            read_reported_image_under_workdir(workdir.path(), reported_path)
    {
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms: None,
            has_audio: None,
        });
    }

    // Fallback: scan isolated `workdir` strictly with anchored `O_NOFOLLOW` + `fstat`.
    if let Some((bytes, mime)) = find_and_read_generated_image(workdir.path(), &[], started_at)? {
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms: None,
            has_audio: None,
        });
    }

    Err(classify_grok_error(&output.stderr, &output.stdout, &parsed))
}

#[derive(Default)]
struct ParsedGrokStream {
    saved_path: Option<String>,
    tool_error: Option<String>,
    result_error: Option<String>,
    saw_json_events: bool,
}

fn parse_grok_stream(stdout: &str) -> ParsedGrokStream {
    let mut parsed = ParsedGrokStream::default();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        parsed.saw_json_events = true;
        match val.get("type").and_then(Value::as_str) {
            Some("error") => {
                if let Some(msg) = val
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("message").and_then(Value::as_str))
                    })
                    .or_else(|| val.get("message").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    parsed.result_error = Some(msg.to_owned());
                }
                continue;
            }
            Some("result") => {
                if val.get("is_error").and_then(Value::as_bool) == Some(true)
                    && let Some(msg) = val
                        .get("result")
                        .or_else(|| val.get("error"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    parsed.result_error = Some(msg.to_owned());
                }
                continue;
            }
            Some("tool_call") => {}
            _ => continue,
        }
        let Some(func) = val
            .get("tool_call")
            .and_then(|tc| tc.get("function"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let name = func
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "image_gen" | "generate_image" | "generate_image_tool_call" | "generateimage"
        ) {
            continue;
        }
        if let Some(result) = func.get("result").and_then(Value::as_object) {
            if let Some(path) = extract_path_from_result(result) {
                parsed.saved_path = Some(path);
            }
            if let Some(err) = extract_error_from_result(result) {
                parsed.tool_error = Some(err);
            }
        }
    }
    parsed
}

fn extract_path_from_result(result: &serde_json::Map<String, Value>) -> Option<String> {
    const KEYS: &[&str] = &["path", "file_path", "filePath", "savedPath", "saved_path"];
    for key in KEYS {
        if let Some(s) = result.get(*key).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_owned());
        }
    }
    for container in ["success", "output", "result"] {
        if let Some(obj) = result.get(container).and_then(Value::as_object) {
            for key in KEYS {
                if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::trim)
                    && !s.is_empty()
                {
                    return Some(s.to_owned());
                }
            }
        }
    }
    None
}

fn extract_error_from_result(result: &serde_json::Map<String, Value>) -> Option<String> {
    let err = result.get("error")?;
    if let Some(s) = err.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_owned());
    }
    if let Some(arr) = err.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(text) = item
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parts.push(text.to_owned());
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    None
}

fn is_safe_output_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 255
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.bytes().any(|b| b == 0 || b < 0x20)
}

fn read_reported_image_under_workdir(
    workdir: &Path,
    reported_path: &str,
) -> Option<(Vec<u8>, &'static str)> {
    let candidate = Path::new(reported_path);
    let rel = if candidate.is_absolute() {
        let canon_root = std::fs::canonicalize(workdir).ok()?;
        candidate
            .strip_prefix(workdir)
            .or_else(|_| candidate.strip_prefix(&canon_root))
            .ok()?
    } else {
        candidate
    };
    let mut segments = Vec::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(seg) => {
                let s = seg.to_str()?;
                if !is_safe_output_segment(s) {
                    return None;
                }
                segments.push(s.to_owned());
            }
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    if segments.is_empty() {
        return None;
    }
    let bytes =
        read_confined_file_under_root(workdir, &segments, MEDIA_GENERATED_IMAGE_MAX_BYTES).ok()?;
    let mime = sniff_image_mime(&bytes)?;
    Some((bytes, mime))
}

fn build_grok_prompt(
    workdir: &Path,
    req: &ValidatedImageRequest,
    staged_refs: &[std::path::PathBuf],
) -> String {
    let ext = match req.output_format.as_str() {
        "webp" => "webp",
        "jpeg" | "jpg" => "jpg",
        _ => "png",
    };
    let fmt_upper = ext.to_ascii_uppercase();
    let mut parts = Vec::new();
    if req.is_edit {
        parts.push(format!(
            "Use the built-in GenerateImage tool once to edit the provided reference image(s) and save the output {fmt_upper} into the current working directory. Do not run shell commands or ask questions."
        ));
    } else {
        parts.push(format!(
            "Use the built-in GenerateImage tool once to create one image and save the output {fmt_upper} into the current working directory. Do not run shell commands or ask questions."
        ));
    }
    if let Some(ar) = req.aspect_ratio.as_deref() {
        parts.push(format!("Aspect ratio: {ar}."));
    }
    if !staged_refs.is_empty() {
        let rels: Vec<String> = staged_refs
            .iter()
            .filter_map(|p| p.strip_prefix(workdir).ok())
            .map(|rel| {
                rel.components()
                    .filter_map(|c| c.as_os_str().to_str())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .filter(|s| !s.is_empty())
            .collect();
        if !rels.is_empty() {
            parts.push(format!(
                "Pass these workspace-relative reference image paths in reference_image_paths: {}.",
                rels.join(", ")
            ));
        }
    }
    parts.push(format!("Filename: output.{ext}."));
    parts.push(format!("Image description: {}", req.prompt));
    parts.join("\n")
}

fn classify_grok_error(stderr: &str, stdout: &str, parsed: &ParsedGrokStream) -> MediaGenError {
    // Only inspect structured error channels (`tool_error`, `result_error`, `stderr`, or plain
    // non-JSON `stdout`). Scanning raw `stream-json` `stdout` causes false positives on `429`
    // inside millisecond timestamps / UUIDs / token counts and on words echoed from the user's prompt.
    let plain_stdout = if parsed.saw_json_events { "" } else { stdout };
    let combined = format!(
        "{}\n{}\n{}\n{}",
        parsed.tool_error.as_deref().unwrap_or_default(),
        parsed.result_error.as_deref().unwrap_or_default(),
        stderr,
        plain_stdout
    );
    let lower = combined.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("unauthorized")
        || lower.contains("login required")
        || lower.contains("authentication")
        || lower.contains("unauthenticated")
    {
        return MediaGenError::AuthMissing(
            "Grok CLI is not signed in. Run `grok login` and try again.".into(),
        );
    }
    if contains_http_status_code(&lower, "429")
        || lower.contains("too many requests")
        || lower.contains("out of usage")
        || lower.contains("usage limit")
        || lower.contains("increase your limit")
        || lower.contains("quota")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("resource_exhausted")
    {
        return MediaGenError::QuotaExceeded(
            "Grok CLI quota or usage limit was exceeded. Check `grok usage`, try again later, or choose another provider."
                .into(),
        );
    }
    if lower.contains("safety") || lower.contains("moderation") || lower.contains("content_policy")
    {
        return MediaGenError::SafetyBlocked(
            "Grok CLI declined the image request under content policy.".into(),
        );
    }
    if let Some(err) = parsed
        .tool_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe = goat2_secret_redaction::redact_text(err);
        let snippet: String = safe.chars().take(200).collect();
        return MediaGenError::Provider(format!(
            "Grok CLI upstream GenerateImage tool returned an error ({snippet}). Check `grok usage` / subscription availability or try another provider."
        ));
    }
    if let Some(err) = parsed
        .result_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe = goat2_secret_redaction::redact_text(err);
        let snippet: String = safe.chars().take(240).collect();
        return MediaGenError::Provider(format!("Grok CLI image generation failed: {snippet}"));
    }
    let raw = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !plain_stdout.trim().is_empty() {
        plain_stdout.trim()
    } else {
        "Grok CLI completed without producing a generated image file."
    };
    let safe = goat2_secret_redaction::redact_text(raw);
    let snippet: String = safe.chars().take(240).collect();
    MediaGenError::Provider(format!("Grok CLI image generation failed: {snippet}"))
}
