//! Official `agy` (Antigravity) CLI BYOS image adapter.
//!
//! Security & isolation invariants (empirically verified against `agy` CLI):
//! - Explicitly strips ACP-inherited environment variables (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE`,
//!   `AGY_ACP_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_STORAGE`, `GEMINI_HOME`,
//!   `ANTIGRAVITY_APP_DATA_DIR`, and all `ANTIGRAVITY_*` variables) before spawning `agy`,
//!   preventing standalone CLI OAuth hangs and credential cross-talk.
//! - Runs strictly with `--sandbox --mode accept-edits --disable-slash-commands --effort low
//!   --output-format json --print-timeout 150s -p <prompt>`:
//!   NEVER passes `--dangerously-skip-permissions` and NEVER passes `--mode plan` (which prepends
//!   `/plan` and hijacks image generation into writing `implementation_plan.md`). In
//!   `--sandbox --mode accept-edits`, headless `agy` auto-denies shell (`command` / Bash) tools
//!   and records `denied_actions`, disables slash-command expansion, avoids wasted thinking tokens,
//!   and dispatches the built-in `image-generator` subagent directly.
//! - Fixed non-slash prompt framing prevents slash-command expansion at position 0.
//! - Reads generated images via anchored component-walk `openat` + `O_DIRECTORY | O_NOFOLLOW` +
//!   `fstat` strictly under `<workdir>` or `~/.gemini/antigravity-cli/brain/<conversation_id>/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MediaCliAuthState, MediaKind, MediaModelCapability, MediaOperation, MediaRouteKind,
};
use serde_json::Value;

use crate::byos::{
    ByosCliRunner, CliCommandSpec, contains_http_status_code, find_and_read_generated_image,
    is_safe_single_segment, signed_in_state, stage_reference_images, user_home_dir,
};
use crate::error::MediaGenError;
use crate::inputs::AdmittedMediaInput;
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedImageRequest;

pub const ANTIGRAVITY_CLI_PROVIDER: &str = "antigravity_cli";
pub const ANTIGRAVITY_CLI_MODEL_ID: &str = "antigravity-cli-image";
pub const ANTIGRAVITY_CLI_DISPLAY_NAME: &str = "Nano Banana (Antigravity)";
pub const ANTIGRAVITY_CLI_MAX_REFS: u8 = 3;

const AGY_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const AGY_EXEC_TIMEOUT: Duration = Duration::from_secs(165);
const AGY_PRINT_TIMEOUT_ARG: &str = "150s";
const AGY_MAX_ATTEMPTS: usize = 2;
#[cfg(test)]
const AGY_TRANSIENT_RETRY_DELAY: Duration = Duration::ZERO;
#[cfg(not(test))]
const AGY_TRANSIENT_RETRY_DELAY: Duration = Duration::from_secs(2);
const AGY_ASPECT_RATIOS: &[&str] = &["1:1", "2:3", "3:2", "3:4", "4:3", "9:16", "16:9"];

/// ACP-inherited env vars that MUST be stripped before spawning standalone `agy`.
pub(crate) const AGY_STRIPPED_ENV_VARS: &[&str] = &[
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "AGY_ACP_FORCE_FILE_TOKEN_STORAGE",
    "AGY_ACP_FORCE_FILE_STORAGE",
    "GEMINI_HOME",
    "ANTIGRAVITY_APP_DATA_DIR",
];

pub(crate) const AGY_STRIPPED_ENV_PREFIXES: &[&str] = &["ANTIGRAVITY_"];

