//! Official `codex` CLI BYOS image adapter.
//!
//! Coexistence invariant: even when local OpenCodex routing is configured in `~/.codex/config.toml`,
//! if `codex login status` reports a logged-in session, this adapter stays enabled and runs `codex`
//! along its configured route untouched.
//!
//! Security boundary:
//! - Runs `codex exec --skip-git-repo-check --ephemeral --json -s read-only -C <tempdir> -- <prompt>`
//!   so Codex's OS-backed read-only sandbox blocks shell writes outside the sandbox.
//! - Parses `thread.started` JSONL events, validates `thread_id` as a safe single segment, and
//!   reads the generated image via `byos::find_and_read_generated_image` (anchored `openat` +
//!   `O_DIRECTORY | O_NOFOLLOW` + `fstat`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MediaCliAuthState, MediaKind, MediaModelCapability, MediaOperation, MediaOutputSize,
    MediaRouteKind,
};
use serde_json::Value;

use crate::byos::{
    ByosCliRunner, CliCommandSpec, find_and_read_generated_image, is_safe_single_segment,
    signed_in_state, stage_reference_images, user_home_dir,
};
use crate::error::MediaGenError;
use crate::imaging;
use crate::inputs::AdmittedMediaInput;
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedImageRequest;

pub const CODEX_CLI_PROVIDER: &str = "codex_cli";
pub const CODEX_CLI_MODEL_ID: &str = "codex-cli-image";
pub const CODEX_CLI_DISPLAY_NAME: &str = "Codex CLI Image";
pub const CODEX_CLI_MAX_REFS: u8 = 4;

const CODEX_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const CODEX_EXEC_TIMEOUT: Duration = Duration::from_secs(180);

/// Target sizes Codex is asked for, one row per aspect ratio: (ratio, width, height).
/// Sides are multiples of 16, so 4:3 / 3:4 and 16:9 / 9:16 are close to the ratio, not exact.
/// The capability rows and the prompt both read this table. The result may miss the target
/// (`output_sizes_approximate`), and the stored width and height always come from the file.
const CODEX_OUTPUT_SIZES: &[(&str, u32, u32)] = &[
    ("1:1", 1024, 1024),
    ("3:2", 1536, 1024),
    ("2:3", 1024, 1536),
    ("4:3", 1360, 1024),
    ("3:4", 1024, 1360),
    ("16:9", 1824, 1024),
    ("9:16", 1024, 1824),
];

/// Target (width, height) in pixels for a Codex aspect ratio, or `None` for an unknown ratio.
pub(crate) fn codex_target_size(ratio: &str) -> Option<(u32, u32)> {
    CODEX_OUTPUT_SIZES
        .iter()
        .find(|(r, _, _)| *r == ratio)
        .map(|(_, w, h)| (*w, *h))
}

