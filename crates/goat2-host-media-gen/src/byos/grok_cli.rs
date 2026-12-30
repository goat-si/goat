//! Run `GenerateImage` with the provider's scrubbed [GrokCliLaunch] in an isolated sandbox.
//! Deny shell, execution, deletion and delegation. Confine image reads to the workdir or
//! the selected Grok home's sessions directory.

use std::path::Path;
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MediaKind, MediaModelCapability, MediaOperation,
};
use serde_json::Value;

use crate::byos::grok_launch::{
    GrokCliLaunch, GrokMediaKind, base_capability, classify_grok_media_error,
    extract_error_from_result, extract_str_from_result, media_output, rel_posix,
    visit_grok_stream_events,
};
use crate::byos::{ByosCliRunner, find_and_read_generated_image, stage_reference_images};
use crate::error::MediaGenError;
use crate::inputs::{AdmittedMediaInput, sniff_image_mime};
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedImageRequest;

pub const GROK_CLI_PROVIDER: &str = "grok_cli";
pub const GROK_CLI_MODEL_ID: &str = "grok-cli-image";
pub const GROK_CLI_DISPLAY_NAME: &str = "Grok CLI Image";
pub const GROK_CLI_MAX_REFS: u8 = 8;

const GROK_EXEC_TIMEOUT: Duration = Duration::from_secs(165);
const GROK_ASPECT_RATIOS: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16"];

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
    base_capability(
        GROK_CLI_MODEL_ID,
        GROK_CLI_DISPLAY_NAME,
        MediaKind::Image,
        vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured,
        GROK_CLI_MAX_REFS,
        GROK_ASPECT_RATIOS,
    )
}

/// Execute image generation or editing via sandboxed `grok -p` (`GenerateImage` built-in tool).
pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    runner: &dyn ByosCliRunner,
    launch: &GrokCliLaunch,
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

    let spec = launch
        .sandboxed_prompt_command(runner, workdir.path(), prompt, GROK_EXEC_TIMEOUT)
        .await;

    let output = runner.run(spec).await?;
    let parsed = parse_grok_stream(&output.stdout);

    if !output.success() {
        return Err(classify_grok_error(&output.stderr, &output.stdout, &parsed));
    }

    if let Some(reported_path) = parsed.saved_path.as_deref()
        && let Some((bytes, mime)) = launch.read_reported_media(
            workdir.path(),
            reported_path,
            MEDIA_GENERATED_IMAGE_MAX_BYTES,
            sniff_image_mime,
        )
    {
        return Ok(media_output(bytes, mime, None));
    }

    if let Some((bytes, mime)) = find_and_read_generated_image(workdir.path(), &[], started_at)? {
        return Ok(media_output(bytes, mime, None));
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
    let (result_error, saw_json_events) = visit_grok_stream_events(
        stdout,
        |_| {},
        |tc| {
            let Some(func) = tc.get("function").and_then(Value::as_object) else {
                return;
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
                return;
            }
            if let Some(result) = func.get("result").and_then(Value::as_object) {
                if let Some(path) = extract_str_from_result(
                    result,
                    &["path", "file_path", "filePath", "savedPath", "saved_path"],
                ) {
                    parsed.saved_path = Some(path);
                }
                if let Some(err) = extract_error_from_result(result) {
                    parsed.tool_error = Some(err);
                }
            }
        },
    );
    parsed.result_error = result_error;
    parsed.saw_json_events = saw_json_events;
    parsed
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
            .filter_map(|p| rel_posix(workdir, p))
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
    classify_grok_media_error(
        GrokMediaKind::Image,
        stderr,
        stdout,
        parsed.tool_error.as_deref(),
        parsed.result_error.as_deref(),
        parsed.saw_json_events,
    )
}