/// Static capability record for the `agy` CLI BYOS image model.
pub fn capability(configured: bool) -> MediaModelCapability {
    MediaModelCapability {
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: Vec::new(),
        output_sizes_approximate: false,
        provider: ANTIGRAVITY_CLI_PROVIDER.to_owned(),
        model_id: ANTIGRAVITY_CLI_MODEL_ID.to_owned(),
        display_name: ANTIGRAVITY_CLI_DISPLAY_NAME.to_owned(),
        kind: MediaKind::Image,
        operations: vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured,
        route_kind: Some(MediaRouteKind::ByosCli),
        route_detail: Some("agy CLI".to_owned()),
        required_secret_name: None,
        max_reference_images: ANTIGRAVITY_CLI_MAX_REFS,
        supports_transparent_background: false,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: AGY_ASPECT_RATIOS.iter().map(|s| (*s).to_owned()).collect(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
    }
}

/// Probe whether `agy` is installed and signed in (`agy login --status`, ACP env stripped).
pub async fn probe(runner: &dyn ByosCliRunner) -> MediaCliAuthState {
    if runner.which("agy").is_none() {
        return MediaCliAuthState::NotInstalled;
    }
    let spec = CliCommandSpec {
        program: "agy".to_owned(),
        args: vec!["login".to_owned(), "--status".to_owned()],
        cwd: None,
        env_remove: AGY_STRIPPED_ENV_VARS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_remove_prefixes: AGY_STRIPPED_ENV_PREFIXES
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        env_set: BTreeMap::new(),
        timeout: AGY_PROBE_TIMEOUT,
    };
    let signed_in = match runner.run(spec).await {
        Ok(out) => {
            let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
            out.success() && (combined.contains("signed in") || combined.contains("logged in"))
        }
        Err(_) => false,
    };
    signed_in_state(signed_in)
}

/// Resolve Antigravity CLI's brain directory (`~/.gemini/antigravity-cli/brain`).
pub fn resolve_agy_brain_dir(override_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        return Some(dir.to_path_buf());
    }
    user_home_dir().map(|h| h.join(".gemini").join("antigravity-cli").join("brain"))
}

/// Execute image generation or editing via sandboxed `agy --sandbox --mode accept-edits`.
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    runner: &dyn ByosCliRunner,
    brain_dir_override: Option<&Path>,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if req.transparent_background {
        return Err(MediaGenError::UnsupportedCapability(
            "Antigravity CLI image generation does not support transparentBackground.".into(),
        ));
    }
    if req.mask_path.is_some() {
        return Err(MediaGenError::UnsupportedCapability(
            "Antigravity CLI image generation does not support mask inpainting.".into(),
        ));
    }
    if matches!(req.output_format.as_str(), "svg" | "gif") {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Antigravity CLI image generation does not support '{}' output.",
            req.output_format
        )));
    }
    if references.len() > usize::from(ANTIGRAVITY_CLI_MAX_REFS) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Antigravity CLI accepts at most {ANTIGRAVITY_CLI_MAX_REFS} reference images (got {}).",
            references.len()
        )));
    }

    let workdir = tempfile::tempdir().map_err(|e| {
        MediaGenError::Storage(format!(
            "Failed to create isolated Antigravity CLI workdir: {e}"
        ))
    })?;
    let staged_refs = stage_reference_images(workdir.path(), references)?;
    let started_at = SystemTime::now().checked_sub(Duration::from_secs(2));
    let prompt = build_agy_prompt(req, &staged_refs);

    for attempt in 0..AGY_MAX_ATTEMPTS {
        // Flags MUST precede `-p <prompt>` because `agy -p` consumes the immediately following arg.
        let spec = CliCommandSpec {
            program: "agy".to_owned(),
            args: vec![
                "--sandbox".to_owned(),
                "--mode".to_owned(),
                "accept-edits".to_owned(),
                "--disable-slash-commands".to_owned(),
                "--effort".to_owned(),
                "low".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
                "--print-timeout".to_owned(),
                AGY_PRINT_TIMEOUT_ARG.to_owned(),
                "-p".to_owned(),
                prompt.clone(),
            ],
            cwd: Some(workdir.path().to_path_buf()),
            env_remove: AGY_STRIPPED_ENV_VARS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            env_remove_prefixes: AGY_STRIPPED_ENV_PREFIXES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            env_set: BTreeMap::new(),
            timeout: AGY_EXEC_TIMEOUT,
        };

        let attempt_res =
            run_agy_attempt(runner, spec, workdir.path(), brain_dir_override, started_at).await;
        match attempt_res {
            Ok(media) => return Ok(media),
            Err((err, retryable_capacity))
                if retryable_capacity && attempt + 1 < AGY_MAX_ATTEMPTS =>
            {
                if !AGY_TRANSIENT_RETRY_DELAY.is_zero() {
                    tokio::time::sleep(AGY_TRANSIENT_RETRY_DELAY).await;
                }
                let _ = err;
            }
            Err((err, _)) => return Err(err),
        }
    }

    Err(MediaGenError::Provider(
        "Antigravity CLI image generation failed after retry.".into(),
    ))
}

