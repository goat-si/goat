//! Tool payload bounds and session update normalization (v1 `sanitizeToolValue` and
//! `normalizeAntigravitySessionUpdate`): bounded text and diffs, unread content and screen tool updates.

use serde_json::{Map, Value, json};

use crate::policy::{ACP_RAW_INPUT_PATH_KEYS, ChangedPaths, changed_paths_of_tool_call};

use super::{
    NEW_FILE_DIFF_TEXT_LIMIT, OVERSIZED_DIFF_INPUT_LIMIT, PROXIED_MCP_TITLE, TOOL_TEXT_LIMIT,
    TOOL_TEXT_TRUNCATED, bound_command_line, bound_command_text, bound_text, char_len,
    inject_auto_review_meta, parse_auto_review, str_at,
};

pub(super) struct Budget {
    nodes: i64,
    text: i64,
}

pub(super) const COMMAND_LINE_FIELDS: [&str; 4] =
    ["CommandLine", "command_line", "commandLine", "command"];
pub(super) const COMMAND_TEXT_FIELDS: [&str; 5] = [
    "aggregatedOutput",
    "combinedOutput",
    "combined_output",
    "output",
    "text",
];

/// v1 `sanitizeToolValue` (:340-394): bounded depth, node and text budget; no image bytes.
pub(super) fn sanitize_value(
    value: &Value,
    budget: &mut Budget,
    depth: usize,
    field: Option<&str>,
) -> Option<Value> {
    sanitize_value_with_limit(value, budget, depth, field, TOOL_TEXT_LIMIT)
}

pub(super) fn sanitize_value_with_limit(
    value: &Value,
    budget: &mut Budget,
    depth: usize,
    field: Option<&str>,
    max_text_limit: usize,
) -> Option<Value> {
    if depth > 12 {
        return None;
    }
    let nodes = budget.nodes;
    budget.nodes -= 1;
    if nodes <= 0 {
        return None;
    }
    match value {
        Value::String(text) => {
            if text
                .get(..11)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
                || budget.text <= 0
            {
                return None;
            }
            let limit = max_text_limit.min(budget.text as usize);
            let bounded = match field {
                Some(f) if COMMAND_LINE_FIELDS.contains(&f) => bound_command_line(text, limit),
                Some(f) if COMMAND_TEXT_FIELDS.contains(&f) => bound_command_text(text, limit),
                _ => bound_text(text, limit),
            };
            budget.text -= char_len(&bounded) as i64;
            Some(Value::String(bounded))
        }
        Value::Array(entries) => {
            let mut out = Vec::new();
            for entry in entries {
                if budget.nodes <= 0 {
                    break;
                }
                if let Some(sanitized) =
                    sanitize_value_with_limit(entry, budget, depth + 1, None, TOOL_TEXT_LIMIT)
                {
                    out.push(sanitized);
                }
            }
            Some(Value::Array(out))
        }
        Value::Object(object) => {
            let mut out = Map::new();
            let is_image = str_at(value, "type") == Some("image");
            let image_mime = str_at(value, "mimeType").is_some_and(|m| m.starts_with("image/"));
            let is_new_file_diff = str_at(value, "type") == Some("diff")
                && object
                    .get("oldText")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty);
            let is_new_file_raw_input = depth == 0
                && [
                    "Target",
                    "target",
                    "TargetContent",
                    "target_content",
                    "ReplacementChunks",
                    "replacement_chunks",
                ]
                .iter()
                .all(|k| object.get(*k).is_none());
            for (key, entry) in object {
                if budget.nodes <= 0 {
                    break;
                }
                if (is_image && (key == "data" || key == "blob"))
                    || (key == "blob" && image_mime)
                    || ((key == "formatted_output" || key == "formattedOutput")
                        && (Some(entry) == object.get("combinedOutput")
                            || Some(entry) == object.get("combined_output")))
                {
                    continue;
                }
                let child_limit = if (is_new_file_diff && key == "newText")
                    || (is_new_file_raw_input
                        && matches!(
                            key.as_str(),
                            "CodeContent" | "Content" | "content" | "new_content"
                        )) {
                    NEW_FILE_DIFF_TEXT_LIMIT
                } else {
                    TOOL_TEXT_LIMIT
                };
                if let Some(sanitized) =
                    sanitize_value_with_limit(entry, budget, depth + 1, Some(key), child_limit)
                {
                    out.insert(key.clone(), sanitized);
                }
            }
            Some(Value::Object(out))
        }
        other => Some(other.clone()),
    }
}