/// Static capability record for the `codex` CLI BYOS image model.
pub fn capability(configured: bool) -> MediaModelCapability {
    MediaModelCapability {
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: CODEX_OUTPUT_SIZES
            .iter()
            .map(|(ratio, width, height)| MediaOutputSize {
                aspect_ratio: (*ratio).to_owned(),
                resolution: None,
                width: *width,
                height: *height,
            })
            .collect(),
        output_sizes_approximate: true,
        provider: CODEX_CLI_PROVIDER.to_owned(),
        model_id: CODEX_CLI_MODEL_ID.to_owned(),
        display_name: CODEX_CLI_DISPLAY_NAME.to_owned(),
        kind: MediaKind::Image,
        operations: vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured,
        route_kind: Some(MediaRouteKind::ByosCli),
        route_detail: Some("codex CLI".to_owned()),
        required_secret_name: None,
        max_reference_images: CODEX_CLI_MAX_REFS,
        supports_transparent_background: true,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: CODEX_OUTPUT_SIZES
            .iter()
            .map(|(ratio, _, _)| (*ratio).to_owned())
            .collect(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
    }
}

// Keep the selected executable when generation changes to its isolated working directory.
fn codex_program(runner: &dyn ByosCliRunner) -> Option<String> {
    runner.which("codex")?.into_os_string().into_string().ok()
}

/// Probe whether `codex` is installed and signed in (`codex login status` -> exit 0 + "Logged in").
pub async fn probe(runner: &dyn ByosCliRunner) -> MediaCliAuthState {
    let Some(program) = codex_program(runner) else {
        return MediaCliAuthState::NotInstalled;
    };
    let spec = CliCommandSpec {
        program,
        args: vec!["login".to_owned(), "status".to_owned()],
        cwd: None,
        env_remove: Vec::new(),
        env_remove_prefixes: Vec::new(),
        env_set: BTreeMap::new(),
        timeout: CODEX_PROBE_TIMEOUT,
    };
    let signed_in = match runner.run(spec).await {
        Ok(out) => {
            let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
            out.success() && combined.contains("logged in")
        }
        Err(_) => false,
    };
    signed_in_state(signed_in)
}

/// Resolve `$CODEX_HOME` (default `$HOME/.codex`) for reading generated images.
pub fn resolve_codex_home(override_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = override_home {
        return Some(dir.to_path_buf());
    }
    if let Some(env_home) = std::env::var_os("CODEX_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(env_home));
    }
    user_home_dir().map(|h| h.join(".codex"))
}

/// Execute image generation or editing via official `codex exec` in a read-only sandbox.
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    runner: &dyn ByosCliRunner,
    codex_home_override: Option<&Path>,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if req.mask_path.is_some() {
        return Err(MediaGenError::UnsupportedCapability(
            "Codex CLI image generation does not support mask inpainting.".into(),
        ));
    }
    if matches!(req.output_format.as_str(), "svg" | "gif") {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Codex CLI image generation does not support '{}' output.",
            req.output_format
        )));
    }
    if references.len() > usize::from(CODEX_CLI_MAX_REFS) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Codex CLI accepts at most {CODEX_CLI_MAX_REFS} reference images (got {}).",
            references.len()
        )));
    }

    let program = codex_program(runner)
        .ok_or_else(|| MediaGenError::AuthMissing("Codex CLI executable not found.".into()))?;
    let workdir = tempfile::tempdir().map_err(|e| {
        MediaGenError::Storage(format!("Failed to create isolated Codex CLI workdir: {e}"))
    })?;
    let staged_refs = stage_reference_images(workdir.path(), references)?;
    let started_at = SystemTime::now().checked_sub(Duration::from_secs(2));

    let prompt = build_codex_prompt(req, &staged_refs);
    let spec = CliCommandSpec {
        program,
        args: vec![
            "exec".to_owned(),
            "--skip-git-repo-check".to_owned(),
            "--ephemeral".to_owned(),
            "--json".to_owned(),
            "-s".to_owned(),
            "read-only".to_owned(),
            "-C".to_owned(),
            workdir.path().display().to_string(),
            "--".to_owned(),
            prompt,
        ],
        cwd: Some(workdir.path().to_path_buf()),
        env_remove: Vec::new(),
        env_remove_prefixes: Vec::new(),
        env_set: BTreeMap::new(),
        timeout: CODEX_EXEC_TIMEOUT,
    };

    let output = runner.run(spec).await?;
    let combined_lower = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
    if !output.success() {
        return Err(classify_codex_error(&output.stdout, &output.stderr));
    }

    let thread_id = parse_thread_started_id(&output.stdout);
    let mut found: Option<(Vec<u8>, &'static str)> = None;

    if let Some(tid) = thread_id.as_deref() {
        if !is_safe_single_segment(tid) {
            return Err(MediaGenError::PathDenied(
                "Codex CLI returned an unsafe thread identifier.".into(),
            ));
        }
        if let Some(codex_home) = resolve_codex_home(codex_home_override) {
            let gen_root = codex_home.join("generated_images");
            found = find_and_read_generated_image(&gen_root, &[tid.to_owned()], started_at)?;
        }
    }
    if found.is_none() {
        found = find_and_read_generated_image(workdir.path(), &[], started_at)?;
    }

    let Some((bytes, mime)) = found else {
        if combined_lower.contains("not logged in") || combined_lower.contains("sign in") {
            return Err(MediaGenError::AuthMissing(
                "Codex CLI is not signed in. Run `codex login` to reconnect.".into(),
            ));
        }
        if combined_lower.contains("usage limit")
            || combined_lower.contains("rate limit")
            || combined_lower.contains("quota")
        {
            return Err(MediaGenError::QuotaExceeded(
                "Codex CLI image generation reached its plan usage limit.".into(),
            ));
        }
        return Err(MediaGenError::Provider(
            "Codex CLI finished without producing a raster image.".into(),
        ));
    };

    if req.transparent_background {
        let has_alpha = imaging::verify_alpha(&bytes)?;
        if !has_alpha {
            return Err(MediaGenError::Provider(
                "Codex CLI generated an opaque image when transparentBackground=true was requested."
                    .into(),
            ));
        }
    }

    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: mime.to_owned(),
        revised_prompt: None,
        duration_ms: None,
        has_audio: None,
    })
}