async fn run_agy_attempt(
    runner: &dyn ByosCliRunner,
    spec: CliCommandSpec,
    workdir: &Path,
    brain_dir_override: Option<&Path>,
    started_at: Option<SystemTime>,
) -> Result<ProviderMediaOutput, (MediaGenError, bool)> {
    let output = runner.run(spec).await.map_err(|e| (e, false))?;
    if let Some((err, retryable)) = parse_agy_structured_error(&output.stderr, &output.stdout) {
        return Err((err, retryable));
    }
    if !output.success() {
        return Err(classify_agy_error(&output.stderr, &output.stdout));
    }

    let parsed_json = parse_last_json_object(&output.stdout);
    let conversation_id = parsed_json
        .as_ref()
        .and_then(|v| v.get("conversation_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut found: Option<(Vec<u8>, &'static str)> = None;
    if let Some(cid) = conversation_id.as_deref() {
        if !is_safe_single_segment(cid) {
            return Err((
                MediaGenError::PathDenied(
                    "Antigravity CLI returned an unsafe conversation identifier.".into(),
                ),
                false,
            ));
        }
        if let Some(brain_dir) = resolve_agy_brain_dir(brain_dir_override) {
            found = find_and_read_generated_image(&brain_dir, &[cid.to_owned()], started_at)
                .map_err(|e| (e, false))?;
        }
    }
    if found.is_none() {
        found = find_and_read_generated_image(workdir, &[], started_at).map_err(|e| (e, false))?;
    }

    let Some((bytes, mime)) = found else {
        if let Some(denied) = parsed_json
            .as_ref()
            .and_then(|v| v.get("denied_actions"))
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
        {
            let actions: Vec<&str> = denied
                .iter()
                .filter_map(|item| item.get("action").and_then(Value::as_str))
                .collect();
            return Err((
                MediaGenError::SafetyBlocked(format!(
                    "Antigravity CLI sandbox denied non-image tool actions ({}).",
                    if actions.is_empty() {
                        "restricted".to_owned()
                    } else {
                        actions.join(", ")
                    }
                )),
                false,
            ));
        }
        if let Some(err_str) = parsed_json
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return Err(classify_agy_error(err_str, ""));
        }
        if let Some(resp_str) = parsed_json
            .as_ref()
            .and_then(|v| v.get("response"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(classified) = classify_agy_response_without_image(resp_str) {
                return Err(classified);
            }
            let safe = goat2_secret_redaction::redact_text(resp_str);
            let snippet: String = safe.chars().take(240).collect();
            return Err((
                MediaGenError::Provider(format!(
                    "Antigravity CLI finished without producing a raster image: {snippet}"
                )),
                false,
            ));
        }
        return Err((
            MediaGenError::Provider(
                "Antigravity CLI finished without producing a raster image.".into(),
            ),
            false,
        ));
    };

    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: mime.to_owned(),
        revised_prompt: None,
        duration_ms: None,
        has_audio: None,
    })
}

