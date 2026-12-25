//! Official `grok` (xAI / Grok Build) CLI BYOS video adapter (`GenerateVideo` / `video_gen` /
//! `image_to_video` / `reference_to_video`).
//!
//! Security & isolation invariants (empirically verified against `grok 2.0.15`):
//! - Shares Media Studio's Grok sign-in probe (`grok_launch::probe`, `grok models`) and runs with
//!   the program, `GROK_HOME` and environment [GrokCliLaunch] resolves from GOAT's Grok slot.
//! - Scrubs `OCX_*`, `OPENCODEX_*`, and proxy base-URL override environment variables before
//!   spawning and discovers the CLI model via `grok models` (never hardcoding `-m auto`, which
//!   `grok 1.0.116+` rejects).
//! - Enforces OS-backed `--sandbox enabled` plus `--disable-web-search --no-subagents --no-memory
//!   --no-plan --max-turns 4 --deny "Shell(*)" --disallowed-tools "Shell,Execute,Delete,Task"`
//!   inside an isolated `tempfile::TempDir` (`--cwd <workdir>`), with `stdin(Stdio::null())`,
//!   `kill_on_drop(true)`, and hard timeout.
//! - Reads generated videos strictly under `<workdir>` or non-symlink `<grok_home>/sessions` via
//!   anchored `openat`/`O_NOFOLLOW`/`fstat` (`read_confined_file_under_root` /
//!   `find_and_read_generated_video`), bounded by `MEDIA_GENERATED_VIDEO_MAX_BYTES` and verified
//!   with `sniff_video_mime`.
//! - If `GenerateVideo` returns a signed remote video URL without saving locally, downloads it via
//!   `download_media_url` with `DownloadPolicy::strict()` (SSRF + DNS-pinning + zero credential
//!   headers + `MEDIA_GENERATED_VIDEO_MAX_BYTES` cap) and verifies `sniff_video_mime`.
//! - Classifies errors strictly from structured error channels (never raw `stream-json` timestamps,
//!   UUIDs, or echoed user prompts) using token-bounded `contains_http_status_code`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaKind, MediaModelCapability, MediaOperation,
    MediaRouteKind,
};
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::byos::grok_cli::GROK_CLI_PROVIDER;
use crate::byos::grok_launch::{self, GrokCliLaunch};
use crate::byos::{
    ByosCliRunner, contains_http_status_code, find_and_read_generated_video,
    is_safe_single_segment, stage_named_image, stage_reference_images,
};
use crate::capabilities::{MediaKindSpec, ModelProfile};
use crate::download::{DownloadPolicy, download_media_url};
use crate::error::MediaGenError;
use crate::inputs::{AdmittedMediaInput, read_confined_file_under_root, sniff_video_mime};
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedVideoRequest;

pub const GROK_CLI_VIDEO_MODEL_ID: &str = "grok-cli-video";
pub const GROK_CLI_VIDEO_DISPLAY_NAME: &str = "Grok CLI Video";
pub const GROK_CLI_VIDEO_MAX_REFS: u8 = 14;
pub const GROK_CLI_VIDEO_MAX_KEYFRAMES: u8 = 4;
pub const GROK_CLI_VIDEO_DEFAULT_DURATION: u32 = 6;