fn build_codex_prompt(req: &ValidatedImageRequest, staged_refs: &[PathBuf]) -> String {
    let mut lines = Vec::new();
    lines.push(
        "Use ONLY the built-in image generation tool to create one raster image. Do not write code, create files with shell commands, or output SVG."
            .to_owned(),
    );
    if req.transparent_background {
        lines.push(
            "Set transparent_background=true (RGBA PNG with transparent background).".to_owned(),
        );
    }
    if let Some(ar) = &req.aspect_ratio {
        lines.push(codex_size_instruction(ar));
    }
    if !staged_refs.is_empty() {
        lines.push("Pass these staged local images in referenced_image_paths:".to_owned());
        for p in staged_refs {
            lines.push(format!("- {}", p.display()));
        }
    }
    lines.push(format!("Image prompt:\n{}", req.prompt));
    lines.join("\n")
}

/// Size instruction for one chosen ratio: orientation first, then the ratio name as given, then
/// the target width and height, then the orientations the image must not have.
fn codex_size_instruction(ratio: &str) -> String {
    let Some((width, height)) = codex_target_size(ratio) else {
        // Validation only admits ratios from the table, so this is a defensive fallback.
        return format!("Make the image with aspect ratio {ratio}.");
    };
    let (orientation, ruled_out) = if width == height {
        ("square", "Do not produce a portrait or landscape image.")
    } else if height > width {
        (
            "tall portrait",
            "It must be taller than it is wide. Do not produce a landscape or square image.",
        )
    } else {
        (
            "wide landscape",
            "It must be wider than it is tall. Do not produce a portrait or square image.",
        )
    };
    format!(
        "Output size: make a {orientation} image with aspect ratio {ratio}, target {width}x{height} pixels (width x height). {ruled_out}"
    )
}

/// Extract `thread_id` from `codex exec --json` JSONL stream (`{"type":"thread.started","thread_id":"..."}`).
pub(crate) fn parse_thread_started_id(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) == Some("thread.started")
            && let Some(id) = val.get("thread_id").and_then(Value::as_str)
            && !id.trim().is_empty()
        {
            return Some(id.trim().to_owned());
        }
    }
    None
}

fn classify_codex_error(stdout: &str, stderr: &str) -> MediaGenError {
    let raw = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let safe = goat2_secret_redaction::redact_text(raw);
    let snippet: String = safe.trim().chars().take(280).collect();
    let lower = safe.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("unauthorized")
        || lower.contains("login required")
        || lower.contains("401")
    {
        return MediaGenError::AuthMissing(format!("Codex CLI authentication failed: {snippet}"));
    }
    if lower.contains("usage limit")
        || lower.contains("rate limit")
        || lower.contains("429")
        || lower.contains("quota")
    {
        return MediaGenError::QuotaExceeded(format!("Codex CLI usage limit exceeded: {snippet}"));
    }
    if lower.contains("content_policy") || lower.contains("safety") || lower.contains("moderation")
    {
        return MediaGenError::SafetyBlocked(format!(
            "Codex CLI declined the prompt under content policy: {snippet}"
        ));
    }
    MediaGenError::Provider(format!("Codex CLI image generation failed: {snippet}"))
}

#[cfg(test)]
#[path = "codex_cli_tests.rs"]
mod tests;
