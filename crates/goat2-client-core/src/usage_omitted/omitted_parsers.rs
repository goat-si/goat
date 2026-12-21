//! Internal JSON & block formatting helpers shared by `omitted_hydration` and `inline_diff`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::MAX_SAFE_WIRE_INTEGER;
use super::omitted_hydration::{
    SearchResultEntry, SearchResultKind, ToolOutputImage, ToolOutputLink,
};

const MAX_BLOCK_DEPTH: usize = 4;
const MAX_OUTPUT_IMAGES: usize = 8;
const MAX_OUTPUT_LINKS: usize = 128;
const MAX_SEARCH_RESULTS: usize = 2000;
const SUPPORTED_RASTER_IMAGE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/webp",
    "image/gif",
];

pub(crate) fn non_empty_str_any<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|&k| {
        obj.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

pub(crate) fn bool_any(obj: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .any(|&k| obj.get(k).and_then(Value::as_bool) == Some(true))
}

pub(crate) fn parse_safe_u64_any(obj: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for &k in keys {
        if let Some(Value::Number(n)) = obj.get(k) {
            if let Some(u) = n.as_u64() {
                if u <= MAX_SAFE_WIRE_INTEGER {
                    return Some(u);
                }
            } else if let Some(i) = n.as_i64()
                && i >= 0
                && (i as u64) <= MAX_SAFE_WIRE_INTEGER
            {
                return Some(i as u64);
            }
        }
    }
    None
}

pub(crate) fn u32_opt_any(obj: &Map<String, Value>, keys: &[&str]) -> Option<u32> {
    for &k in keys {
        if let Some(Value::Number(n)) = obj.get(k) {
            if let Some(u) = n.as_u64() {
                return Some(u32::try_from(u).unwrap_or(u32::MAX));
            }
            if let Some(i) = n.as_i64() {
                return Some(u32::try_from(i.max(0)).unwrap_or(u32::MAX));
            }
        }
    }
    None
}

pub(crate) fn i32_opt_any(obj: &Map<String, Value>, keys: &[&str]) -> Option<i32> {
    for &k in keys {
        if let Some(Value::Number(n)) = obj.get(k)
            && let Some(i) = n.as_i64()
        {
            return Some(
                i32::try_from(i.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0),
            );
        }
    }
    None
}

pub(crate) fn string_list_opt(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn unwrap_turn_item_objects(
    root: &Map<String, Value>,
) -> (&Map<String, Value>, &Map<String, Value>) {
    const ROOT_ITEM_KEYS: &[&str] = &[
        "turnItem",
        "turn_item",
        "item",
        "body",
        "type",
        "output",
        "patch",
        "diffStr",
        "diff_str",
        "changes",
    ];
    const VALUE_ITEM_KEYS: &[&str] = &[
        "turnItem",
        "turn_item",
        "item",
        "body",
        "type",
        "output",
        "input",
        "patch",
        "diffStr",
        "diff_str",
        "changes",
        "fileName",
        "file_name",
    ];
    let root_has_direct = ROOT_ITEM_KEYS.iter().any(|k| root.contains_key(*k));
    let unwrapped = if !root_has_direct {
        root.get("value")
            .and_then(Value::as_object)
            .filter(|v| VALUE_ITEM_KEYS.iter().any(|k| v.contains_key(*k)))
            .unwrap_or(root)
    } else {
        root
    };
    let item_obj = unwrapped
        .get("turnItem")
        .or_else(|| unwrapped.get("turn_item"))
        .or_else(|| unwrapped.get("item"))
        .and_then(Value::as_object)
        .unwrap_or(unwrapped);
    let body_obj = item_obj
        .get("body")
        .and_then(Value::as_object)
        .unwrap_or(item_obj);
    (item_obj, body_obj)
}

pub(crate) fn is_summarized_value(value: &Value) -> bool {
    value.as_object().is_some_and(|obj| {
        obj.get("truncated").and_then(Value::as_bool) == Some(true)
            && obj.get("summary").and_then(Value::as_str).is_some()
    })
}

pub(crate) fn summarized_summary_text(value: &Value) -> Option<String> {
    if !is_summarized_value(value) {
        return None;
    }
    value
        .as_object()
        .and_then(|o| o.get("summary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn format_tool_input_value(raw: &Value, is_command: bool) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    if let Some(s) = raw.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    if is_command {
        return None;
    }
    if is_summarized_value(raw) {
        return summarized_summary_text(raw);
    }
    if let Some(obj) = raw.as_object() {
        if obj.is_empty() {
            return None;
        }
        let mut keys: Vec<&String> = obj.keys().collect();
        keys.sort();
        let lines: Vec<String> = keys
            .into_iter()
            .filter_map(|key| {
                let val = obj.get(key)?;
                let rendered = match val {
                    Value::Null => "null".to_owned(),
                    Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
                    Value::Number(n) => n.to_string(),
                    Value::String(s) if s.is_empty() => "\"\"".to_owned(),
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
                };
                Some(format!("{key} {rendered}"))
            })
            .collect();
        return (!lines.is_empty()).then(|| lines.join("\n"));
    }
    format_tool_output_value(raw, false, false)
}

pub(crate) fn format_tool_output_value(
    raw: &Value,
    omit_images: bool,
    omit_links: bool,
) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    if let Some(text) = text_from_blocks(raw, 0, omit_images, omit_links) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
            && let Some(pretty) = pretty_json_nonempty(&parsed)
        {
            return Some(pretty);
        }
        return Some(trimmed.to_owned());
    }
    pretty_json_nonempty(raw)
}

fn pretty_json_nonempty(val: &Value) -> Option<String> {
    match val {
        Value::Null => None,
        Value::String(s) => (!s.trim().is_empty()).then(|| s.trim().to_owned()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(m) if m.is_empty() => None,
        Value::Array(a) if a.is_empty() => None,
        other => serde_json::to_string_pretty(other).ok(),
    }
}

fn text_from_blocks(
    val: &Value,
    depth: usize,
    omit_images: bool,
    omit_links: bool,
) -> Option<String> {
    if depth > MAX_BLOCK_DEPTH {
        return None;
    }
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => {
            let mut parts = Vec::with_capacity(arr.len());
            for item in arr {
                let part = text_from_blocks(item, depth + 1, omit_images, omit_links)?;
                if !part.is_empty() {
                    parts.push(part);
                }
            }
            Some(parts.join("\n"))
        }
        Value::Object(obj) => {
            let block_type = obj
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase);
            match block_type.as_deref() {
                Some("text") => {
                    return obj
                        .get("text")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                }
                Some("image") => {
                    return Some(if omit_images {
                        String::new()
                    } else {
                        "[image]".to_owned()
                    });
                }
                _ if omit_links && parse_single_output_link(obj).is_some() => {
                    return Some(String::new());
                }
                Some("resource_link") => {
                    if let Some(uri) = obj.get("uri").and_then(Value::as_str) {
                        return Some(uri.to_owned());
                    }
                }
                Some("resource") => {
                    if let Some(res) = obj.get("resource").and_then(Value::as_object) {
                        if let Some(text) = res.get("text").and_then(Value::as_str) {
                            return Some(text.to_owned());
                        }
                        if let Some(uri) = res.get("uri").and_then(Value::as_str) {
                            return Some(uri.to_owned());
                        }
                    }
                }
                _ => {}
            }
            if let Some(content) = obj.get("content") {
                let mut non_err_count = 0usize;
                let mut has_structured = false;
                let mut has_other = false;
                for k in obj.keys() {
                    if k == "isError" || k == "is_error" {
                        continue;
                    }
                    non_err_count += 1;
                    if k == "structuredContent" {
                        has_structured = true;
                    } else if k != "content" {
                        has_other = true;
                    }
                }
                if !has_other && non_err_count == 1 {
                    return text_from_blocks(content, depth + 1, omit_images, omit_links);
                }
                if !has_other && has_structured && non_err_count == 2 {
                    let content_res = text_from_blocks(content, depth + 1, omit_images, omit_links);
                    if let Some(ref text) = content_res
                        && !text.trim().is_empty()
                    {
                        return content_res;
                    }
                    if omit_links && !collect_output_links(content, depth + 1).is_empty() {
                        return Some(String::new());
                    }
                    if let Some(structured) = obj.get("structuredContent")
                        && let Some(pretty) = pretty_json_nonempty(structured)
                    {
                        return Some(pretty);
                    }
                    if omit_images && !collect_output_images(content, depth + 1).is_empty() {
                        return Some(String::new());
                    }
                    return content_res;
                }
            }
            if let Some(result) = obj.get("result")
                && (obj.contains_key("__goatMcpApp") || obj.contains_key("__t3McpApp"))
            {
                return text_from_blocks(result, depth + 1, omit_images, omit_links);
            }
            None
        }
        _ => None,
    }
}