const GROK_VIDEO_EXEC_TIMEOUT: Duration = Duration::from_secs(420);
const GROK_VIDEO_DISALLOWED_TOOLS: &str = "Shell,Execute,Delete,Task";
const GROK_VIDEO_ASPECT_RATIOS: &[&str] = &["16:9", "9:16", "1:1", "4:3", "3:4", "3:2", "2:3"];
const GROK_VIDEO_RESOLUTIONS: &[&str] = &["480p", "720p", "1080p"];
const GROK_VIDEO_DURATIONS: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Static profile matching `grok 2.0.15` `GenerateVideo` tool schema for offline & live validation.
/// Intentionally excluded from `MODEL_PROFILES` (BYOK-only) and merged via `byos::probe`.
pub static GROK_CLI_VIDEO_PROFILE: ModelProfile = ModelProfile {
    provider: GROK_CLI_PROVIDER,
    model_id: GROK_CLI_VIDEO_MODEL_ID,
    display_name: GROK_CLI_VIDEO_DISPLAY_NAME,
    kind: MediaKindSpec::Video,
    supports_edit: false,
    supports_extend: false,
    required_secret: "",
    max_reference_images: GROK_CLI_VIDEO_MAX_REFS,
    supports_transparent_background: false,
    supports_mask: false,
    needs_local_mask_composite: false,
    supports_svg: false,
    supports_first_frame: true,
    supports_last_frame: true,
    max_keyframes: GROK_CLI_VIDEO_MAX_KEYFRAMES,
    keyframe_grid_thirds: true,
    supports_audio: false,
    aspect_ratios: GROK_VIDEO_ASPECT_RATIOS,
    resolutions: GROK_VIDEO_RESOLUTIONS,
    durations_seconds: GROK_VIDEO_DURATIONS,
    max_two_frame_duration_seconds: None,
    r2v_max_resolution: Some("720p"),
    qualities: &[],
    output_formats: &[],
    output_sizes: &[],
};

/// Wire capability record for the `grok` CLI BYOS video model.
pub fn capability(configured: bool) -> MediaModelCapability {
    MediaModelCapability {
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: Vec::new(),
        output_sizes_approximate: false,
        provider: GROK_CLI_PROVIDER.to_owned(),
        model_id: GROK_CLI_VIDEO_MODEL_ID.to_owned(),
        display_name: GROK_CLI_VIDEO_DISPLAY_NAME.to_owned(),
        kind: MediaKind::Video,
        operations: vec![MediaOperation::GenerateVideo],
        configured,
        route_kind: Some(MediaRouteKind::ByosCli),
        route_detail: Some("grok CLI".to_owned()),
        required_secret_name: None,
        max_reference_images: GROK_CLI_VIDEO_MAX_REFS,
        supports_transparent_background: false,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: GROK_CLI_VIDEO_MAX_KEYFRAMES,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: GROK_VIDEO_ASPECT_RATIOS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        resolutions: GROK_VIDEO_RESOLUTIONS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        durations_seconds: GROK_VIDEO_DURATIONS.to_vec(),
        r2v_max_resolution: Some("720p".to_owned()),
    }
}