/// v1 `sanitizeAntigravityToolPayload` (:396-398).
pub fn sanitize_tool_payload(payload: &Value) -> Option<Value> {
    sanitize_value(
        payload,
        &mut Budget {
            nodes: 512,
            text: 64_000,
        },
        0,
        None,
    )
}

/// v1 `UNREAD_TOOL_CONTENT` (:482-483).
pub(super) fn unread_tool_content() -> Value {
    json!({"type": "_goat2_unknown", "originalType": "unread", "raw": null})
}

/// v1 `AcpWireSchema.ToolCallContent` decode: the entry still has what its type needs.
pub(super) fn is_tool_call_content(entry: &Value) -> bool {
    match str_at(entry, "type") {
        Some("content") => {
            let Some(block) = entry.get("content") else {
                return false;
            };
            match str_at(block, "type") {
                Some("text") => block.get("text").is_some_and(Value::is_string),
                Some("image" | "audio") => {
                    block.get("data").is_some_and(Value::is_string)
                        && block.get("mimeType").is_some_and(Value::is_string)
                }
                Some("resource_link") => {
                    block.get("uri").is_some_and(Value::is_string)
                        && block.get("name").is_some_and(Value::is_string)
                }
                Some("resource") => block.get("resource").is_some_and(Value::is_object),
                _ => false,
            }
        }
        Some("diff") => {
            entry.get("path").is_some_and(Value::is_string)
                && (entry.get("newText").is_some_and(Value::is_string)
                    || entry
                        .get("patch")
                        .and_then(|patch| patch.get("text"))
                        .is_some_and(Value::is_string))
        }
        Some("terminal") => entry.get("terminalId").is_some_and(Value::is_string),
        _ => false,
    }
}

/// v1 #4041 `isRawInputSnippetMatch`: the diff texts are the edit's own snippet (its
/// Target/Replacement or chunks), whose line numbers a full-file diff would make up.
pub(super) fn is_raw_input_snippet_match(raw_input: Option<&Value>, old: &str, new: &str) -> bool {
    let Some(raw) = raw_input.and_then(Value::as_object) else {
        return false;
    };
    if ["ReplacementChunks", "replacement_chunks"]
        .iter()
        .any(|key| raw.get(*key).is_some_and(|v| !v.is_null()))
    {
        return true;
    }
    ["TargetContent", "target_content", "Target", "target"]
        .iter()
        .any(|key| raw.get(*key).and_then(Value::as_str) == Some(old))
        || [
            "ReplacementContent",
            "replacement_content",
            "Replacement",
            "replacement",
        ]
        .iter()
        .any(|key| raw.get(*key).and_then(Value::as_str) == Some(new))
}

/// v1 #4040/#4041 `compactOversizedAntigravityDiffEntry`: agy sends a large file's full texts
/// before and after an edit; the tool text bound would keep only their tails, so the change is
/// diffed first and the entry becomes compact hunks (ACP V2 `patch`, `git_patch` format).
/// None (the entry is bounded as before) for a new or emptied file, a size change past the
/// limit, a snippet of the raw input, text already cut, hunks past the limit, or when the
/// notification's shared `input_left` budget or the content budget runs out.
pub(super) fn compact_oversized_diff(
    entry: &Value,
    raw_input: Option<&Value>,
    budget: &mut Budget,
    input_left: &mut usize,
) -> Option<Value> {
    if str_at(entry, "type") != Some("diff") || entry.get("patch").is_some() {
        return None;
    }
    let (path, old, new) = (
        str_at(entry, "path")?,
        str_at(entry, "oldText")?,
        str_at(entry, "newText")?,
    );
    let (old_len, new_len, path_len) = (char_len(old), char_len(new), char_len(path));
    if old_len <= TOOL_TEXT_LIMIT && new_len <= TOOL_TEXT_LIMIT {
        return None;
    }
    let input = old.len() + new.len();
    if budget.nodes <= 0
        || path.is_empty()
        || path_len as i64 >= budget.text
        || path_len > TOOL_TEXT_LIMIT
        || old.is_empty()
        || new.is_empty()
        || old_len.abs_diff(new_len) > TOOL_TEXT_LIMIT
        || input > *input_left
        || old.starts_with(TOOL_TEXT_TRUNCATED)
        || new.starts_with(TOOL_TEXT_TRUNCATED)
        || is_raw_input_snippet_match(raw_input, old, new)
    {
        return None;
    }
    *input_left -= input;
    let hunks = crate::items::build_unified_hunks(old, new, 1, 1)?;
    let hunks_len = char_len(&hunks);
    if hunks_len > TOOL_TEXT_LIMIT || (path_len + hunks_len) as i64 > budget.text {
        return None;
    }
    budget.nodes -= 1;
    budget.text -= (path_len + hunks_len) as i64;
    Some(json!({
        "type": "diff",
        "path": path,
        "changes": [{"operation": "modify", "path": path}],
        "patch": {"format": "git_patch", "text": hunks},
    }))
}

