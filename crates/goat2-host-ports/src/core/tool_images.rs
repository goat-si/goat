//! Externalize raster images from completed `dynamic_tool` outputs into the thread's `blobs/`
//! directory (via [`AssetService::put_tool_output_image_blob`]) before the text/JSON output is
//! redacted, capped at 256 KiB, and written to `ItemCompleted.blob`.
//!
//! Matches GOAT v1's image block extraction order (`packages/shared/src/toolOutput.ts:369-460`):
//! - MCP image block: `{"type": "image", "mimeType": "image/...", "data": "<base64>"}`
//! - Claude/Anthropic image block: `{"type": "image", "source": {"type": "base64", "media_type": "image/...", "data": "<base64>"}}`
//! - Codex dynamicToolCall inputImage: `{"type": "inputImage", "imageUrl": "data:image/...;base64,<base64>"}`
//!
//! Each accepted image is magic-byte verified (PNG/JPEG/GIF/WebP only), bounded by
//! [`MAX_TOOL_OUTPUT_IMAGE_BYTES`], [`MAX_TOOL_OUTPUT_IMAGES_PER_ITEM`], and
//! [`MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES`], persisted under `threads/<id>/blobs/timg_<id>.<ext>`,
//! and replaced in the JSON output with `{"type": "image", "mimeType": "<mime>", "attachmentId":
//! "<id>", "sizeBytes": <n>}`. Unserved/oversized/overflow base64 payloads are stripped so they
//! never push the remaining text/JSON output over the 256 KiB blob cap.

use base64::Engine as _;
use goat2_contracts::{ThreadId, TurnItem, TurnItemBody};
use serde_json::{Value, json};

use crate::assets::{
    AssetService, MAX_TOOL_OUTPUT_IMAGE_BYTES, MAX_TOOL_OUTPUT_IMAGES_PER_ITEM,
    MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES,
};

/// Maximum base64 character length that can decode to at most [MAX_TOOL_OUTPUT_IMAGE_BYTES]
/// (matches v1 `MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH`, allowing a small margin for whitespace).
const MAX_BASE64_CHARS: usize = MAX_TOOL_OUTPUT_IMAGE_BYTES.div_ceil(3) * 4;

/// Cheap check so non-image tool completions skip `spawn_blocking` altogether.
pub fn output_has_inline_images(item: &TurnItem) -> bool {
    let TurnItemBody::DynamicTool {
        output: Some(output),
        ..
    } = &item.body
    else {
        return false;
    };
    holds_pictures(output)
}

/// Whether the output has pictures to store, or pictures left out whose metadata may remain.
fn holds_pictures(output: &Value) -> bool {
    match output {
        Value::Array(blocks) => blocks.iter().any(block_is_picture),
        Value::Object(map) => match map.get("content") {
            Some(Value::Array(blocks)) => blocks.iter().any(block_is_picture),
            _ => block_is_picture(output),
        },
        _ => false,
    }
}

fn block_is_picture(block: &Value) -> bool {
    let Some(map) = block.as_object() else {
        return false;
    };
    match map.get("type").and_then(Value::as_str) {
        Some("image") => {
            if map.get("data").and_then(Value::as_str).is_some() {
                return true;
            }
            map.get("source")
                .and_then(Value::as_object)
                .is_some_and(|src| {
                    src.get("type").and_then(Value::as_str) == Some("base64")
                        && src.get("data").and_then(Value::as_str).is_some()
                })
        }
        Some("image_omitted") => true,
        Some("inputImage") => map
            .get("imageUrl")
            .and_then(Value::as_str)
            .is_some_and(|u| u.starts_with("data:")),
        _ => false,
    }
}

struct InlineImage<'a> {
    declared_mime: &'a str,
    base64_data: &'a str,
}