/// Execute video generation (text-to-video, image-to-video, first+last frame, keyframes, or
/// reference-to-video) via sandboxed `grok -p` (`GenerateVideo` built-in tool).
#[allow(clippy::too_many_arguments)] // reason: the video inputs, runner, launch and download policy
pub async fn run_video(
    req: &ValidatedVideoRequest,
    first_frame: Option<&AdmittedMediaInput>,
    last_frame: Option<&AdmittedMediaInput>,
    keyframes: &[(f64, AdmittedMediaInput)],
    references: &[AdmittedMediaInput],
    runner: &dyn ByosCliRunner,
    launch: &GrokCliLaunch,
    download_policy: DownloadPolicy,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if req.source_video_path.is_some() {
        return Err(MediaGenError::UnsupportedCapability(
            "Grok CLI video generation does not support sourceVideoPath editing or extension."
                .into(),
        ));
    }
    if references.len() > usize::from(GROK_CLI_VIDEO_MAX_REFS) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Grok CLI video accepts at most {GROK_CLI_VIDEO_MAX_REFS} reference images (got {}).",
            references.len()
        )));
    }
    if keyframes.len() > usize::from(GROK_CLI_VIDEO_MAX_KEYFRAMES) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Grok CLI video accepts at most {GROK_CLI_VIDEO_MAX_KEYFRAMES} keyframes (got {}).",
            keyframes.len()
        )));
    }
    if req
        .resolution
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("1080p"))
        && (last_frame.is_some() || !keyframes.is_empty() || !references.is_empty())
    {
        return Err(MediaGenError::ParamConflict(
            "Grok CLI video caps resolution at 720p when lastFramePath, keyframes, or referenceImages are used."
                .into(),
        ));
    }

    let workdir = tempfile::tempdir().map_err(|e| {
        MediaGenError::Storage(format!(
            "Failed to create isolated Grok CLI video workdir: {e}"
        ))
    })?;
    let staged_first = match first_frame {
        Some(img) => Some(stage_named_image(workdir.path(), "first_frame", img)?),
        None => None,
    };
    let staged_last = match last_frame {
        Some(img) => Some(stage_named_image(workdir.path(), "last_frame", img)?),
        None => None,
    };
    let mut staged_keyframes = Vec::with_capacity(keyframes.len());
    for (idx, (ts, img)) in keyframes.iter().enumerate() {
        let path = stage_named_image(workdir.path(), &format!("keyframe_{idx}"), img)?;
        staged_keyframes.push((*ts, path));
    }
    let staged_refs = stage_reference_images(workdir.path(), references)?;

    let started_at = SystemTime::now().checked_sub(Duration::from_secs(2));
    let prompt = build_grok_video_prompt(
        workdir.path(),
        req,
        staged_first.as_deref(),
        staged_last.as_deref(),
        &staged_keyframes,
        &staged_refs,
    );

    let resolved_model = grok_launch::resolve_model(runner, launch).await;
    let mut args = vec!["--cwd".to_owned(), workdir.path().display().to_string()];
    if let Some(model) = resolved_model {
        args.push("-m".to_owned());
        args.push(model);
    }
    args.extend([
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
        GROK_VIDEO_DISALLOWED_TOOLS.to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "-p".to_owned(),
        prompt,
    ]);
    let spec = launch.command(
        args,
        Some(workdir.path().to_path_buf()),
        GROK_VIDEO_EXEC_TIMEOUT,
    );

    let output = runner.run(spec).await?;
    let parsed = parse_grok_video_stream(&output.stdout);
    let duration_ms = parsed
        .duration_ms
        .or_else(|| req.duration_seconds.checked_mul(1000));

    if !output.success() {
        return Err(classify_grok_video_error(
            &output.stderr,
            &output.stdout,
            &parsed,
        ));
    }

    let sessions_dir = launch.sessions_dir();

    // 1. Prefer the exact video file reported by `GenerateVideo` when confined under `workdir`
    //    or under `<grok_home>/sessions` (grok 1.0.116+ saves video outputs in the session folder).
    if let Some(reported_path) = parsed.saved_path.as_deref()
        && let Some((bytes, mime)) = read_reported_video_under_root(workdir.path(), reported_path)
            .or_else(|| {
                sessions_dir
                    .as_deref()
                    .and_then(|root| read_reported_video_under_root(root, reported_path))
            })
    {
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms,
            has_audio: None,
        });
    }

    // 2. Fallback: scan isolated `workdir` strictly with anchored `O_NOFOLLOW` + `fstat`.
    if let Some((bytes, mime)) = find_and_read_generated_video(workdir.path(), &[], started_at)? {
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms,
            has_audio: None,
        });
    }

    // 3. Fallback: scan `<grok_home>/sessions` (preferring this run's `session_id` subdir when
    //    present) strictly with anchored `O_NOFOLLOW` + `fstat`, never traversing symlinks.
    if let Some(sessions_root) = sessions_dir.as_deref()
        && let Some((bytes, mime)) = find_and_read_video_under_sessions(
            sessions_root,
            parsed.session_id.as_deref(),
            started_at,
        )?
    {
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms,
            has_audio: None,
        });
    }

    // 4. Guarded HTTPS URL fallback when `GenerateVideo` returns a signed video URL without saving.
    if let Some(video_url) = parsed.video_url.as_deref() {
        let bytes = download_media_url(
            video_url,
            HeaderMap::new(),
            MEDIA_GENERATED_VIDEO_MAX_BYTES,
            download_policy,
        )
        .await?;
        let mime = sniff_video_mime(&bytes).ok_or_else(|| {
            MediaGenError::Provider(
                "Grok CLI video URL did not return a valid MP4, WebM, or MOV video.".into(),
            )
        })?;
        return Ok(ProviderMediaOutput {
            bytes,
            mime_hint: mime.to_owned(),
            revised_prompt: None,
            duration_ms,
            has_audio: None,
        });
    }

    Err(classify_grok_video_error(
        &output.stderr,
        &output.stdout,
        &parsed,
    ))
}

