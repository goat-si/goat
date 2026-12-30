//! Native Path A media generation capture for Grok ACP tool calls:
//! `generate_image_tool_call`, `image_gen`, `image_edit`,
//! `generate_video_tool_call`, `image_to_video`, and `reference_to_video`.
//!
//! `normalize_grok_media_tool` is strictly pure (no file I/O; safe to call from approval-identity
//! normalization as well as live projection). File reading happens solely in
//! `grok_tool_result_images`, invoked from `AcpFlavor::tool_result_images` on terminal rows.

use std::path::Path;

use goat2_engine_api::tool_media;
use serde_json::{Map, Value, json};

use crate::items::ToolState;

/// Canonical media tool classification for Grok ACP tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrokMediaToolKind {
    ImageGenerate,
    ImageEdit,
    VideoGenerate,
}

impl GrokMediaToolKind {
    pub fn kind_str(self) -> &'static str {
        match self {
            Self::ImageGenerate | Self::ImageEdit => "image",
            Self::VideoGenerate => "video",
        }
    }

    pub fn operation_str(self) -> &'static str {
        match self {
            Self::ImageGenerate => "generate_image",
            Self::ImageEdit => "edit_image",
            Self::VideoGenerate => "generate_video",
        }
    }

    pub fn display_title(self, running: bool) -> &'static str {
        match (self, running) {
            (Self::ImageGenerate, true) => "Generating image",
            (Self::ImageGenerate, false) => "Generated image",
            (Self::ImageEdit, true) => "Editing image",
            (Self::ImageEdit, false) => "Edited image",
            (Self::VideoGenerate, true) => "Generating video",
            (Self::VideoGenerate, false) => "Generated video",
        }
    }
}

/// Detect whether `tool` is a Grok image or video generation tool call from its title,
/// `rawInput.variant`, or typed `rawOutput` envelope.
pub fn classify_grok_media_tool(tool: &ToolState) -> Option<GrokMediaToolKind> {
    if tool
        .meta
        .as_ref()
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return None;
    }
    // Preserve classification after `normalize_grok_media_tool` rewrites `tool.title`.
    if let Some(mg) = tool
        .raw_output
        .as_ref()
        .and_then(|o| o.get("mediaGen"))
        .and_then(Value::as_object)
        && mg.get("provider").and_then(Value::as_str) == Some("xai")
    {
        match mg.get("operation").and_then(Value::as_str) {
            Some("generate_video" | "edit_video") => return Some(GrokMediaToolKind::VideoGenerate),
            Some("edit_image") => return Some(GrokMediaToolKind::ImageEdit),
            Some("generate_image") => return Some(GrokMediaToolKind::ImageGenerate),
            _ => {}
        }
    }
    let mut candidates: Vec<String> = Vec::new();
    for name in [&tool.name, &tool.title].into_iter().flatten() {
        candidates.push(name.trim().to_ascii_lowercase());
    }
    if let Some(obj) = tool.raw_input.as_ref().and_then(Value::as_object) {
        for key in ["variant", "tool", "toolName", "name", "type"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str) {
                candidates.push(s.trim().to_ascii_lowercase());
            }
        }
    }
    if let Some(obj) = tool.raw_output.as_ref().and_then(Value::as_object) {
        for key in ["variant", "type", "tool"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str) {
                candidates.push(s.trim().to_ascii_lowercase());
            }
        }
    }
    for name in &candidates {
        match name.as_str() {
            "generate_video_tool_call"
            | "generatevideotoolcall"
            | "generate_video"
            | "generatevideo"
            | "videogen"
            | "image_to_video"
            | "imagetovideo"
            | "reference_to_video"
            | "referencetovideo"
            | "video_gen" => return Some(GrokMediaToolKind::VideoGenerate),
            "image_edit" | "imageedit" | "edit_image" => return Some(GrokMediaToolKind::ImageEdit),
            "generate_image_tool_call"
            | "generateimagetoolcall"
            | "generate_image"
            | "image_gen"
            | "imagegen" => return Some(GrokMediaToolKind::ImageGenerate),
            _ => {}
        }
    }
    None
}