/// v1 `namesSamePaths` (:485-496).
pub(super) fn names_same_paths(sent: &[Value], kept: &[Value]) -> bool {
    let sent = changed_paths_of_tool_call(&json!({"content": sent}));
    let kept = changed_paths_of_tool_call(&json!({"content": kept}));
    match (sent, kept) {
        (ChangedPaths::Unknown, ChangedPaths::Unknown) => true,
        (ChangedPaths::Known(a), ChangedPaths::Known(b)) => a == b,
        _ => false,
    }
}

/// v1 `withSentRawInputPaths` (:498-508).
pub(super) fn with_sent_raw_input_paths(sent: &Value, bounded: Option<Value>) -> Option<Value> {
    let (Some(sent), Some(Value::Object(mut out))) = (sent.as_object(), bounded.clone()) else {
        return bounded;
    };
    for key in ACP_RAW_INPUT_PATH_KEYS {
        let Some(path) = sent.get(key).filter(|p| !p.is_null()) else {
            continue;
        };
        if out.get(key) == Some(path) {
            continue;
        }
        let kept = match path.as_str() {
            Some(text) if char_len(text) <= TOOL_TEXT_LIMIT => text.to_owned(),
            _ => String::new(),
        };
        out.insert(key.to_owned(), Value::String(kept));
    }
    Some(Value::Object(out))
}

pub(super) fn is_tool_update(update: &Value) -> bool {
    matches!(
        str_at(update, "sessionUpdate"),
        Some("tool_call" | "tool_call_update")
    )
}

pub(super) fn is_non_mcp_tool_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("execute" | "edit" | "delete" | "read" | "search" | "fetch" | "move" | "think")
    )
}