#[derive(Default, Debug)]
pub(crate) struct ParsedGrokVideoStream {
    pub saved_path: Option<String>,
    pub video_url: Option<String>,
    pub session_id: Option<String>,
    pub duration_ms: Option<u32>,
    pub tool_error: Option<String>,
    pub result_error: Option<String>,
    pub saw_json_events: bool,
}

fn is_grok_video_tool_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "generatevideo"
            | "generate_video"
            | "generate_video_tool_call"
            | "video_gen"
            | "videogen"
            | "image_to_video"
            | "imagetovideo"
            | "reference_to_video"
            | "referencetovideo"
    )
}

pub(crate) fn parse_grok_video_stream(stdout: &str) -> ParsedGrokVideoStream {
    let mut parsed = ParsedGrokVideoStream::default();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        parsed.saw_json_events = true;
        if parsed.session_id.is_none()
            && let Some(sid) = val
                .get("session_id")
                .or_else(|| val.get("sessionId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| is_safe_single_segment(s))
        {
            parsed.session_id = Some(sid.to_owned());
        }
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
        let Some(tc) = val.get("tool_call").and_then(Value::as_object) else {
            continue;
        };
        let result_obj = if let Some(func) = tc.get("function").and_then(Value::as_object) {
            let name = func.get("name").and_then(Value::as_str).unwrap_or_default();
            if !is_grok_video_tool_name(name) {
                continue;
            }
            func.get("result").and_then(Value::as_object)
        } else if let Some(proto_call) = tc
            .get("generateVideoToolCall")
            .or_else(|| tc.get("generate_video_tool_call"))
            .and_then(Value::as_object)
        {
            proto_call.get("result").and_then(Value::as_object)
        } else {
            continue;
        };

        if let Some(result) = result_obj {
            if let Some(path) = extract_str_from_result(
                result,
                &[
                    "path",
                    "file_path",
                    "filePath",
                    "savedPath",
                    "saved_path",
                    "video_path",
                    "videoPath",
                    "absolutePath",
                    "absolute_path",
                ],
            ) {
                parsed.saved_path = Some(path);
            }
            if let Some(url) =
                extract_str_from_result(result, &["video_url", "videoUrl", "url", "download_url"])
                && (url.starts_with("https://") || url.starts_with("http://"))
            {
                parsed.video_url = Some(url);
            }
            if let Some(dur) = extract_duration_ms_from_result(result) {
                parsed.duration_ms = Some(dur);
            }
            if let Some(err) = extract_error_from_result(result) {
                parsed.tool_error = Some(err);
            }
        }
    }
    parsed
}

fn extract_str_from_result(
    result: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<String> {
    for key in keys {
        if let Some(s) = result.get(*key).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_owned());
        }
    }
    for container in ["success", "output", "result", "video"] {
        if let Some(obj) = result.get(container).and_then(Value::as_object) {
            for key in keys {
                if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::trim)
                    && !s.is_empty()
                {
                    return Some(s.to_owned());
                }
            }
            if let Some(video_obj) = obj.get("video").and_then(Value::as_object) {
                for key in keys {
                    if let Some(s) = video_obj.get(*key).and_then(Value::as_str).map(str::trim)
                        && !s.is_empty()
                    {
                        return Some(s.to_owned());
                    }
                }
            }
        }
    }
    None
}