/// Pure normalization called from `grok_tools::normalize_tool_call_state`: sets a clear title and
/// attaches structured `mediaGen` compact metadata to `raw_output` without performing disk I/O.
pub fn normalize_grok_media_tool(tool: &mut ToolState) {
    let Some(kind) = classify_grok_media_tool(tool) else {
        return;
    };
    let running = matches!(
        tool.status.as_deref(),
        None | Some("in_progress" | "pending")
    );
    tool.title = Some(kind.display_title(running).to_owned());
    // The new title replaced the tool's name and the finished call's output replaces the metadata
    // below, so the call itself remembers which tool it is.
    tool.name.get_or_insert_with(|| kind.operation_str().into());

    let input = tool.raw_input.as_ref().and_then(Value::as_object);
    let output_obj = tool.raw_output.as_ref().and_then(Value::as_object);

    let prompt = input
        .and_then(|o| str_field(o, &["prompt", "description"]))
        .map(|s| s.chars().take(400).collect::<String>());
    let aspect_ratio = input.and_then(|o| str_field(o, &["aspect_ratio", "aspectRatio"]));
    let duration_ms = input
        .and_then(|o| {
            o.get("duration")
                .or_else(|| o.get("duration_seconds"))
                .or_else(|| o.get("durationSeconds"))
        })
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|s| (s * 1000.0).round() as u64);
    let reference_count = input
        .and_then(|o| {
            o.get("images")
                .or_else(|| o.get("reference_images"))
                .or_else(|| o.get("reference_image_paths"))
                .or_else(|| o.get("referenceImages"))
        })
        .and_then(Value::as_array)
        .map(|a| a.len() as u64)
        .unwrap_or(0);
    let keyframe_count = input
        .and_then(|o| o.get("keyframes"))
        .and_then(Value::as_array)
        .map(|a| a.len() as u64)
        .unwrap_or(0);

    let saved_path = extract_output_path(output_obj);
    let mime_type = saved_path
        .as_deref()
        .and_then(mime_for_extension)
        .unwrap_or(match kind {
            GrokMediaToolKind::VideoGenerate => "video/mp4",
            GrokMediaToolKind::ImageGenerate | GrokMediaToolKind::ImageEdit => "image/png",
        });

    let status = match tool.status.as_deref() {
        Some("failed" | "error") => "failed",
        Some("cancelled" | "canceled") => "cancelled",
        Some("completed") => "completed",
        _ => "running",
    };

    let mut media_gen = Map::new();
    media_gen.insert("kind".into(), json!(kind.kind_str()));
    media_gen.insert("operation".into(), json!(kind.operation_str()));
    media_gen.insert("provider".into(), json!("xai"));
    media_gen.insert("mimeType".into(), json!(mime_type));
    media_gen.insert("status".into(), json!(status));
    if let Some(p) = saved_path {
        media_gen.insert("savedPath".into(), json!(p));
    }
    if let Some(p) = prompt {
        media_gen.insert("prompt".into(), json!(p));
    }
    if let Some(ar) = aspect_ratio {
        media_gen.insert("aspectRatio".into(), json!(ar));
    }
    if let Some(ms) = duration_ms {
        media_gen.insert("durationMs".into(), json!(ms));
    }
    if reference_count > 0 {
        media_gen.insert("referenceCount".into(), json!(reference_count));
    }
    if keyframe_count > 0 {
        media_gen.insert("keyframeCount".into(), json!(keyframe_count));
    }

    match tool.raw_output.as_mut() {
        Some(Value::Object(map)) => {
            map.insert("mediaGen".into(), Value::Object(media_gen));
        }
        Some(other) => {
            let prev = other.clone();
            tool.raw_output = Some(json!({
                "result": prev,
                "mediaGen": Value::Object(media_gen),
            }));
        }
        None => {
            tool.raw_output = Some(json!({ "mediaGen": Value::Object(media_gen) }));
        }
    }
}