fn extract_inline_image(block: &Value) -> Option<InlineImage<'_>> {
    let map = block.as_object()?;
    match map.get("type").and_then(Value::as_str)? {
        "image" => {
            if let Some(source) = map.get("source").and_then(Value::as_object) {
                if source.get("type").and_then(Value::as_str) != Some("base64") {
                    return None;
                }
                let mime = source.get("media_type").and_then(Value::as_str)?;
                let data = source.get("data").and_then(Value::as_str)?;
                Some(InlineImage {
                    declared_mime: mime,
                    base64_data: data,
                })
            } else {
                let mime = map.get("mimeType").and_then(Value::as_str)?;
                let data = map.get("data").and_then(Value::as_str)?;
                Some(InlineImage {
                    declared_mime: mime,
                    base64_data: data,
                })
            }
        }
        "inputImage" => {
            let url = map.get("imageUrl").and_then(Value::as_str)?;
            let rest = url.strip_prefix("data:")?;
            let (mime, data) = rest.split_once(";base64,")?;
            if mime.is_empty() || mime.contains(',') || mime.contains(';') {
                return None;
            }
            Some(InlineImage {
                declared_mime: mime,
                base64_data: data,
            })
        }
        _ => None,
    }
}

fn is_supported_raster_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
    )
}

pub(crate) fn decode_bounded_base64(raw: &str) -> Option<Vec<u8>> {
    let compact: std::borrow::Cow<'_, str> = if raw.bytes().any(|b| b.is_ascii_whitespace()) {
        // Bound scan before allocating so a huge whitespace-padded payload cannot blow up RAM.
        if raw.len() > MAX_BASE64_CHARS.saturating_mul(2) {
            return None;
        }
        std::borrow::Cow::Owned(raw.chars().filter(|c| !c.is_ascii_whitespace()).collect())
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    if compact.is_empty() || compact.len() > MAX_BASE64_CHARS {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(compact.as_bytes()))
        .ok()?;
    if decoded.is_empty() || decoded.len() > MAX_TOOL_OUTPUT_IMAGE_BYTES {
        return None;
    }
    Some(decoded)
}

struct IngestBudget {
    kept_count: usize,
    kept_bytes: usize,
}

