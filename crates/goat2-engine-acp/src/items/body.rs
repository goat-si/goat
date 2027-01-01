use std::path::Path;

use goat2_contracts::{FileChangeDetail, TurnItemBody, TurnItemStatus, WebSearchResult};
use goat2_engine_api::tool_media;
use serde_json::{Value, json};

use super::diff::{
    EDIT_NEW_KEYS, EDIT_OLD_KEYS, FILE_CHANGE_PATCH_MAX_BYTES, build_unified_diff_section,
    build_unified_hunks, diff_header_path, git_patch_hunks, hunk_line_counts, line_counts,
    raw_input_start_line, raw_input_str, split_diff_lines,
};
use super::tool_text::{
    command_exit_code, final_output_text, tool_command, tool_output_text, tool_path,
};
use super::{ToolItemType, ToolState, item_type_for_kind};
use crate::wire::text_field;

/// The start of the id [super::TurnProjector] gives the tool state of a context compaction (v1
/// `acp-compaction:<id>`, runtimeModel.ts:1459). Its name is the driver. An agent's own ids are
/// trimmed ([text_field]), so the leading space keeps every tool call of an agent from being taken
/// for one, and from skipping the rules for tool output that way.
pub(super) const COMPACTION_TOOL_PREFIX: &str = " acp-compaction:";