/// Safely read a generated raster image referenced by a finished Grok image tool call
/// (`rawOutput.path`) strictly below the thread's pinned workspace root (`O_NOFOLLOW`, sniffed).
pub fn grok_tool_result_images(
    tool: &ToolState,
    workspace: Option<(&Path, &tool_media::PinnedRoot)>,
) -> Vec<Value> {
    let Some((written_root, pinned_root)) = workspace else {
        return Vec::new();
    };
    if tool.status.as_deref() != Some("completed") {
        return Vec::new();
    }
    let Some(kind) = classify_grok_media_tool(tool) else {
        return Vec::new();
    };
    if kind == GrokMediaToolKind::VideoGenerate {
        return Vec::new();
    }
    let Some(path_str) = extract_output_path(tool.raw_output.as_ref().and_then(Value::as_object))
    else {
        return Vec::new();
    };
    let name = path_str.rsplit(['/', '\\']).next().unwrap_or(&path_str);
    let Some(expected_mime) = tool_media::image_mime_for_name(name) else {
        return Vec::new();
    };
    let Some((block, _)) = tool_media::image_block_below(
        written_root,
        pinned_root,
        &path_str,
        tool_media::MAX_IMAGE_BYTES,
    ) else {
        return Vec::new();
    };
    if block.get("mimeType").and_then(Value::as_str) != Some(expected_mime) {
        return Vec::new();
    }
    vec![block]
}

