//! Run `GenerateVideo` under the Grok image adapter's sandbox and tool restrictions.
//! Confine reads to the workdir or Grok sessions. For URL-only results, use HTTPS
//! with DNS pinning and no credential headers. Enforce size and container checks on both paths.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_contracts::{
    MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaKind, MediaModelCapability, MediaOperation,
};
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::byos::grok_cli::GROK_CLI_PROVIDER;
use crate::byos::grok_launch::{
    GrokCliLaunch, GrokMediaKind, base_capability, classify_grok_media_error,
    extract_error_from_result, extract_str_from_result, find_in_result_containers,
    is_non_symlink_dir, is_safe_output_segment, media_output, rel_posix, visit_grok_stream_events,
};
use crate::byos::{
    ByosCliRunner, find_and_read_generated_video, is_safe_single_segment, stage_named_image,
    stage_reference_images,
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
const GROK_VIDEO_ASPECT_RATIOS: &[&str] = &["16:9", "9:16", "1:1", "4:3", "3:4", "3:2", "2:3"];
const GROK_VIDEO_RESOLUTIONS: &[&str] = &["480p", "720p", "1080p"];
const GROK_VIDEO_DURATIONS: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// `byos::probe` adds this CLI profile separately from the BYOK registry.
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
    let mut cap = base_capability(
        GROK_CLI_VIDEO_MODEL_ID,
        GROK_CLI_VIDEO_DISPLAY_NAME,
        MediaKind::Video,
        vec![MediaOperation::GenerateVideo],
        configured,
        GROK_CLI_VIDEO_MAX_REFS,
        GROK_VIDEO_ASPECT_RATIOS,
    );
    cap.supports_first_frame = true;
    cap.supports_last_frame = true;
    cap.max_keyframes = GROK_CLI_VIDEO_MAX_KEYFRAMES;
    cap.resolutions = GROK_VIDEO_RESOLUTIONS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    cap.durations_seconds = GROK_VIDEO_DURATIONS.to_vec();
    cap.r2v_max_resolution = Some("720p".to_owned());
    cap
}

/// Run sandboxed `GenerateVideo` with optional frames or references.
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

    let spec = launch
        .sandboxed_prompt_command(runner, workdir.path(), prompt, GROK_VIDEO_EXEC_TIMEOUT)
        .await;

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

    if let Some(reported_path) = parsed.saved_path.as_deref()
        && let Some((bytes, mime)) = launch.read_reported_media(
            workdir.path(),
            reported_path,
            MEDIA_GENERATED_VIDEO_MAX_BYTES,
            sniff_video_mime,
        )
    {
        return Ok(media_output(bytes, mime, duration_ms));
    }

    if let Some((bytes, mime)) = find_and_read_generated_video(workdir.path(), &[], started_at)? {
        return Ok(media_output(bytes, mime, duration_ms));
    }

    if let Some(sessions_root) = sessions_dir.as_deref()
        && let Some((bytes, mime)) = find_and_read_video_under_sessions(
            sessions_root,
            parsed.session_id.as_deref(),
            started_at,
        )?
    {
        return Ok(media_output(bytes, mime, duration_ms));
    }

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
        return Ok(media_output(bytes, mime, duration_ms));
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
    let (result_error, saw_json_events) = visit_grok_stream_events(
        stdout,
        |val| {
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
        },
        |tc| {
            let result_obj = if let Some(func) = tc.get("function").and_then(Value::as_object) {
                let name = func.get("name").and_then(Value::as_str).unwrap_or_default();
                if !is_grok_video_tool_name(name) {
                    return;
                }
                func.get("result").and_then(Value::as_object)
            } else if let Some(proto_call) = tc
                .get("generateVideoToolCall")
                .or_else(|| tc.get("generate_video_tool_call"))
                .and_then(Value::as_object)
            {
                proto_call.get("result").and_then(Value::as_object)
            } else {
                return;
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
                if let Some(url) = extract_str_from_result(
                    result,
                    &["video_url", "videoUrl", "url", "download_url"],
                ) && (url.starts_with("https://") || url.starts_with("http://"))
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
        },
    );
    parsed.result_error = result_error;
    parsed.saw_json_events = saw_json_events;
    parsed
}

fn extract_duration_ms_from_result(result: &serde_json::Map<String, Value>) -> Option<u32> {
    find_in_result_containers(result, |obj| {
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
    })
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
    classify_grok_media_error(
        GrokMediaKind::Video,
        stderr,
        stdout,
        parsed.tool_error.as_deref(),
        parsed.result_error.as_deref(),
        parsed.saw_json_events,
    )
}

#[cfg(test)]
#[path = "grok_cli_video_tests.rs"]
mod tests;