pub(super) fn has_shell_command_input(raw_input: Option<&Value>) -> bool {
    raw_input.and_then(Value::as_object).is_some_and(|input| {
        [
            "CommandLine",
            "command_line",
            "commandLine",
            "command",
            "cmd",
        ]
        .iter()
        .any(|key| input.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// agy's lazy MCP proxy (`call_mcp_tool`): named `call_mcp_tool` or titled `MCP Tool <ToolName>`,
/// with `rawInput` naming the server and tool as strings (`ServerName`, `ToolName`) and no shell
/// command, whatever `kind` agy gives it.
pub(super) fn is_structured_mcp_proxy(update: &Map<String, Value>) -> bool {
    let raw_input = update.get("rawInput").filter(|v| !v.is_null());
    let Some(input) = raw_input.and_then(Value::as_object) else {
        return false;
    };
    let (Some(Value::String(_)), Some(Value::String(tool))) =
        (input.get("ServerName"), input.get("ToolName"))
    else {
        return false;
    };
    let named = update.get("name").and_then(Value::as_str) == Some("call_mcp_tool");
    let titled = update
        .get("title")
        .and_then(Value::as_str)
        .and_then(|title| PROXIED_MCP_TITLE.captures(title.trim()))
        .is_some_and(|c| &c["tool"] == tool.as_str());
    (named || titled) && !has_shell_command_input(raw_input)
}

/// Strict GOAT screen MCP classifier for `normalize_session_update`: only matches canonical
/// `goat_screen_run` / `screen.run` tool names or structured GOAT proxy/dispatcher payloads,
/// never free-text shell titles that merely mention `goat_screen_run`.
pub(super) fn is_strict_screen_tool_update(
    name: Option<&str>,
    title: Option<&str>,
    raw_input: Option<&Value>,
) -> bool {
    fn canonical_token(raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let inner = if let Some(rest) = trimmed
            .strip_prefix("Running ")
            .or_else(|| trimmed.strip_prefix("Ran "))
        {
            rest.trim()
        } else if let Some(rest) = trimmed
            .strip_prefix("Run ")
            .or_else(|| trimmed.strip_prefix("MCP Tool: "))
            .or_else(|| trimmed.strip_prefix("MCP Tool "))
        {
            let rest = rest.trim();
            rest.strip_suffix('?').unwrap_or(rest)
        } else {
            trimmed
        };
        let inner = inner
            .strip_suffix(" (goat MCP Server)")
            .unwrap_or(inner)
            .trim();
        if inner.is_empty() || inner.chars().any(char::is_whitespace) {
            return None;
        }
        let inner = inner
            .get(..12)
            .filter(|prefix| prefix.eq_ignore_ascii_case("default_api:"))
            .map_or(inner, |_| &inner[12..]);
        (!inner.is_empty()).then_some(inner)
    }

    fn is_direct_screen(raw: &str) -> bool {
        canonical_token(raw).is_some_and(|id| {
            matches!(
                id,
                "goat_screen_run"
                    | "goat__goat_screen_run"
                    | "mcp__goat__goat_screen_run"
                    | "mcp_goat_goat_screen_run"
                    | "goat/goat_screen_run"
                    | "goat.goat_screen_run"
                    | "goat:goat_screen_run"
                    | "@goat/goat_screen_run"
            ) || id.eq_ignore_ascii_case("screen.run")
                || id.eq_ignore_ascii_case("mcp__goat__screen.run")
                || id.eq_ignore_ascii_case("mcp_goat_screen.run")
        })
    }

    fn is_dispatcher_or_proxy(raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed == "MCP Tool"
            || trimmed.starts_with("MCP Tool ")
            || trimmed.starts_with("MCP Tool:")
        {
            return true;
        }
        canonical_token(trimmed).is_some_and(|id| {
            matches!(
                id,
                "goat_call"
                    | "goat__goat_call"
                    | "mcp__goat__goat_call"
                    | "mcp_goat_goat_call"
                    | "goat/goat_call"
                    | "goat.goat_call"
                    | "goat:goat_call"
                    | "@goat/goat_call"
                    | "use_tool"
                    | "call_mcp_tool"
            )
        })
    }

    let input_obj = raw_input.and_then(Value::as_object);
    if let Some(obj) = input_obj
        && [obj.get("server"), obj.get("ServerName")]
            .iter()
            .flatten()
            .any(|v| v.as_str() != Some("goat"))
    {
        return false;
    }
    if [name, title].into_iter().flatten().any(is_direct_screen) {
        return true;
    }
    let Some(raw_input) = raw_input.filter(|v| !v.is_null()) else {
        return false;
    };
    let has_proxy_or_dispatcher = [name, title]
        .into_iter()
        .flatten()
        .any(is_dispatcher_or_proxy);
    let has_goat_server = input_obj.is_some_and(|obj| {
        obj.get("server").and_then(Value::as_str) == Some("goat")
            || obj.get("ServerName").and_then(Value::as_str) == Some("goat")
    });
    if !has_proxy_or_dispatcher && !has_goat_server {
        return false;
    }
    [name, title]
        .into_iter()
        .any(|candidate| goat2_contracts::is_screen_tool_call(candidate, raw_input))
}

/// v1 `normalizeAntigravitySessionUpdate` (:510-549): bound tool payloads; content the bounds cut
/// is marked unread so its paths count as unknown.
pub fn normalize_session_update(mut params: Value) -> Value {
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return params;
    };
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return params;
    }
    // Detect before the payload budget can discard the path or wrapper identity.
    // Never rewrite shell/non-MCP tool kinds (`execute`, `edit`, `read`, etc.) or command
    // payloads into `goat_run` or `goat_screen_run`.
    let kind = update.get("kind").and_then(Value::as_str);
    let raw_input_opt = update.get("rawInput").filter(|v| !v.is_null());
    // agy reports its lazy `call_mcp_tool` proxy with `kind: "execute"`; its structured
    // ServerName/ToolName input still names an MCP tool, so it is classified here too.
    if (!is_non_mcp_tool_kind(kind) || is_structured_mcp_proxy(update))
        && !has_shell_command_input(raw_input_opt)
    {
        let name = update.get("name").and_then(Value::as_str);
        let title = update.get("title").and_then(Value::as_str);
        let raw_input_for_code_run = raw_input_opt.unwrap_or(&Value::Null);
        let is_code_run = [name, title].into_iter().any(|candidate| {
            goat2_contracts::is_code_run_tool_call(candidate, raw_input_for_code_run)
        });
        let is_screen = !is_code_run && is_strict_screen_tool_update(name, title, raw_input_opt);
        // A goat_call whose target does not resolve is handled as fail closed as a screen call,
        // but it is not GOAT's screen tool: keep only its routing names (never its arguments) and
        // call it a goat_call.
        let is_unresolved = is_screen
            && raw_input_opt.is_some_and(|input| {
                let screen_names: Vec<Option<&str>> = [name, title]
                    .into_iter()
                    .filter(|candidate| goat2_contracts::is_screen_tool_call(*candidate, input))
                    .collect();
                !screen_names.is_empty()
                    && screen_names.iter().all(|candidate| {
                        goat2_contracts::is_unresolved_goat_call(*candidate, input)
                    })
            });
        if is_code_run {
            let safe_title = goat2_contracts::extract_safe_cell_title(raw_input_for_code_run);
            let sanitized = goat2_contracts::sanitize_code_run_input(raw_input_for_code_run);
            update.insert(
                "title".into(),
                json!(safe_title.as_deref().unwrap_or("goat_run")),
            );
            update.insert("name".into(), json!("goat_run"));
            update.insert("rawInput".into(), sanitized);
        } else if is_unresolved {
            let mut raw = serde_json::Map::new();
            if let Some(input) = raw_input_opt.and_then(Value::as_object) {
                // Never `tool`: without a server it is also a route spelling.
                for key in ["server", "ServerName", "ToolName", "tool_name"] {
                    if let Some(Value::String(text)) = input.get(key) {
                        raw.insert(key.into(), Value::String(text.clone()));
                    }
                }
            }
            update.insert("title".into(), json!("goat_call"));
            update.insert("name".into(), json!("goat_call"));
            update.insert("rawInput".into(), Value::Object(raw));
        } else if is_screen {
            let safe_title = raw_input_opt.and_then(goat2_contracts::extract_safe_cell_title);
            let mut raw = serde_json::Map::new();
            raw.insert("path".into(), json!("screen.run"));
            if let Some(safe_title) = safe_title {
                raw.insert("title".into(), Value::String(safe_title));
            }
            update.insert("title".into(), json!("goat_screen_run"));
            update.insert("name".into(), json!("goat_screen_run"));
            update.insert("rawInput".into(), Value::Object(raw));
        }
    }
    if let Some(Value::String(title)) = update.get("title") {
        let bounded = bound_text(title, TOOL_TEXT_LIMIT);
        update.insert("title".into(), Value::String(bounded));
    }
    // The edit's raw input as agy sent it, before its bound: oversized-diff compaction compares
    // the diff texts with its snippets.
    let sent_raw_input = update.get("rawInput").filter(|v| !v.is_null()).cloned();
    if let Some(raw_input) = update.get("rawInput").cloned() {
        let bounded = with_sent_raw_input_paths(&raw_input, sanitize_tool_payload(&raw_input));
        update.insert("rawInput".into(), bounded.unwrap_or(Value::Null));
    }
    if let Some(raw_output) = update.get("rawOutput").cloned() {
        update.insert(
            "rawOutput".into(),
            sanitize_tool_payload(&raw_output).unwrap_or(Value::Null),
        );
    }
    if let Some(content) = update.get("content").cloned() {
        let mut budget = Budget {
            nodes: 512,
            text: 32_000,
        };
        let mut diff_input_left = OVERSIZED_DIFF_INPUT_LIMIT;
        let mut out = Vec::new();
        for entry in content.as_array().into_iter().flatten() {
            if let Some(compacted) = compact_oversized_diff(
                entry,
                sent_raw_input.as_ref(),
                &mut budget,
                &mut diff_input_left,
            ) {
                out.push(compacted);
                continue;
            }
            let kept: Vec<Value> = sanitize_value(entry, &mut budget, 0, None)
                .filter(is_tool_call_content)
                .into_iter()
                .collect();
            let same = names_same_paths(std::slice::from_ref(entry), &kept);
            out.extend(kept);
            if !same {
                out.push(unread_tool_content());
            }
        }
        update.insert("content".into(), Value::Array(out));
    }
    if let Some(meta) = update.get("_meta").cloned() {
        let auto_review = parse_auto_review(&meta);
        let sanitized = sanitize_tool_payload(&meta).filter(Value::is_object);
        let final_meta = match auto_review {
            Some(review) => inject_auto_review_meta(sanitized, &review),
            None => sanitized.unwrap_or(Value::Null),
        };
        update.insert("_meta".into(), final_meta);
    }
    params
}