fn str_field(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| {
        obj.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

fn extract_output_path(output: Option<&Map<String, Value>>) -> Option<String> {
    let obj = output?;
    if let Some(p) = str_field(
        obj,
        &["path", "file_path", "filePath", "savedPath", "saved_path"],
    ) {
        return Some(p);
    }
    for nested_key in ["Result", "result", "output", "media"] {
        if let Some(nested) = obj.get(nested_key).and_then(Value::as_object)
            && let Some(p) = str_field(
                nested,
                &["path", "file_path", "filePath", "savedPath", "saved_path"],
            )
        {
            return Some(p);
        }
    }
    None
}

fn mime_for_extension(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    tool_media::image_mime_for_name(name).or_else(|| {
        let (stem, ext) = name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        match ext.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" => Some("video/mp4"),
            "webm" => Some("video/webm"),
            "mov" => Some("video/quicktime"),
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(title: &str, status: &str, raw_input: Value, raw_output: Value) -> ToolState {
        ToolState {
            tool_call_id: "call_1".into(),
            name: None,
            title: Some(title.into()),
            kind: Some("other".into()),
            status: Some(status.into()),
            raw_input: Some(raw_input),
            raw_output: Some(raw_output),
            content: None,
            meta: None,
            locations: None,
            started_ms: 0,
            changed_paths: None,
            is_screen: false,
            is_code_run: false,
            is_unresolved_goat_call: false,
            cell_title: None,
            output_put: false,
        }
    }

    #[test]
    fn maps_grok_image_and_video_tool_calls_to_first_class_media_gen_metadata() {
        let mut img = tool(
            "generate_image_tool_call",
            "completed",
            json!({"prompt": "Monochrome compass mark", "aspect_ratio": "1:1"}),
            json!({"path": "/tmp/out/compass.png", "filename": "compass.png"}),
        );
        normalize_grok_media_tool(&mut img);
        assert_eq!(img.title.as_deref(), Some("Generated image"));
        let mg = &img.raw_output.as_ref().unwrap()["mediaGen"];
        assert_eq!(mg["kind"], "image");
        assert_eq!(mg["operation"], "generate_image");
        assert_eq!(mg["provider"], "xai");
        assert_eq!(mg["savedPath"], "/tmp/out/compass.png");
        assert_eq!(mg["aspectRatio"], "1:1");

        let mut vid = tool(
            "generate_video_tool_call",
            "completed",
            json!({
                "prompt": "Slow dolly across lighthouse",
                "duration": 8,
                "aspect_ratio": "16:9",
                "reference_images": ["a.png", "b.png"],
                "keyframes": [{"timestamp_s": 2.5, "image": "k.png"}]
            }),
            json!({"path": "/tmp/out/lighthouse.mp4"}),
        );
        normalize_grok_media_tool(&mut vid);
        assert_eq!(vid.title.as_deref(), Some("Generated video"));
        let vmg = &vid.raw_output.as_ref().unwrap()["mediaGen"];
        assert_eq!(vmg["kind"], "video");
        assert_eq!(vmg["operation"], "generate_video");
        assert_eq!(vmg["mimeType"], "video/mp4");
        assert_eq!(vmg["durationMs"], 8000);
        assert_eq!(vmg["referenceCount"], 2);
        assert_eq!(vmg["keyframeCount"], 1);
    }

    /// GOAT's own row title is no evidence: another tool can carry the same words.
    #[test]
    fn a_tool_titled_like_a_media_row_is_not_media() {
        for kind in [
            "execute", "read", "edit", "search", "delete", "move", "fetch", "think",
        ] {
            let mut call = tool(
                "Generating image",
                "completed",
                json!({"command": "make image"}),
                json!({"path": "/tmp/out/a.png"}),
            );
            call.kind = Some(kind.into());
            assert_eq!(classify_grok_media_tool(&call), None, "{kind}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn reads_generated_image_after_normalization_inside_workspace_and_blocks_escapes_and_mcp() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let pinned = tool_media::PinnedRoot::pin(&ws).unwrap();
        let ws_ref = Some((ws.as_path(), &pinned));

        let png = b"\x89PNG\r\n\x1a\n0000IHDR";
        let img_path = ws.join("gen.png");
        let secret_path = outside.join("secret.png");
        std::fs::write(&img_path, png).unwrap();
        std::fs::write(&secret_path, png).unwrap();

        // Full live pipeline: normalize_grok_media_tool rewrites title -> grok_tool_result_images still captures!
        let mut t = tool(
            "generate_image_tool_call",
            "completed",
            json!({"prompt": "test"}),
            json!({"path": img_path.to_str().unwrap()}),
        );
        normalize_grok_media_tool(&mut t);
        assert_eq!(t.title.as_deref(), Some("Generated image"));
        let blocks = grok_tool_result_images(&t, ws_ref);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["mimeType"], "image/png");

        // Outside workspace is refused.
        let mut outside_tool = tool(
            "image_gen",
            "completed",
            json!({"prompt": "test"}),
            json!({"path": secret_path.to_str().unwrap()}),
        );
        normalize_grok_media_tool(&mut outside_tool);
        assert!(grok_tool_result_images(&outside_tool, ws_ref).is_empty());

        // Symlinked target inside workspace is refused.
        let link = ws.join("link.png");
        std::os::unix::fs::symlink(&secret_path, &link).unwrap();
        let mut linked = tool(
            "image_gen",
            "completed",
            json!({"prompt": "test"}),
            json!({"path": link.to_str().unwrap()}),
        );
        normalize_grok_media_tool(&mut linked);
        assert!(grok_tool_result_images(&linked, ws_ref).is_empty());

        // Third-party MCP tool with colliding name is excluded from both normalization and capture.
        let mut mcp_tool = tool(
            "generate_image",
            "completed",
            json!({"prompt": "test"}),
            json!({"path": img_path.to_str().unwrap()}),
        );
        let mut meta = Map::new();
        meta.insert("is_mcp_tool_call".into(), Value::Bool(true));
        mcp_tool.meta = Some(Value::Object(meta));
        normalize_grok_media_tool(&mut mcp_tool);
        assert_eq!(mcp_tool.title.as_deref(), Some("generate_image"));
        assert!(grok_tool_result_images(&mcp_tool, ws_ref).is_empty());
    }

    #[test]
    fn mime_for_extension_delegates_raster_and_preserves_video_types() {
        assert_eq!(mime_for_extension("/tmp/out/a.PNG"), Some("image/png"));
        assert_eq!(mime_for_extension(r"C:\out\b.jpeg"), Some("image/jpeg"));
        assert_eq!(mime_for_extension("c.gif"), Some("image/gif"));
        assert_eq!(mime_for_extension("d.webp"), Some("image/webp"));
        assert_eq!(mime_for_extension("/tmp/out/e.mp4"), Some("video/mp4"));
        assert_eq!(mime_for_extension("f.m4v"), Some("video/mp4"));
        assert_eq!(mime_for_extension("g.webm"), Some("video/webm"));
        assert_eq!(mime_for_extension("h.MOV"), Some("video/quicktime"));
        assert_eq!(mime_for_extension("/tmp/out/.png"), None);
        assert_eq!(mime_for_extension("/tmp/out/.mp4"), None);
        assert_eq!(mime_for_extension("notes.txt"), None);
    }
}