fn build_agy_prompt(req: &ValidatedImageRequest, staged_refs: &[PathBuf]) -> String {
    // Fixed non-slash prefix guarantees user input cannot trigger slash-command expansion.
    let mut lines = Vec::new();
    lines.push(
        "Use ONLY the built-in image-generator subagent (generate_image with Prompt, ImageName, AspectRatio, ImagePaths) to create one raster image. Do not run shell commands, read workspace files, or write files directly."
            .to_owned(),
    );
    let ratio = req.aspect_ratio.as_deref().unwrap_or("1:1");
    lines.push(format!("AspectRatio: {ratio}"));
    lines.push("ImageName: generated_media".to_owned());
    if !staged_refs.is_empty() {
        lines.push("ImagePaths:".to_owned());
        for p in staged_refs {
            lines.push(format!("- {}", p.display()));
        }
    }
    lines.push(format!("Prompt:\n{}", req.prompt));
    lines.join("\n")
}

fn parse_last_json_object(stdout: &str) -> Option<Value> {
    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if trimmed.starts_with('{')
            && trimmed.ends_with('}')
            && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        {
            return Some(v);
        }
    }
    serde_json::from_str::<Value>(stdout.trim()).ok()
}

/// Parse structured `AGY_ERROR: {...}` stderr lines into `(MediaGenError, retryable_capacity)`.
pub(crate) fn parse_agy_structured_error(
    stderr: &str,
    stdout: &str,
) -> Option<(MediaGenError, bool)> {
    for text in [stderr, stdout] {
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("AGY_ERROR:") else {
                continue;
            };
            let trimmed = rest.trim();
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                let status = val
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let short = val
                    .get("short_error")
                    .or_else(|| val.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or(trimmed);
                let safe = goat2_secret_redaction::redact_text(short);
                let safe_lower = safe.to_ascii_lowercase();
                if status.contains("RESOURCE_EXHAUSTED")
                    || contains_http_status_code(&safe_lower, "429")
                {
                    return Some((
                        MediaGenError::QuotaExceeded(format!(
                            "Antigravity CLI quota exhausted (429 RESOURCE_EXHAUSTED): {safe}"
                        )),
                        false,
                    ));
                }
                if is_quota_stop_text(&safe_lower) {
                    return Some((
                        MediaGenError::QuotaExceeded(format!(
                            "Antigravity CLI quota exhausted: {safe}"
                        )),
                        false,
                    ));
                }
                if status.contains("UNAVAILABLE") || is_transient_capacity_text(&safe_lower) {
                    return Some((
                        MediaGenError::Provider(format!(
                            "Antigravity CLI image model temporarily unavailable (503 UNAVAILABLE): {safe}"
                        )),
                        true,
                    ));
                }
                if status.contains("DEADLINE_EXCEEDED") {
                    return Some((
                        MediaGenError::Timeout(format!(
                            "Antigravity CLI image generation timed out: {safe}"
                        )),
                        false,
                    ));
                }
                if status.contains("UNAUTHENTICATED") || status.contains("PERMISSION_DENIED") {
                    return Some((
                        MediaGenError::AuthMissing(format!(
                            "Antigravity CLI authentication failed: {safe}"
                        )),
                        false,
                    ));
                }
                return Some((
                    MediaGenError::Provider(format!("Antigravity CLI error: {safe}")),
                    false,
                ));
            }
            return Some(classify_agy_error(trimmed, ""));
        }
    }
    None
}

fn is_transient_capacity_text(lower: &str) -> bool {
    contains_http_status_code(lower, "503")
        || lower.contains("unavailable")
        || lower.contains("no capacity")
        || lower.contains("overloaded")
        || lower.contains("high demand")
}

/// Quota stops that say so in words without an HTTP 429 or `RESOURCE_EXHAUSTED` status (for
/// example "third-party quota reached").
fn is_quota_stop_text(lower: &str) -> bool {
    lower.contains("quota reached")
        || lower.contains("quota exceeded")
        || lower.contains("quota exhausted")
}