/// The finished body for a tool call. It carries the tool's final output as reported (owner
/// 2026-12-01: the store keeps it in a blob); [TurnProjector](super::TurnProjector) redacts it and
/// keeps it whole or omits it ([TOOL_OUTPUT_READ_MAX_BYTES](super::TOOL_OUTPUT_READ_MAX_BYTES))
/// before it leaves the driver.
pub fn tool_body(state: &ToolState) -> TurnItemBody {
    if state.tool_call_id.starts_with(COMPACTION_TOOL_PREFIX) {
        return TurnItemBody::Compaction {
            driver: state.name.clone(),
            summary: tool_output_text(state),
            before_token_count: None,
            after_token_count: None,
        };
    }
    if state.is_screen {
        let existing_meta = if state.is_terminal() {
            state
                .raw_output
                .as_ref()
                .or(state.content.as_ref())
                .map(crate::mcp_tool::mcp_output)
                .and_then(|out| goat2_contracts::tool_output::compact_tool_output(Some(&out)))
                .and_then(|m| m.screen_run)
                .and_then(|sr| goat2_contracts::sanitize_screen_run_meta(&sr))
        } else {
            None
        };
        let safe_title = state
            .cell_title
            .as_deref()
            .and_then(|t| goat2_contracts::validate_safe_cell_title_str(Some(t)))
            .or_else(|| existing_meta.as_ref().and_then(|m| m.title.clone()));
        let merged_meta = match (existing_meta, safe_title) {
            (Some(mut meta), title) => {
                if title.is_some() {
                    meta.title = title;
                }
                goat2_contracts::sanitize_screen_run_meta(&meta)
            }
            (None, Some(title)) => Some(goat2_contracts::ScreenRunMeta {
                title: Some(title),
                ..Default::default()
            }),
            (None, None) => None,
        };
        let tool_summary = merged_meta
            .as_ref()
            .and_then(goat2_contracts::format_screen_run_summary);
        let output_meta = merged_meta.map(|sr| {
            Box::new(goat2_contracts::CompactToolOutput {
                screen_run: Some(sr),
                ..Default::default()
            })
        });
        return TurnItemBody::DynamicTool {
            tool_name: Some("goat_screen_run".into()),
            input: Value::Null,
            output: None,
            output_omitted: None,
            tool_summary,
            output_meta,
        };
    }
    let has_output = tool_output_text(state).is_some() || state.raw_output.is_some();
    if state.is_unresolved_goat_call {
        // A goat_call whose target is unknown could be screen.run: keep nothing it carried (as
        // for a screen call) and name it for what it is.
        return TurnItemBody::DynamicTool {
            tool_name: Some("goat_call".into()),
            input: Value::Null,
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        };
    }
    if state.is_code_run {
        let output = state
            .raw_output
            .as_ref()
            .or(state.content.as_ref())
            .map(crate::mcp_tool::mcp_output)
            .filter(|v| !v.is_null());
        let output_meta = if state.is_terminal() {
            goat2_contracts::tool_output::compact_tool_output(output.as_ref())
        } else {
            None
        };
        let fallback_args = crate::mcp_tool::fallback_mcp_call(state).map(|c| c.arguments);
        let raw_input_source = fallback_args
            .as_ref()
            .or(state.raw_input.as_ref())
            .unwrap_or(&Value::Null);
        let mut sanitized_input = goat2_contracts::sanitize_code_run_input(raw_input_source);
        if let Some(title) = state
            .cell_title
            .as_deref()
            .and_then(|t| goat2_contracts::validate_safe_cell_title_str(Some(t)))
            && let Some(obj) = sanitized_input.as_object_mut()
            && !obj.contains_key("title")
        {
            obj.insert("title".into(), Value::String(title));
        }
        let safe_title = sanitized_input.get("title").and_then(Value::as_str);
        let tool_summary = output_meta.as_deref().and_then(|meta| {
            let calls = meta.inner_calls.as_deref()?;
            let total = meta
                .inner_calls_total
                .as_ref()
                .and_then(|n| n.as_u64())
                .and_then(|n| u32::try_from(n).ok());
            goat2_contracts::format_code_run_summary(calls, total, safe_title)
        });
        return TurnItemBody::DynamicTool {
            tool_name: Some("goat_run".into()),
            input: sanitized_input,
            output_omitted: (output.is_none() && has_output).then_some(true),
            output,
            tool_summary,
            output_meta,
        };
    }
    // An MCP call is an MCP row whatever its ACP kind (Antigravity's call_mcp_tool is an execute
    // call; v1 adapter.ts:2756 checks the MCP identity before the kind). It keeps only its
    // goat_call target and, once finished, the compact metadata of its output (crate::mcp_tool).
    if let Some(call) = crate::mcp_tool::mcp_call(state) {
        let output = state
            .raw_output
            .as_ref()
            .or(state.content.as_ref())
            .map(crate::mcp_tool::mcp_output)
            .filter(|v| !v.is_null());
        return TurnItemBody::DynamicTool {
            tool_name: Some(call.tool_name()),
            input: if goat2_contracts::is_vault_call(Some(&call.tool), &call.arguments) {
                Value::from(goat2_contracts::VAULT_STORE_REDACTED)
            } else {
                crate::mcp_tool::goat_call_target(&call)
            },
            output_omitted: (output.is_none() && has_output).then_some(true),
            output,
            tool_summary: None,
            output_meta: crate::mcp_tool::output_meta(state),
        };
    }
    match item_type_for_kind(state.kind.as_deref()) {
        ToolItemType::CommandExecution => {
            let output = final_output_text(state);
            let exit_code = state
                .is_terminal()
                .then(|| command_exit_code(state.raw_output.as_ref()))
                .flatten();
            TurnItemBody::CommandExecution {
                input: tool_command(state)
                    .or_else(|| state.title.clone())
                    .unwrap_or_else(|| "command".to_owned()),
                command_actions: None,
                output_omitted: (output.is_none() && has_output).then_some(true),
                output,
                output_indicates_failure: (state.status.as_deref() == Some("failed")
                    || exit_code.is_some_and(|code| code != 0))
                .then_some(true),
                exit_code,
            }
        }
        ToolItemType::FileChange => {
            let mut additions = 0;
            let mut deletions = 0;
            let mut counted = true;
            let mut changes = Vec::new();
            let mut sections: Vec<String> = Vec::new();
            let mut has_content_diff = false;
            if let Some(Value::Array(content)) = &state.content {
                for entry in content {
                    if entry.get("type").and_then(Value::as_str) != Some("diff") {
                        continue;
                    }
                    has_content_diff = true;
                    // Compact hunks (ACP V2 `patch: {format: "git_patch"}`; Antigravity's
                    // oversized-diff compaction, v1 #4040) stand for the whole file's diff.
                    if let Some(hunks) = git_patch_hunks(entry) {
                        let path = text_field(entry, "path").unwrap_or_default();
                        let (a, d) = hunk_line_counts(hunks);
                        additions += a;
                        deletions += d;
                        let section_path = if path.is_empty() {
                            tool_path(state).unwrap_or_else(|| "file".to_owned())
                        } else {
                            path.clone()
                        };
                        let a_path = diff_header_path("a/", &section_path);
                        let b_path = diff_header_path("b/", &section_path);
                        sections.push(format!(
                            "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{hunks}"
                        ));
                        if !path.is_empty() {
                            changes.push(FileChangeDetail {
                                operation: "modify".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                        continue;
                    }
                    let path = text_field(entry, "path").unwrap_or_default();
                    let old = entry.get("oldText").and_then(Value::as_str);
                    let new = entry.get("newText").and_then(Value::as_str).unwrap_or("");
                    match line_counts(old.unwrap_or(""), new) {
                        Some((a, d)) => {
                            additions += a;
                            deletions += d;
                        }
                        None => counted = false,
                    }
                    let operation = match (state.kind.as_deref(), old) {
                        (Some("delete"), _) => "delete",
                        (Some("move"), _) => "move",
                        (_, None) => "add",
                        _ => "modify",
                    };
                    let section_path = if path.is_empty() {
                        tool_path(state).unwrap_or_else(|| "file".to_owned())
                    } else {
                        path.clone()
                    };
                    if let Some(section) =
                        build_unified_diff_section(&section_path, operation, old, new, 1)
                    {
                        sections.push(section);
                    }
                    if !path.is_empty() {
                        changes.push(FileChangeDetail {
                            operation: operation.to_owned(),
                            path,
                            old_path: None,
                            file_type: None,
                            mime_type: None,
                        });
                    }
                }
            }
            if !has_content_diff && let Some(input) = state.raw_input.as_ref() {
                let raw_path = [
                    "Path",
                    "path",
                    "TargetFile",
                    "file_path",
                    "filePath",
                    "filename",
                ]
                .iter()
                .find_map(|key| text_field(input, key))
                .or_else(|| tool_path(state));
                let display_path = raw_path.as_deref().unwrap_or("file");

                if let Some(chunks) = input
                    .get("ReplacementChunks")
                    .or_else(|| input.get("replacement_chunks"))
                    .and_then(Value::as_array)
                    && !chunks.is_empty()
                {
                    let mut parsed_chunks: Vec<(usize, &str, &str)> = Vec::new();
                    for chunk in chunks {
                        let old = raw_input_str(chunk, EDIT_OLD_KEYS);
                        let new = raw_input_str(chunk, EDIT_NEW_KEYS);
                        if old.is_none() && new.is_none() {
                            continue;
                        }
                        let old_text = old.unwrap_or("");
                        let new_text = new.unwrap_or("");
                        if old_text == new_text {
                            continue;
                        }
                        parsed_chunks.push((raw_input_start_line(chunk), old_text, new_text));
                    }
                    // Sort chunks by old-file start line (stable for equal/missing lines) and
                    // accumulate the running line delta so subsequent hunks number their new side
                    // accurately.
                    parsed_chunks.sort_by_key(|(start, _, _)| *start);
                    let mut file_hunks = Vec::new();
                    let mut line_delta: isize = 0;
                    for (old_start, old_text, new_text) in parsed_chunks {
                        match line_counts(old_text, new_text) {
                            Some((a, d)) => {
                                additions += a;
                                deletions += d;
                            }
                            None => counted = false,
                        }
                        let new_start =
                            usize::try_from((old_start as isize).saturating_add(line_delta))
                                .unwrap_or(1)
                                .max(1);
                        if let Some(hunks) =
                            build_unified_hunks(old_text, new_text, old_start, new_start)
                        {
                            file_hunks.push(hunks);
                        }
                        let old_len = split_diff_lines(old_text).len() as isize;
                        let new_len = split_diff_lines(new_text).len() as isize;
                        line_delta = line_delta.saturating_add(new_len - old_len);
                    }
                    if !file_hunks.is_empty() {
                        let a_path = diff_header_path("a/", display_path);
                        let b_path = diff_header_path("b/", display_path);
                        sections.push(format!(
                            "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{}",
                            file_hunks.join("\n")
                        ));
                        if let Some(path) = raw_path {
                            changes.push(FileChangeDetail {
                                operation: "modify".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                    }
                } else {
                    let old = raw_input_str(input, EDIT_OLD_KEYS);
                    let new = raw_input_str(input, EDIT_NEW_KEYS);
                    if old.is_some() || new.is_some() {
                        let old_text = old.unwrap_or("");
                        let new_text = new.unwrap_or("");
                        if old_text != new_text {
                            match line_counts(old_text, new_text) {
                                Some((a, d)) => {
                                    additions += a;
                                    deletions += d;
                                }
                                None => counted = false,
                            }
                            let operation = match state.kind.as_deref() {
                                Some("delete") if new_text.is_empty() => "delete",
                                Some("move") => "move",
                                _ => "modify",
                            };
                            if let Some(section) = build_unified_diff_section(
                                display_path,
                                operation,
                                Some(old_text),
                                new_text,
                                raw_input_start_line(input),
                            ) {
                                sections.push(section);
                            }
                            if let Some(path) = raw_path {
                                changes.push(FileChangeDetail {
                                    operation: operation.to_owned(),
                                    path,
                                    old_path: None,
                                    file_type: None,
                                    mime_type: None,
                                });
                            }
                        }
                    } else if let Some(content) = raw_input_str(
                        input,
                        &["Content", "CodeContent", "content", "new_content", "text"],
                    ) {
                        match line_counts("", content) {
                            Some((a, d)) => {
                                additions += a;
                                deletions += d;
                            }
                            None => counted = false,
                        }
                        if let Some(section) =
                            build_unified_diff_section(display_path, "add", None, content, 1)
                        {
                            sections.push(section);
                        }
                        if let Some(path) = raw_path {
                            changes.push(FileChangeDetail {
                                operation: "add".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                    }
                }
            }
            let (patch, patch_omitted) = if sections.is_empty() {
                (None, None)
            } else {
                let raw_patch = sections.join("\n");
                // Fast-path cap here; `TurnProjector::scrubbed_body` runs session exact needles
                // before the shared credential ruleset and re-checks `FILE_CHANGE_PATCH_MAX_BYTES`.
                if raw_patch.len() <= FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                    (Some(raw_patch), None)
                } else {
                    (None, Some(true))
                }
            };
            TurnItemBody::FileChange {
                file_name: tool_path(state)
                    .or_else(|| changes.first().map(|c| c.path.clone()))
                    .or_else(|| state.title.clone())
                    .unwrap_or_else(|| "file".to_owned()),
                additions: (counted && !changes.is_empty()).then_some(additions),
                deletions: (counted && !changes.is_empty()).then_some(deletions),
                diff_str: None,
                patch,
                patch_omitted,
                changes: (!changes.is_empty()).then_some(changes),
            }
        }
        ToolItemType::WebSearch => {
            let input = state.raw_input.clone().unwrap_or(Value::Null);
            let query = ["query", "search_query", "q", "url", "pattern"]
                .iter()
                .find_map(|key| text_field(&input, key))
                .or_else(|| state.title.clone());
            let mut results = Vec::new();
            if let Some(text) = tool_output_text(state) {
                for word in text.split_whitespace() {
                    if (word.starts_with("http://") || word.starts_with("https://"))
                        && results.len() < 20
                    {
                        let url = word.trim_end_matches(['.', ',', ';', ':', ')', ']']);
                        if !results
                            .iter()
                            .any(|r: &WebSearchResult| r.url.as_deref() == Some(url))
                        {
                            results.push(WebSearchResult {
                                title: None,
                                url: Some(url.to_owned()),
                                snippet: None,
                            });
                        }
                    }
                }
            }
            TurnItemBody::WebSearch {
                patterns: query.map(|q| vec![q]),
                results: (!results.is_empty()).then_some(results),
            }
        }
        ToolItemType::DynamicTool => {
            // The text when there is one, else the raw value v1 stored (adapter.ts:1722-1766).
            let output = final_output_text(state)
                .map(Value::String)
                .or_else(|| state.raw_output.clone().filter(|v| !v.is_null()));
            TurnItemBody::DynamicTool {
                tool_name: state.name.clone().or_else(|| state.title.clone()),
                input: state.raw_input.clone().unwrap_or_else(|| json!({})),
                output_omitted: (output.is_none() && has_output).then_some(true),
                output,
                tool_summary: None,
                output_meta: None,
            }
        }
    }
}

/// Most image blocks one tool row's output holds (the host's `MAX_TOOL_OUTPUT_IMAGES_PER_ITEM`).
#[cfg(test)]
pub(super) const MAX_TOOL_ROW_IMAGES: usize = tool_media::MAX_IMAGES;

/// The finished row's output with images after its text (goat2-engine-api
/// `tool_media::append_tool_images`, the shapes the host's tool image intake and clients read).
pub(super) fn append_tool_images(body: &mut TurnItemBody, images: Vec<Value>) {
    tool_media::append_tool_images(body, images);
}

/// Drops a text that only says that Aside read the image the row shows: "Read image file [image/png]", then
/// "[image image/png]".
pub(super) fn drop_read_note(body: &mut TurnItemBody) {
    let is_note = |line: &str| {
        ["Read image file [", "[image "].iter().any(|start| {
            let kind = line
                .strip_prefix(start)
                .and_then(|line| line.strip_suffix(']'));
            kind.is_some_and(|kind| kind.starts_with("image/") && !kind.contains([' ', ']']))
        })
    };
    if let TurnItemBody::DynamicTool { output, .. } = body
        && let Some(Value::String(text)) = output
        && text.lines().all(is_note)
    {
        *output = None;
    }
}

/// Image blocks a finished tool's result holds inline that its row would drop (lane ENG-MEDIA):
/// an ACP image content block (`{"type": "content", "content": {"type": "image", ...}}`; GOAT 1
/// showed it as `[ACP image (...)]` text, runtimeModel.ts:358-361) and an MCP image block in
/// `rawOutput` (a block list or an MCP result's `content`), as the Codex block, each image once,
/// at most [tool_media::MAX_IMAGES] and the row's base64 for [tool_media::MAX_TOTAL_BYTES].
pub fn inline_result_images(state: &ToolState) -> Vec<Value> {
    let max_chars = (tool_media::MAX_TOTAL_BYTES as usize).div_ceil(3) * 4;
    let mut images: Vec<Value> = Vec::new();
    let mut chars = 0usize;
    let mut push = |block: Option<Value>| {
        let Some(block) = block else { return };
        let len = block["data"].as_str().map_or(0, str::len);
        if images.len() >= tool_media::MAX_IMAGES
            || chars.saturating_add(len) > max_chars
            || images.iter().any(|kept| kept["data"] == block["data"])
        {
            return;
        }
        chars += len;
        images.push(block);
    };
    if let Some(Value::Array(content)) = &state.content {
        for entry in content {
            if entry.get("type").and_then(Value::as_str) == Some("content") {
                push(
                    entry
                        .get("content")
                        .and_then(tool_media::inline_image_block),
                );
            }
        }
    }
    let raw_blocks = match &state.raw_output {
        Some(Value::Array(blocks)) => Some(blocks),
        Some(Value::Object(map)) => map.get("content").and_then(Value::as_array),
        _ => None,
    };
    for block in raw_blocks.into_iter().flatten() {
        push(tool_media::inline_image_block(block));
    }
    images
}

/// The image a finished `read` row names in the thread's workspace (lane ENG-MEDIA): agents such
/// as Copilot answer a read of an image with text only (`Viewed image file successfully.`) and
/// name the file in `locations` or `rawInput`. Read with goat2-engine-api
/// `tool_media::image_block_below` (only below the workspace, `written` or its `canonical` form
/// pinned when the session started, link-free, one link, at most 10 MiB, sniffed), as GOAT 1
/// showed a workspace image a read row named (`viewedImagePath`,
/// packages/provider-acp/src/server/subagentTranscript.ts:183-198).
pub fn workspace_read_image(
    state: &ToolState,
    written: &Path,
    root: &tool_media::PinnedRoot,
) -> Option<Value> {
    if state.kind.as_deref() != Some("read") || state.status.as_deref() != Some("completed") {
        return None;
    }
    let mut paths: Vec<String> = Vec::new();
    if let Some(Value::Array(locations)) = &state.locations {
        paths.extend(
            locations
                .iter()
                .take(4)
                .filter_map(|location| text_field(location, "path")),
        );
    }
    if let Some(input) = &state.raw_input {
        for key in [
            "path",
            "file_path",
            "filePath",
            "absolute_path",
            "absolutePath",
        ] {
            if let Some(path) = text_field(input, key) {
                paths.push(path);
            }
        }
    }
    let mut tried: Vec<&str> = Vec::new();
    for path in &paths {
        if tried.contains(&path.as_str()) {
            continue;
        }
        tried.push(path);
        if let Some((block, _)) =
            tool_media::image_block_below(written, root, path, tool_media::MAX_IMAGE_BYTES)
        {
            return Some(block);
        }
    }
    None
}

/// The body of a tool shown running: [tool_body] without the output it reported so far (output
/// text blocks and `rawOutput`), so the started item carries no output (EngineEvent::ItemStarted).
/// Diffs stay: for an edit they are the change itself, as v1's running row shows it.
pub fn started_tool_body(state: &ToolState) -> TurnItemBody {
    let mut state = state.clone();
    state.raw_output = None;
    if let Some(Value::Array(content)) = &mut state.content {
        content.retain(|entry| entry.get("type").and_then(Value::as_str) != Some("content"));
    }
    let mut body = tool_body(&state);
    // Content left after that (diffs, terminal references) is no output of a running row.
    match &mut body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => {
            *output = None;
            *output_omitted = None;
        }
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } => {
            *output = None;
            *output_omitted = None;
        }
        _ => {}
    }
    body
}

pub(super) fn tool_status(state: &ToolState, turn_end: Option<TurnItemStatus>) -> TurnItemStatus {
    match state.status.as_deref() {
        Some("completed") => TurnItemStatus::Completed,
        Some("failed") => TurnItemStatus::Failed,
        _ => turn_end.unwrap_or(TurnItemStatus::Running),
    }
}
