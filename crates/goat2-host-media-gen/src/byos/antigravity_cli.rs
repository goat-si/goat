//! Official `agy` (Antigravity) CLI BYOS image adapter.
//!
//! Security & isolation invariants (empirically verified against `agy` CLI):
//! - Explicitly strips ACP-inherited environment variables (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE`,
//!   `AGY_ACP_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_STORAGE`, `GEMINI_HOME`,
//!   `ANTIGRAVITY_APP_DATA_DIR`, and all `ANTIGRAVITY_*` variables) before spawning `agy`,
//!   preventing standalone CLI OAuth hangs and credential cross-talk.
//! - Runs strictly with `--sandbox --mode plan --output-format json --print-timeout 150s -p <prompt>`:
//!   NEVER passes `--dangerously-skip-permissions` and NEVER passes `--disable-slash-commands`
//!   (which disables `--mode plan`). In `--mode plan`, `agy` auto-denies shell (`command`) and
//!   filesystem (`read_file`/`write_file`/`edit_file`) tools in headless mode and records
//!   `denied_actions`, while permitting the built-in `image-generator` subagent.
//! - Fixed non-slash prompt framing prevents slash-command expansion at position 0.
//! - Reads generated images via anchored component-walk `openat` + `O_DIRECTORY | O_NOFOLLOW` +
//!   `fstat` strictly under `<workdir>` or `~/.gemini/antigravity-cli/brain/<conversation_id>/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_contracts::{MediaKind, MediaModelCapability, MediaOperation, MediaRouteKind};
use serde_json::Value;

use crate::byos::{
    ByosCliRunner, CliCommandSpec, find_and_read_generated_image, is_safe_single_segment,
    stage_reference_images, user_home_dir,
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
pub async fn probe(runner: &dyn ByosCliRunner) -> bool {
    if runner.which("agy").is_none() {
        return false;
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
    match runner.run(spec).await {
        Ok(out) => {
            if !out.success() {
                return false;
            }
            let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
            combined.contains("signed in") || combined.contains("logged in")
        }
        Err(_) => false,
    }
}

/// Resolve Antigravity CLI's brain directory (`~/.gemini/antigravity-cli/brain`).
pub fn resolve_agy_brain_dir(override_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        return Some(dir.to_path_buf());
    }
    user_home_dir().map(|h| h.join(".gemini").join("antigravity-cli").join("brain"))
}

/// Execute image generation or editing via sandboxed `agy --sandbox --mode plan`.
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
    // Flags MUST precede `-p <prompt>` because `agy -p` consumes the immediately following arg.
    let spec = CliCommandSpec {
        program: "agy".to_owned(),
        args: vec![
            "--sandbox".to_owned(),
            "--mode".to_owned(),
            "plan".to_owned(),
            "--output-format".to_owned(),
            "json".to_owned(),
            "--print-timeout".to_owned(),
            AGY_PRINT_TIMEOUT_ARG.to_owned(),
            "-p".to_owned(),
            prompt,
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

    let output = runner.run(spec).await?;
    if let Some(err) = parse_agy_structured_error(&output.stderr, &output.stdout) {
        return Err(err);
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
            return Err(MediaGenError::PathDenied(
                "Antigravity CLI returned an unsafe conversation identifier.".into(),
            ));
        }
        if let Some(brain_dir) = resolve_agy_brain_dir(brain_dir_override) {
            found = find_and_read_generated_image(&brain_dir, &[cid.to_owned()], started_at)?;
        }
    }
    if found.is_none() {
        found = find_and_read_generated_image(workdir.path(), &[], started_at)?;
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
            return Err(MediaGenError::SafetyBlocked(format!(
                "Antigravity CLI sandbox denied non-image tool actions ({}).",
                if actions.is_empty() {
                    "restricted".to_owned()
                } else {
                    actions.join(", ")
                }
            )));
        }
        if let Some(err_str) = parsed_json
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return Err(classify_agy_error(err_str, ""));
        }
        return Err(MediaGenError::Provider(
            "Antigravity CLI finished without producing a raster image.".into(),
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

/// Parse structured `AGY_ERROR: {...}` stderr lines into actionable [MediaGenError]s.
pub(crate) fn parse_agy_structured_error(stderr: &str, stdout: &str) -> Option<MediaGenError> {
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
                if status.contains("RESOURCE_EXHAUSTED") || safe.contains("429") {
                    return Some(MediaGenError::QuotaExceeded(format!(
                        "Antigravity CLI quota exhausted (429 RESOURCE_EXHAUSTED): {safe}"
                    )));
                }
                if status.contains("UNAVAILABLE") || safe.contains("503") {
                    return Some(MediaGenError::Provider(format!(
                        "Antigravity CLI image model temporarily unavailable (503 UNAVAILABLE): {safe}"
                    )));
                }
                if status.contains("DEADLINE_EXCEEDED") {
                    return Some(MediaGenError::Timeout(format!(
                        "Antigravity CLI image generation timed out: {safe}"
                    )));
                }
                if status.contains("UNAUTHENTICATED") || status.contains("PERMISSION_DENIED") {
                    return Some(MediaGenError::AuthMissing(format!(
                        "Antigravity CLI authentication failed: {safe}"
                    )));
                }
                return Some(MediaGenError::Provider(format!(
                    "Antigravity CLI error: {safe}"
                )));
            }
            return Some(classify_agy_error(trimmed, ""));
        }
    }
    None
}

fn classify_agy_error(stderr: &str, stdout: &str) -> MediaGenError {
    let raw = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let safe = goat2_secret_redaction::redact_text(raw);
    let snippet: String = safe.trim().chars().take(280).collect();
    let lower = safe.to_ascii_lowercase();
    if lower.contains("429") || lower.contains("resource_exhausted") || lower.contains("quota") {
        return MediaGenError::QuotaExceeded(format!("Antigravity CLI quota exceeded: {snippet}"));
    }
    if lower.contains("503") || lower.contains("unavailable") || lower.contains("no capacity") {
        return MediaGenError::Provider(format!(
            "Antigravity CLI image backend unavailable (503): {snippet}"
        ));
    }
    if lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("unauthenticated")
    {
        return MediaGenError::AuthMissing(format!(
            "Antigravity CLI is not signed in. Run `agy login`: {snippet}"
        ));
    }
    if lower.contains("content safety") || lower.contains("safety") || lower.contains("policy") {
        return MediaGenError::SafetyBlocked(format!(
            "Antigravity CLI declined the request: {snippet}"
        ));
    }
    MediaGenError::Provider(format!(
        "Antigravity CLI image generation failed: {snippet}"
    ))
}