fn classify_agy_response_without_image(response: &str) -> Option<(MediaGenError, bool)> {
    let safe = goat2_secret_redaction::redact_text(response);
    let snippet: String = safe.trim().chars().take(280).collect();
    let lower = safe.to_ascii_lowercase();
    if contains_http_status_code(&lower, "429")
        || lower.contains("resource_exhausted")
        || lower.contains("rate limit")
        || is_quota_stop_text(&lower)
    {
        return Some((
            MediaGenError::QuotaExceeded(format!("Antigravity CLI quota exceeded: {snippet}")),
            false,
        ));
    }
    if is_transient_capacity_text(&lower) {
        return Some((
            MediaGenError::Provider(format!(
                "Antigravity CLI image backend unavailable (503): {snippet}"
            )),
            true,
        ));
    }
    if lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("unauthenticated")
    {
        return Some((
            MediaGenError::AuthMissing(format!(
                "Antigravity CLI is not signed in. Run `agy login`: {snippet}"
            )),
            false,
        ));
    }
    if lower.contains("content safety") || lower.contains("safety policy") {
        return Some((
            MediaGenError::SafetyBlocked(format!(
                "Antigravity CLI declined the request: {snippet}"
            )),
            false,
        ));
    }
    None
}

fn classify_agy_error(stderr: &str, stdout: &str) -> (MediaGenError, bool) {
    let raw = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let safe = goat2_secret_redaction::redact_text(raw);
    let snippet: String = safe.trim().chars().take(280).collect();
    let lower = safe.to_ascii_lowercase();
    if contains_http_status_code(&lower, "429")
        || lower.contains("resource_exhausted")
        || lower.contains("quota")
    {
        return (
            MediaGenError::QuotaExceeded(format!("Antigravity CLI quota exceeded: {snippet}")),
            false,
        );
    }
    if is_transient_capacity_text(&lower) {
        return (
            MediaGenError::Provider(format!(
                "Antigravity CLI image backend unavailable (503): {snippet}"
            )),
            true,
        );
    }
    if lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("unauthenticated")
    {
        return (
            MediaGenError::AuthMissing(format!(
                "Antigravity CLI is not signed in. Run `agy login`: {snippet}"
            )),
            false,
        );
    }
    if lower.contains("content safety") || lower.contains("safety") || lower.contains("policy") {
        return (
            MediaGenError::SafetyBlocked(format!(
                "Antigravity CLI declined the request: {snippet}"
            )),
            false,
        );
    }
    (
        MediaGenError::Provider(format!(
            "Antigravity CLI image generation failed: {snippet}"
        )),
        false,
    )
}

#[cfg(test)]
mod quota_classification_tests {
    use super::*;

    fn code(result: Option<(MediaGenError, bool)>) -> Option<(&'static str, bool)> {
        result.map(|(err, retryable)| (err.code(), retryable))
    }

    #[test]
    fn structured_quota_reached_without_429_or_resource_exhausted_is_quota_exceeded() {
        let stderr = r#"AGY_ERROR: {"short_error":"third-party quota reached","status":"FAILED_PRECONDITION"}"#;
        let (err, retryable) = parse_agy_structured_error(stderr, "").expect("structured error");
        assert_eq!(err.code(), "quota_exceeded", "{err}");
        assert!(!retryable);
        assert!(
            !err.to_string().contains("429"),
            "a quota stop without a 429 must not claim one: {err}"
        );
    }

    #[test]
    fn response_text_quota_reached_is_quota_exceeded() {
        assert_eq!(
            code(classify_agy_response_without_image(
                "Image generation stopped: third-party quota reached."
            )),
            Some(("quota_exceeded", false))
        );
    }

    #[test]
    fn unrelated_structured_and_response_errors_keep_their_class() {
        let internal =
            r#"AGY_ERROR: {"short_error":"internal error in GenerateImage","status":"INTERNAL"}"#;
        assert_eq!(
            code(parse_agy_structured_error(internal, "")),
            Some(("provider_error", false))
        );
        let reached_end =
            r#"AGY_ERROR: {"short_error":"stream reached end of input","status":"INTERNAL"}"#;
        assert_eq!(
            code(parse_agy_structured_error(reached_end, "")),
            Some(("provider_error", false))
        );
        assert_eq!(
            code(classify_agy_response_without_image(
                "Here is a description of a quota dashboard."
            )),
            None
        );
    }
}