fn extract_duration_ms_from_result(result: &serde_json::Map<String, Value>) -> Option<u32> {
    let check_obj = |obj: &serde_json::Map<String, Value>| -> Option<u32> {
        if let Some(ms) = obj
            .get("duration_ms")
            .or_else(|| obj.get("durationMs"))
            .and_then(Value::as_u64)
            && let Ok(ms_u32) = u32::try_from(ms)
            && ms_u32 > 0
        {
            return Some(ms_u32);
        }
        if let Some(secs) = obj
            .get("duration")
            .or_else(|| obj.get("duration_seconds"))
            .and_then(Value::as_f64)
            && secs.is_finite()
            && secs > 0.0
            && secs <= 600.0
        {
            return Some((secs * 1000.0).round() as u32);
        }
        None
    };
    if let Some(v) = check_obj(result) {
        return Some(v);
    }
    for container in ["success", "output", "result", "video"] {
        if let Some(obj) = result.get(container).and_then(Value::as_object) {
            if let Some(v) = check_obj(obj) {
                return Some(v);
            }
            if let Some(video_obj) = obj.get("video").and_then(Value::as_object)
                && let Some(v) = check_obj(video_obj)
            {
                return Some(v);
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
    if let Some(obj) = err.as_object()
        && let Some(msg) = obj
            .get("message")
            .or_else(|| obj.get("error"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(msg.to_owned());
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

fn is_non_symlink_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
}

fn read_reported_video_under_root(
    root: &Path,
    reported_path: &str,
) -> Option<(Vec<u8>, &'static str)> {
    if !is_non_symlink_dir(root) {
        return None;
    }
    let candidate = Path::new(reported_path);
    let rel = if candidate.is_absolute() {
        let canon_root = std::fs::canonicalize(root).ok()?;
        candidate
            .strip_prefix(root)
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
        read_confined_file_under_root(root, &segments, MEDIA_GENERATED_VIDEO_MAX_BYTES).ok()?;
    let mime = sniff_video_mime(&bytes)?;
    Some((bytes, mime))
}

fn find_and_read_video_under_sessions(
    sessions_root: &Path,
    session_id: Option<&str>,
    started_at: Option<SystemTime>,
) -> Result<Option<(Vec<u8>, &'static str)>, MediaGenError> {
    if !is_non_symlink_dir(sessions_root) {
        return Ok(None);
    }
    if let Some(sid) = session_id
        && is_safe_single_segment(sid)
    {
        let prefix = vec![sid.to_owned()];
        return find_newest_video_confined(sessions_root, &prefix, started_at, 2);
    }
    find_newest_video_confined(sessions_root, &[], started_at, 2)
}

fn find_newest_video_confined(
    root: &Path,
    prefix: &[String],
    not_before: Option<SystemTime>,
    max_depth: usize,
) -> Result<Option<(Vec<u8>, &'static str)>, MediaGenError> {
    let mut best: Option<(SystemTime, Vec<String>)> = None;
    collect_newest_video_segments(root, prefix, not_before, max_depth, &mut best);
    let Some((_, segments)) = best else {
        return Ok(None);
    };
    let bytes = read_confined_file_under_root(root, &segments, MEDIA_GENERATED_VIDEO_MAX_BYTES)?;
    let mime = sniff_video_mime(&bytes).ok_or_else(|| {
        MediaGenError::Provider("CLI generated file is not a valid MP4, WebM, or MOV video.".into())
    })?;
    Ok(Some((bytes, mime)))
}

fn collect_newest_video_segments(
    root: &Path,
    rel: &[String],
    not_before: Option<SystemTime>,
    depth_left: usize,
    best: &mut Option<(SystemTime, Vec<String>)>,
) {
    let mut dir = root.to_path_buf();
    for seg in rel {
        dir.push(seg);
        if !is_non_symlink_dir(&dir) {
            return;
        }
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_safe_output_segment(&name) {
            continue;
        }
        let mut next = rel.to_vec();
        next.push(name.clone());
        if file_type.is_dir() {
            if depth_left > 0 {
                collect_newest_video_segments(root, &next, not_before, depth_left - 1, best);
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".mp4") || lower.ends_with(".webm") || lower.ends_with(".mov")) {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some(floor) = not_before
            && mtime < floor
        {
            continue;
        }
        if best.as_ref().is_none_or(|(prev, _)| mtime >= *prev) {
            *best = Some((mtime, next));
        }
    }
}

fn rel_posix(workdir: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(workdir).ok()?;
    let joined = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/");
    (!joined.is_empty()).then_some(joined)
}

pub(crate) fn build_grok_video_prompt(
    workdir: &Path,
    req: &ValidatedVideoRequest,
    staged_first: Option<&Path>,
    staged_last: Option<&Path>,
    staged_keyframes: &[(f64, PathBuf)],
    staged_refs: &[PathBuf],
) -> String {
    let mut parts = Vec::new();
    let mode_line = match (staged_first.is_some(), !staged_refs.is_empty()) {
        (true, true) => {
            "Use the built-in GenerateVideo tool once to animate the provided first-frame image conditioned on the reference images, and save the output MP4 into the current working directory. Do not run shell commands or ask questions."
        }
        (true, false) => {
            "Use the built-in GenerateVideo tool once for image-to-video using the provided first-frame image, and save the output MP4 into the current working directory. Do not run shell commands or ask questions."
        }
        (false, true) => {
            "Use the built-in GenerateVideo tool once for reference-to-video using the provided reference images, and save the output MP4 into the current working directory. Do not run shell commands or ask questions."
        }
        (false, false) => {
            "Use the built-in GenerateVideo tool once to create one short MP4 video and save the output MP4 into the current working directory. Do not run shell commands or ask questions."
        }
    };
    parts.push(mode_line.to_owned());
    parts.push(format!("duration: {} (seconds).", req.duration_seconds));
    if let Some(ar) = req.aspect_ratio.as_deref() {
        parts.push(format!("aspect_ratio: {ar}."));
    }
    if let Some(res) = req.resolution.as_deref() {
        parts.push(format!("resolution: {res}."));
    }
    if let Some(first_rel) = staged_first.and_then(|p| rel_posix(workdir, p)) {
        parts.push(format!("image_path: {first_rel}."));
    }
    if let Some(last_rel) = staged_last.and_then(|p| rel_posix(workdir, p)) {
        parts.push(format!("last_frame_path: {last_rel}."));
    }
    if !staged_keyframes.is_empty() {
        let entries: Vec<String> = staged_keyframes
            .iter()
            .filter_map(|(ts, p)| {
                rel_posix(workdir, p)
                    .map(|rel| format!("{{image_path: \"{rel}\", timestamp_s: {ts}}}"))
            })
            .collect();
        if !entries.is_empty() {
            parts.push(format!("keyframes: [{}].", entries.join(", ")));
        }
    }
    if !staged_refs.is_empty() {
        let rels: Vec<String> = staged_refs
            .iter()
            .filter_map(|p| rel_posix(workdir, p))
            .collect();
        if !rels.is_empty() {
            parts.push(format!(
                "Pass these workspace-relative paths in reference_image_paths: {}.",
                rels.join(", ")
            ));
        }
    }
    parts.push("filename: output.mp4.".to_owned());
    parts.push(format!("Video description: {}", req.prompt));
    parts.join("\n")
}

pub(crate) fn classify_grok_video_error(
    stderr: &str,
    stdout: &str,
    parsed: &ParsedGrokVideoStream,
) -> MediaGenError {
    // Only inspect structured error channels (`tool_error`, `result_error`, `stderr`, or plain
    // non-JSON `stdout`). Never scan raw `stream-json` metadata (timestamps/UUIDs) or echoed prompts.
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
    if lower.contains("content safety")
        || lower.contains("content policy")
        || lower.contains("safety")
        || lower.contains("moderation")
    {
        return MediaGenError::SafetyBlocked(
            "Grok CLI declined the video request under content policy.".into(),
        );
    }
    if lower.contains("not available for this account")
        || lower.contains("access required")
        || lower.contains("disabled in private inference")
        || lower.contains("this grok build cannot make them")
    {
        return MediaGenError::UnsupportedCapability(
            "Grok CLI video generation is not enabled for this Grok account or build. Check your Grok subscription or choose another provider."
                .into(),
        );
    }
    if contains_http_status_code(&lower, "504") || lower.contains("timed out") {
        return MediaGenError::Timeout(
            "Grok CLI video generation timed out upstream. Check `grok usage` before retrying."
                .into(),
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
            "Grok CLI upstream GenerateVideo tool returned an error ({snippet}). Check `grok usage` / subscription availability or try another provider."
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
        return MediaGenError::Provider(format!("Grok CLI video generation failed: {snippet}"));
    }
    let raw = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !plain_stdout.trim().is_empty() {
        plain_stdout.trim()
    } else {
        "Grok CLI completed without producing a generated video file."
    };
    let snippet = grok_launch::extract_primary_error_snippet(raw, 200);
    MediaGenError::Provider(format!("Grok CLI video generation failed: {snippet}"))
}

#[cfg(test)]
#[path = "grok_cli_video_tests.rs"]
mod tests;