fn extract_viewed_image_path(map: &serde_json::Map<String, Value>) -> Option<&str> {
    map.get("viewedImagePath")
        .or_else(|| map.get("viewed_image_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn ingest_block(
    assets: &AssetService,
    thread_id: &ThreadId,
    block: &mut Value,
    budget: &mut IngestBudget,
    parent_viewed_image_path: Option<&str>,
) {
    let block_viewed_path = block
        .as_object()
        .and_then(extract_viewed_image_path)
        .map(str::to_owned);
    let effective_viewed_path = block_viewed_path.as_deref().or(parent_viewed_image_path);
    let Some(inline) = extract_inline_image(block) else {
        return;
    };
    let declared_mime = inline.declared_mime.to_ascii_lowercase();
    if let Some(viewed_path) = effective_viewed_path
        && assets.can_serve_viewed_image_path(thread_id, viewed_path)
    {
        // T3 Code `#49136` pattern, guarded by real host serveability: only skip decoding and
        // duplicating Base64 bytes into `threads/<id>/blobs/` when `viewedImagePath` is actually
        // serveable via `workspace_asset_url` or `create_asset_url`.
        *block = json!({
            "type": "image_omitted",
            "mimeType": declared_mime,
            "reason": "viewed_image_path_present",
            "viewedImagePath": viewed_path,
        });
        return;
    }
    let replacement = if !is_supported_raster_mime(&declared_mime) {
        json!({
            "type": "image_omitted",
            "mimeType": declared_mime,
            "reason": "unsupported_type",
        })
    } else if budget.kept_count >= MAX_TOOL_OUTPUT_IMAGES_PER_ITEM {
        json!({
            "type": "image_omitted",
            "mimeType": declared_mime,
            "reason": "image_limit_exceeded",
        })
    } else if let Some(bytes) = decode_bounded_base64(inline.base64_data) {
        if budget.kept_bytes.saturating_add(bytes.len()) > MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES {
            json!({
                "type": "image_omitted",
                "mimeType": declared_mime,
                "reason": "total_size_exceeded",
                "sizeBytes": bytes.len(),
            })
        } else {
            let attachment_id = crate::util::new_id("timg");
            match assets.put_tool_output_image_blob(thread_id, &attachment_id, &bytes) {
                Ok((sniffed_mime, blob)) => {
                    budget.kept_count += 1;
                    budget.kept_bytes = budget.kept_bytes.saturating_add(bytes.len());
                    json!({
                        "type": "image",
                        "mimeType": sniffed_mime,
                        "attachmentId": attachment_id,
                        "sizeBytes": blob.size_bytes,
                    })
                }
                Err(err) => {
                    tracing::debug!(
                        thread = %thread_id,
                        ?err,
                        "tool output image blob not kept"
                    );
                    json!({
                        "type": "image_omitted",
                        "mimeType": declared_mime,
                        "reason": "not_kept",
                    })
                }
            }
        }
    } else {
        json!({
            "type": "image_omitted",
            "mimeType": declared_mime,
            "reason": "invalid_or_too_large",
        })
    };
    *block = replacement;
}

/// Which picture blocks still have their picture, in order; None when all of them do.
fn pictures_kept(blocks: &[Value]) -> Option<Vec<bool>> {
    let kept: Vec<bool> = blocks
        .iter()
        .filter_map(|block| match block.get("type").and_then(Value::as_str)? {
            "image" | "inputImage" => Some(true),
            "image_omitted" => Some(false),
            _ => None,
        })
        .collect();
    kept.contains(&false).then_some(kept)
}

/// Takes the `imageMetadata` entries of missing pictures out of a screen cell's result. Its entries are in the order of the
/// picture blocks; when the counts differ nothing says which entry is whose, so none stays.
fn sync_metadata(result: &mut Value, kept: &[bool]) -> bool {
    let cell = if result["value"].is_object() {
        &mut result["value"]
    } else {
        result
    };
    // Another tool may have a field of this name that says something else.
    if !cell["cellId"].is_string() {
        return false;
    }
    let Some(Value::Array(entries)) = cell.get_mut("imageMetadata") else {
        return false;
    };
    if !entries.iter().all(|entry| entry["imageRef"].is_string()) {
        return false;
    }
    let aligned = entries.len() == kept.len();
    let mut kept = kept.iter();
    entries.retain(|_| aligned && kept.next() == Some(&true));
    true
}

/// [sync_metadata] for the text block that carries the result as JSON.
fn sync_text(block: &mut Value, kept: &[bool]) {
    let Some(Value::String(text)) = block.get_mut("text") else {
        return;
    };
    if text.contains("\"imageMetadata\"")
        && let body = goat2_contracts::untrusted::untrusted_tool_json_text(text)
        && let Ok(mut result) = serde_json::from_str::<Value>(body)
        && sync_metadata(&mut result, kept)
    {
        // Parsing took the escapes away that keep a page's tool-call markup inert.
        let safe =
            goat2_host_kit::harness::defuse_untrusted_output(&result.to_string()).into_owned();
        *text = text.replacen(body, &safe, 1);
    }
}

/// Externalize inline images in a `DynamicTool.output` JSON value into `threads/<id>/blobs/`.
pub fn ingest_tool_output_value(assets: &AssetService, thread_id: &ThreadId, output: &mut Value) {
    let mut budget = IngestBudget {
        kept_count: 0,
        kept_bytes: 0,
    };
    match output {
        Value::Array(blocks) => {
            for block in blocks.iter_mut() {
                ingest_block(assets, thread_id, block, &mut budget, None);
            }
            if let Some(kept) = pictures_kept(blocks) {
                blocks.iter_mut().for_each(|b| sync_text(b, &kept));
            }
        }
        Value::Object(map) => {
            let parent_viewed_path = extract_viewed_image_path(map).map(str::to_owned);
            if let Some(Value::Array(blocks)) = map.get_mut("content") {
                for block in blocks.iter_mut() {
                    ingest_block(
                        assets,
                        thread_id,
                        block,
                        &mut budget,
                        parent_viewed_path.as_deref(),
                    );
                }
                if let Some(kept) = pictures_kept(blocks) {
                    blocks.iter_mut().for_each(|b| sync_text(b, &kept));
                    if let Some(structured) = map.get_mut("structuredContent") {
                        sync_metadata(structured, &kept);
                    }
                }
            } else {
                ingest_block(assets, thread_id, output, &mut budget, None);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{EngineConfig, FollowUpMode, ThreadCreated, ThreadKind};
    use std::sync::Arc;

    const PNG_1X1: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];

    fn make_assets_with_cwd(cwd: &str) -> (tempfile::TempDir, AssetService, ThreadId) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let id = ThreadId::new("thr_img_unit");
        let engine: EngineConfig = serde_json::from_value(json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": cwd
        }))
        .unwrap();
        store
            .create(
                &id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "img test".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let assets = AssetService::new(
            dir.path().join("threads"),
            store,
            Some(dir.path().to_path_buf()),
        );
        (dir, assets, id)
    }

    fn make_assets() -> (tempfile::TempDir, AssetService, ThreadId) {
        make_assets_with_cwd("/tmp")
    }

    #[test]
    fn ingests_mcp_claude_and_codex_input_image_blocks_and_enforces_count_and_magic_bytes() {
        let (_dir, assets, id) = make_assets();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(PNG_1X1);
        let svg_b64 = base64::engine::general_purpose::STANDARD.encode(b"<svg></svg>");
        let fake_png_b64 = base64::engine::general_purpose::STANDARD.encode(b"not a png");

        let mut blocks = vec![
            json!({"type": "image", "mimeType": "image/png", "data": png_b64}),
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png_b64}}),
            json!({"type": "inputImage", "imageUrl": format!("data:image/png;base64,{png_b64}")}),
            json!({"type": "image", "mimeType": "image/svg+xml", "data": svg_b64}),
            json!({"type": "image", "mimeType": "image/png", "data": fake_png_b64}),
        ];
        // Fill remaining slots up to MAX_TOOL_OUTPUT_IMAGES_PER_ITEM (8), plus 1 overflow.
        for _ in 0..6 {
            blocks.push(json!({"type": "image", "mimeType": "image/png", "data": png_b64}));
        }
        let mut output = json!({"content": blocks, "structuredContent": {"ok": true}});
        ingest_tool_output_value(&assets, &id, &mut output);

        let content = output["content"].as_array().unwrap();
        assert_eq!(output["structuredContent"], json!({"ok": true}));
        // First 3 kept (MCP, Claude, inputImage).
        for entry in content.iter().take(3) {
            assert_eq!(entry["type"], "image");
            assert_eq!(entry["mimeType"], "image/png");
            assert!(entry.get("data").is_none());
            assert!(entry["attachmentId"].as_str().unwrap().starts_with("timg_"));
        }
        // Index 3 (SVG) and Index 4 (non-PNG magic bytes) rejected and stripped.
        assert_eq!(content[3]["type"], "image_omitted");
        assert_eq!(content[3]["reason"], "unsupported_type");
        assert!(content[3].get("data").is_none());
        assert_eq!(content[4]["type"], "image_omitted");
        assert_eq!(content[4]["reason"], "not_kept");
        assert!(content[4].get("data").is_none());
        // Indices 5..10 (5 more kept -> total 8), index 10 omitted as overflow.
        for (idx, entry) in content.iter().enumerate().take(10).skip(5) {
            assert_eq!(entry["type"], "image", "idx {idx}");
        }
        assert_eq!(content[10]["type"], "image_omitted");
        assert_eq!(content[10]["reason"], "image_limit_exceeded");
        assert!(content[10].get("data").is_none());
    }

    /// A screen cell result: its JSON as text and as structuredContent, then one block per picture.
    fn cell_output(refs: &[&str], blocks: Vec<Value>) -> Value {
        let entries: Vec<Value> = refs
            .iter()
            .map(|r| json!({"imageRef": r, "width": 1}))
            .collect();
        let result = json!({"status": "ok", "value": {"cellId": "c", "imageMetadata": entries}});
        let mut content = vec![json!({"type": "text", "text": result.to_string()})];
        content.extend(blocks);
        json!({"content": content, "structuredContent": result})
    }

    fn metadata_refs(output: &Value) -> [Vec<String>; 2] {
        let refs = |result: &Value| {
            result["value"]["imageMetadata"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| e["imageRef"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let text = output["content"][0]["text"].as_str().unwrap();
        [
            refs(&serde_json::from_str(text).unwrap()),
            refs(&output["structuredContent"]),
        ]
    }

    #[test]
    fn an_omitted_picture_leaves_no_image_metadata() {
        let (_dir, assets, id) = make_assets();
        let png = json!({"type": "image", "mimeType": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(PNG_1X1)});
        let svg = json!({"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zy8+"});
        let omitted =
            json!({"type": "image_omitted", "mimeType": "image/png", "reason": "redacted"});
        for (blocks, kept) in [
            (vec![png.clone(), svg.clone(), png.clone()], vec!["a", "c"]),
            (vec![omitted.clone(), png.clone(), svg.clone()], vec!["b"]),
            (
                vec![png.clone(), png.clone(), png.clone()],
                vec!["a", "b", "c"],
            ),
            (vec![svg.clone(), svg.clone(), svg.clone()], vec![]),
        ] {
            let mut output = cell_output(&["a", "b", "c"], blocks);
            ingest_tool_output_value(&assets, &id, &mut output);
            assert_eq!(metadata_refs(&output), [kept.clone(), kept]);
            assert_eq!(output["structuredContent"]["value"]["cellId"], "c");
        }

        // The text may sit in the frame that marks it as untrusted, which keeps a page's tool-call markup inert.
        let mut framed = cell_output(&["a", "b"], vec![png.clone(), svg.clone()]);
        let mut inner = framed["structuredContent"].clone();
        inner["value"]["value"] = json!("<tool_call>{}</tool_call> <invoke name=\"x\">");
        framed["content"][0]["text"] = json!(crate::untrusted::frame_untrusted_tool_output(
            "call",
            "screen.run",
            &[crate::untrusted::UntrustedPart::Json(&inner.to_string())],
            crate::untrusted::ModelTrustTier::LowerCapability
        ));
        let before = framed["content"][0]["text"].as_str().unwrap().to_owned();
        ingest_tool_output_value(&assets, &id, &mut framed);
        let text = framed["content"][0]["text"].as_str().unwrap();
        assert!(
            !before.contains("<invoke")
                && !text.contains("<tool_call")
                && !text.contains("<invoke"),
            "{text}"
        );
        assert_eq!(text.lines().next(), before.lines().next());
        assert_eq!(text.lines().last(), before.lines().last());
        let body = goat2_contracts::untrusted::untrusted_tool_json_text(text);
        inner["value"]["imageMetadata"] = json!([{"imageRef": "a", "width": 1}]);
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), inner);

        // Another tool's field of the same name is its own.
        let other = json!({"imageMetadata": [{"title": "x"}, {"title": "y"}, {"title": "z"}]});
        let mut output = json!({
            "content": [{"type": "text", "text": other.to_string()}, png.clone(), svg.clone()],
            "structuredContent": other,
        });
        ingest_tool_output_value(&assets, &id, &mut output);
        assert_eq!(output["structuredContent"], other);
        assert_eq!(output["content"][0]["text"], other.to_string());

        // Without a way to tell the entries apart, none is kept beside a missing picture.
        let mut output = cell_output(&["a", "b"], vec![svg]);
        ingest_tool_output_value(&assets, &id, &mut output);
        assert_eq!(metadata_refs(&output), [Vec::<String>::new(), Vec::new()]);

        // The only picture was already gone when the output arrived.
        let mut only = cell_output(&["a"], vec![omitted]);
        assert!(holds_pictures(&only));
        ingest_tool_output_value(&assets, &id, &mut only);
        assert_eq!(metadata_refs(&only), [Vec::<String>::new(), Vec::new()]);
        assert!(!holds_pictures(
            &json!({"content": [{"type": "text", "text": "x"}]})
        ));
    }

    #[test]
    fn skips_base64_blob_storage_only_when_viewed_image_path_is_serveable() {
        let ws = tempfile::tempdir().unwrap();
        // The plain form, as tools report it (std::fs::canonicalize gives \\?\ verbatim paths on Windows).
        let ws_root =
            goat2_host_worktree::verbatim::plain_path(&std::fs::canonicalize(ws.path()).unwrap())
                .into_owned();
        let shots_dir = ws_root.join("screenshots");
        std::fs::create_dir_all(&shots_dir).unwrap();
        let page_path = shots_dir.join("page.png");
        let block_path = shots_dir.join("block.png");
        std::fs::write(&page_path, PNG_1X1).unwrap();
        std::fs::write(&block_path, PNG_1X1).unwrap();

        let (dir, assets, id) = make_assets_with_cwd(ws_root.to_str().unwrap());
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(PNG_1X1);

        // 1. Top-level serveable absolute path inside workspace skips redundant Base64 blob storage.
        let mut top_level = json!({
            "viewedImagePath": page_path.to_str().unwrap(),
            "content": [
                {"type": "image", "mimeType": "image/png", "data": png_b64},
                {"type": "text", "text": "captured"}
            ]
        });
        ingest_tool_output_value(&assets, &id, &mut top_level);
        assert_eq!(top_level["content"][0]["type"], "image_omitted");
        assert_eq!(
            top_level["content"][0]["reason"],
            "viewed_image_path_present"
        );
        assert_eq!(
            top_level["content"][0]["viewedImagePath"],
            page_path.to_str().unwrap()
        );
        assert!(top_level["content"][0].get("data").is_none());
        assert_eq!(top_level["content"][1]["text"], "captured");

        // 2. Block-level serveable workspace-relative path also skips Base64 blob storage.
        let mut block_level = json!({
            "content": [
                {
                    "type": "image",
                    "mimeType": "image/png",
                    "data": png_b64,
                    "viewedImagePath": "screenshots/block.png"
                }
            ]
        });
        ingest_tool_output_value(&assets, &id, &mut block_level);
        assert_eq!(block_level["content"][0]["type"], "image_omitted");
        assert_eq!(
            block_level["content"][0]["reason"],
            "viewed_image_path_present"
        );
        assert_eq!(
            block_level["content"][0]["viewedImagePath"],
            "screenshots/block.png"
        );

        let blobs_dir = dir.path().join("threads").join(id.as_str()).join("blobs");
        let blob_count_after_serveable = std::fs::read_dir(&blobs_dir)
            .map(|rd| rd.count())
            .unwrap_or(0);
        assert_eq!(
            blob_count_after_serveable, 0,
            "serveable viewedImagePath must skip writing redundant blob files"
        );

        // 3. Unserveable paths (outside-workspace /tmp file even if it exists, missing workspace
        //    file, empty 0-byte file, non-image file, or escaping symlink) MUST persist inline
        //    Base64 bytes to threads/<id>/blobs/.
        let outside = tempfile::tempdir().unwrap();
        let outside_png = outside.path().join("transient.png");
        std::fs::write(&outside_png, PNG_1X1).unwrap();
        let empty_png = shots_dir.join("empty.png");
        std::fs::write(&empty_png, b"").unwrap();
        let readme = ws_root.join("README.md");
        std::fs::write(&readme, b"# not an image").unwrap();
        #[cfg_attr(not(unix), allow(unused_mut, clippy::useless_vec))]
        let mut unserveable_cases = vec![
            outside_png.to_str().unwrap().to_owned(),
            ws_root
                .join("screenshots/missing.png")
                .to_str()
                .unwrap()
                .to_owned(),
            "screenshots/missing.png".to_owned(),
            empty_png.to_str().unwrap().to_owned(),
            readme.to_str().unwrap().to_owned(),
        ];
        #[cfg(unix)]
        {
            let escape_link = shots_dir.join("escape.png");
            std::os::unix::fs::symlink(&outside_png, &escape_link).unwrap();
            unserveable_cases.push(escape_link.to_str().unwrap().to_owned());
        }

        for (idx, bad_path) in unserveable_cases.iter().enumerate() {
            let mut output = json!({
                "viewedImagePath": bad_path,
                "content": [
                    {"type": "image", "mimeType": "image/png", "data": png_b64}
                ]
            });
            ingest_tool_output_value(&assets, &id, &mut output);
            assert_eq!(
                output["content"][0]["type"], "image",
                "case {idx} ({bad_path}) must persist blob instead of omitting"
            );
            assert_eq!(output["content"][0]["mimeType"], "image/png");
            let att_id = output["content"][0]["attachmentId"]
                .as_str()
                .expect("persisted attachmentId");
            assert!(att_id.starts_with("timg_"));
            let (stored_bytes, stored_mime) = assets.read_thread_blob(&id, att_id).unwrap();
            assert_eq!(stored_bytes, PNG_1X1);
            assert_eq!(stored_mime, "image/png");
        }
    }
}