fn parse_single_output_link(obj: &Map<String, Value>) -> Option<ToolOutputLink> {
    let block_type = obj.get("type").and_then(Value::as_str)?;
    if block_type.eq_ignore_ascii_case("resource_link") {
        let uri = non_empty_str_any(obj, &["uri"])?;
        let name = non_empty_str_any(obj, &["title", "name"]).unwrap_or(uri);
        return Some(ToolOutputLink {
            uri: uri.to_owned(),
            name: name.to_owned(),
        });
    }
    if block_type.eq_ignore_ascii_case("resource")
        && let Some(res) = obj.get("resource").and_then(Value::as_object)
        && res.get("text").and_then(Value::as_str).is_none()
    {
        let uri = non_empty_str_any(res, &["uri"])?;
        let name = non_empty_str_any(res, &["title", "name"]).unwrap_or(uri);
        return Some(ToolOutputLink {
            uri: uri.to_owned(),
            name: name.to_owned(),
        });
    }
    None
}

pub(crate) fn collect_output_links(val: &Value, depth: usize) -> Vec<ToolOutputLink> {
    let mut out = Vec::new();
    collect_links_into(val, depth, &mut out);
    out
}

fn collect_links_into(val: &Value, depth: usize, out: &mut Vec<ToolOutputLink>) {
    if depth > MAX_BLOCK_DEPTH || out.len() >= MAX_OUTPUT_LINKS {
        return;
    }
    match val {
        Value::Array(arr) => {
            for item in arr {
                if out.len() >= MAX_OUTPUT_LINKS {
                    break;
                }
                collect_links_into(item, depth + 1, out);
            }
        }
        Value::Object(obj) => {
            if let Some(link) = parse_single_output_link(obj) {
                out.push(link);
                return;
            }
            for key in ["content", "result"] {
                if let Some(child) = obj.get(key) {
                    collect_links_into(child, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_output_images(val: &Value, depth: usize) -> Vec<ToolOutputImage> {
    let mut out = Vec::new();
    let mut seen_att_ids = std::collections::BTreeSet::new();
    collect_images_into(val, depth, &mut out, &mut seen_att_ids);
    out
}

pub(crate) fn is_safe_attachment_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_valid_nonempty_base64(raw: &str) -> bool {
    let bytes: Vec<u8> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return false;
    }
    let mut pad_count = 0usize;
    let mut seen_pad = false;
    for &b in &bytes {
        if b == b'=' {
            seen_pad = true;
            pad_count += 1;
            if pad_count > 2 {
                return false;
            }
        } else {
            if seen_pad {
                return false;
            }
            if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
                return false;
            }
        }
    }
    if pad_count > 0 && !bytes.len().is_multiple_of(4) {
        return false;
    }
    let data_chars = bytes.len() - pad_count;
    // At least 2 base64 sextets are required to decode 1 non-empty byte.
    data_chars >= 2
}

fn collect_images_into(
    val: &Value,
    depth: usize,
    out: &mut Vec<ToolOutputImage>,
    seen_att_ids: &mut std::collections::BTreeSet<String>,
) {
    if depth > MAX_BLOCK_DEPTH || out.len() >= MAX_OUTPUT_IMAGES {
        return;
    }
    match val {
        Value::Array(arr) => {
            for item in arr {
                if out.len() >= MAX_OUTPUT_IMAGES {
                    break;
                }
                collect_images_into(item, depth + 1, out, seen_att_ids);
            }
        }
        Value::Object(obj) => {
            if obj
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.eq_ignore_ascii_case("image"))
            {
                let att_id = non_empty_str_any(obj, &["attachmentId", "attachment_id", "id"])
                    .filter(|id| is_safe_attachment_id(id))
                    .map(ToOwned::to_owned);
                let source = obj.get("source").and_then(Value::as_object);
                let mime = source
                    .and_then(|s| non_empty_str_any(s, &["media_type", "mimeType"]))
                    .or_else(|| non_empty_str_any(obj, &["mimeType", "mime_type"]))
                    .unwrap_or(if att_id.is_some() { "image/png" } else { "" })
                    .to_ascii_lowercase();
                if !SUPPORTED_RASTER_IMAGE_MIMES.contains(&mime.as_str()) {
                    return;
                }
                let b64 = if let Some(src) = source {
                    non_empty_str_any(src, &["type"])
                        .is_some_and(|t| t.eq_ignore_ascii_case("base64"))
                        .then(|| {
                            non_empty_str_any(src, &["data"])
                                .filter(|s| is_valid_nonempty_base64(s))
                                .map(ToOwned::to_owned)
                        })
                        .flatten()
                } else {
                    non_empty_str_any(obj, &["data"])
                        .filter(|s| is_valid_nonempty_base64(s))
                        .map(ToOwned::to_owned)
                };
                if let Some(ref id) = att_id
                    && !seen_att_ids.insert(id.clone())
                {
                    return;
                }
                if att_id.is_some() || b64.is_some() {
                    out.push(ToolOutputImage {
                        index: u32::try_from(out.len()).unwrap_or(u32::MAX),
                        attachment_id: att_id,
                        mime_type: mime,
                        base64_data: b64,
                    });
                }
                return;
            }
            for key in ["content", "result", "images"] {
                if let Some(child) = obj.get(key) {
                    collect_images_into(child, depth + 1, out, seen_att_ids);
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_screen_cell_images(raw: Option<&Value>) -> Vec<ToolOutputImage> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for entry in arr {
        if out.len() >= MAX_OUTPUT_IMAGES {
            break;
        }
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(att_id) = non_empty_str_any(obj, &["attachmentId", "attachment_id", "id"])
            .filter(|id| is_safe_attachment_id(id))
        else {
            continue;
        };
        if !seen.insert(att_id.to_owned()) {
            continue;
        }
        let mime = non_empty_str_any(obj, &["mimeType", "mime_type"])
            .unwrap_or("image/png")
            .to_ascii_lowercase();
        if !SUPPORTED_RASTER_IMAGE_MIMES.contains(&mime.as_str()) {
            continue;
        }
        out.push(ToolOutputImage {
            index: u32::try_from(out.len()).unwrap_or(u32::MAX),
            attachment_id: Some(att_id.to_owned()),
            mime_type: mime,
            base64_data: None,
        });
    }
    out
}

pub(crate) fn extract_screen_cell_receipts(raw: Option<&Value>) -> Vec<String> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .take(16)
        .filter_map(|entry| {
            if let Some(obj) = entry.as_object() {
                let parts: Vec<&str> = [
                    non_empty_str_any(obj, &["action", "op", "method"]),
                    non_empty_str_any(obj, &["target", "summary", "surface"]),
                    non_empty_str_any(obj, &["verdict", "status", "outcome"]),
                ]
                .into_iter()
                .flatten()
                .collect();
                (!parts.is_empty()).then(|| parts.join(" · "))
            } else {
                entry
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            }
        })
        .collect()
}

pub(crate) fn extract_screen_cell_error(obj: &Map<String, Value>) -> Option<String> {
    obj.get("error")
        .and_then(Value::as_object)
        .and_then(|e| non_empty_str_any(e, &["message"]))
        .or_else(|| non_empty_str_any(obj, &["error"]))
        .map(ToOwned::to_owned)
}

pub(crate) fn compact_output_meta_summary(meta: Option<&Map<String, Value>>) -> Option<String> {
    let meta = meta?;
    meta.get("settle")
        .and_then(Value::as_object)
        .and_then(|s| non_empty_str_any(s, &["reason"]))
        .or_else(|| {
            meta.get("htmlRender")
                .and_then(Value::as_object)
                .and_then(|h| non_empty_str_any(h, &["title"]))
        })
        .or_else(|| {
            meta.get("screenRun")
                .and_then(Value::as_object)
                .and_then(|s| non_empty_str_any(s, &["title"]))
        })
        .or_else(|| {
            meta.get("artifact")
                .and_then(Value::as_object)
                .and_then(|a| non_empty_str_any(a, &["title"]))
        })
        .or_else(|| {
            meta.get("goatMcpApp")
                .or_else(|| meta.get("mcpApp"))
                .and_then(Value::as_object)
                .and_then(|app| non_empty_str_any(app, &["tool"]))
        })
        .map(ToOwned::to_owned)
}

pub(crate) fn parse_web_search_results(
    raw: Option<&Value>,
) -> (Vec<SearchResultEntry>, Option<String>, Vec<ToolOutputLink>) {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return (Vec::new(), None, Vec::new());
    };
    let (mut results, mut blocks, mut links) = (Vec::new(), Vec::new(), Vec::new());

    for entry in arr.iter().take(MAX_SEARCH_RESULTS) {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let title = non_empty_str_any(obj, &["title"]).map(ToOwned::to_owned);
        let url = non_empty_str_any(obj, &["url"]).map(ToOwned::to_owned);
        let snippet = non_empty_str_any(obj, &["snippet"]).map(ToOwned::to_owned);
        if title.is_none() && url.is_none() && snippet.is_none() {
            continue;
        }
        if let Some(ref u) = url
            && links.len() < MAX_OUTPUT_LINKS
        {
            links.push(ToolOutputLink {
                uri: u.clone(),
                name: title.clone().unwrap_or_else(|| u.clone()),
            });
        }
        let mut lines = Vec::new();
        if let Some(first) = title.as_deref().or(url.as_deref()) {
            lines.push(first);
        }
        if title.is_some()
            && let Some(u) = url.as_deref()
        {
            lines.push(u);
        }
        if let Some(s) = snippet.as_deref() {
            lines.push(s);
        }
        if !lines.is_empty() {
            blocks.push(lines.join("\n"));
        }
        results.push(SearchResultEntry {
            kind: SearchResultKind::Web,
            title,
            url,
            snippet,
            file_name: None,
            line: None,
            column: None,
            preview: None,
        });
    }
    (
        results,
        (!blocks.is_empty()).then(|| blocks.join("\n\n")),
        links,
    )
}

pub(crate) fn parse_file_search_results(
    raw: Option<&Value>,
) -> (Vec<SearchResultEntry>, Option<String>) {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return (Vec::new(), None);
    };
    type FileSearchMatch = (Option<i32>, Option<i32>, Option<String>);
    let mut results = Vec::new();
    let mut file_order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, Vec<FileSearchMatch>> = BTreeMap::new();

    for entry in arr.iter().take(MAX_SEARCH_RESULTS) {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(file_name) = non_empty_str_any(obj, &["fileName", "file_name", "path"]) else {
            continue;
        };
        let line = i32_opt_any(obj, &["line"]);
        let column = i32_opt_any(obj, &["column"]);
        let preview = obj
            .get("preview")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        results.push(SearchResultEntry {
            kind: SearchResultKind::File,
            title: None,
            url: None,
            snippet: None,
            file_name: Some(file_name.to_owned()),
            line,
            column,
            preview: preview.clone(),
        });
        if !grouped.contains_key(file_name) {
            file_order.push(file_name.to_owned());
        }
        grouped
            .entry(file_name.to_owned())
            .or_default()
            .push((line, column, preview));
    }
    if results.is_empty() {
        return (Vec::new(), None);
    }

    let group_lines: Vec<Vec<String>> = file_order
        .into_iter()
        .map(|file| {
            let mut lines = vec![file.clone()];
            if let Some(matches) = grouped.get(&file) {
                for (line, col, preview) in matches {
                    let p = preview.as_deref().unwrap_or("").trim_end();
                    if let Some(l) = line {
                        let pos = col.map_or_else(|| format!("{l}"), |c| format!("{l}:{c}"));
                        lines.push(format!("{pos}: {p}").trim_end().to_owned());
                    } else if !p.trim().is_empty() {
                        lines.push(p.to_owned());
                    }
                }
            }
            lines
        })
        .collect();

    let formatted = if group_lines.iter().all(|g| g.len() == 1) {
        group_lines
            .iter()
            .filter_map(|g| g.first().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        group_lines
            .iter()
            .map(|g| g.join("\n"))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    (results, (!formatted.trim().is_empty()).then_some(formatted))
}
