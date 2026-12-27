// Parity-Pair: packages/goat2-client/src/artifactPins.ts
//! Deterministic artifact list/version/pin/viewer projections and turn-artifact tool-call
//! extraction (parity with RN `artifactsModel.ts` and `turnArtifactCards.logic.ts`).

use std::collections::BTreeSet;

use serde_json::Value;

use super::types::{
    ARTIFACT_MAX_PINNED_VERSIONS, ArtifactDetail, ArtifactListFilter, ArtifactListGroups,
    ArtifactPinAction, ArtifactPinDisableReason, ArtifactPinToggle, ArtifactRecord,
    ArtifactVersionRecord, ArtifactViewerMode, TurnArtifactRef,
};

const SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml",
    "sql",
];

const SERVER_ALIASES: &[&str] = &[
    "goat",
    "goatdirect",
    "goat-direct",
    "goat_direct",
    "t3-code",
    "t3_code",
    "t3code",
];

const MAX_SAFE_JS_INT: i64 = 9_007_199_254_740_991;

/// Deterministically filters, sorts, and splits artifact records into Pinned and Recent groups.
///
/// Ordering within each group: `updated_at_ms DESC`, then `title.to_lowercase() ASC`,
/// then `title ASC`, then `artifact_id ASC`.
pub fn group_artifacts(
    records: &[ArtifactRecord],
    pinned_ids: &BTreeSet<String>,
    filter: &ArtifactListFilter,
) -> ArtifactListGroups {
    let needle = filter.search_query.trim().to_lowercase();
    let kind_filter = filter
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("all"));

    let mut matching: Vec<ArtifactRecord> = records
        .iter()
        .filter(|r| needle.is_empty() || r.title.to_lowercase().contains(&needle))
        .filter(|r| kind_filter.is_none_or(|k| r.kind == k))
        .filter(|r| {
            filter
                .thread_id
                .as_deref()
                .is_none_or(|tid| r.thread_id.as_deref() == Some(tid))
        })
        .filter(|r| {
            filter
                .project_id
                .as_deref()
                .is_none_or(|pid| r.project_id.as_deref() == Some(pid))
        })
        .filter(|r| !filter.starred_only || r.starred)
        .cloned()
        .collect();

    matching.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.artifact_id.cmp(&b.artifact_id))
    });

    let mut pinned = Vec::new();
    let mut recent = Vec::new();
    for record in matching {
        let is_pinned = record.pinned_count > 0 || pinned_ids.contains(&record.artifact_id);
        if is_pinned {
            pinned.push(record);
        } else {
            recent.push(record);
        }
    }

    ArtifactListGroups { pinned, recent }
}

/// True when any retained version of the artifact detail is pinned.
pub fn has_pinned_version(detail: &ArtifactDetail) -> bool {
    detail.versions.iter().any(|v| v.pinned)
}

/// Picks the requested version when it still exists, otherwise the newest retained version.
pub fn select_version(
    versions: &[ArtifactVersionRecord],
    wanted: Option<i32>,
) -> Option<&ArtifactVersionRecord> {
    if let Some(target) = wanted
        && let Some(hit) = versions.iter().find(|v| v.version == target)
    {
        return Some(hit);
    }
    versions.iter().max_by(|a, b| {
        a.version
            .cmp(&b.version)
            .then_with(|| a.version_id.cmp(&b.version_id))
    })
}

/// Computes the pin button state for one version (matching RN `artifactPinToggle`).
pub fn pin_toggle(
    versions: &[ArtifactVersionRecord],
    version: i32,
    connected: bool,
) -> ArtifactPinToggle {
    let is_pinned = versions
        .iter()
        .find(|v| v.version == version)
        .is_some_and(|v| v.pinned);
    if !connected {
        return ArtifactPinToggle {
            action: if is_pinned {
                ArtifactPinAction::Unpin
            } else {
                ArtifactPinAction::Pin
            },
            disabled: true,
            reason: Some(ArtifactPinDisableReason::Offline),
        };
    }
    if is_pinned {
        return ArtifactPinToggle {
            action: ArtifactPinAction::Unpin,
            disabled: false,
            reason: None,
        };
    }
    let pinned_count = versions.iter().filter(|v| v.pinned).count();
    if pinned_count >= ARTIFACT_MAX_PINNED_VERSIONS as usize {
        ArtifactPinToggle {
            action: ArtifactPinAction::Pin,
            disabled: true,
            reason: Some(ArtifactPinDisableReason::Limit),
        }
    } else {
        ArtifactPinToggle {
            action: ArtifactPinAction::Pin,
            disabled: false,
            reason: None,
        }
    }
}

/// Selects the viewer renderer mode for an artifact kind.
pub fn viewer_for(kind: &str) -> ArtifactViewerMode {
    match kind {
        "html" | "svg" => ArtifactViewerMode::SandboxedHtml,
        "chart_json" => ArtifactViewerMode::Chart,
        "markdown" => ArtifactViewerMode::Markdown,
        _ => ArtifactViewerMode::Source,
    }
}

/// Wraps SVG text in a minimal HTML shell for sandboxed WebView rendering; HTML runs as written.
pub fn sandbox_document(kind: &str, text: &str) -> String {
    if kind == "svg" {
        format!(
            "<!doctype html><html><body style=\"margin:0;display:flex;justify-content:center\">{text}</body></html>"
        )
    } else {
        text.to_owned()
    }
}

/// Infers source display language from a code artifact's title extension (RN `artifactLanguage`).
pub fn artifact_language(kind: &str, title: &str) -> String {
    if kind == "code"
        && let Some(dot) = title.rfind('.')
    {
        let ext = &title[dot + 1..];
        if !ext.is_empty() && !ext.contains('/') && !ext.contains('\\') {
            let lower = ext.to_ascii_lowercase();
            if SOURCE_EXTENSIONS.contains(&lower.as_str()) {
                return lower;
            }
        }
    }
    kind.to_owned()
}

/// Generates newline-separated 1-based line numbers matching RN `artifactLineNumbers`.
pub fn artifact_line_numbers(text: &str) -> String {
    let count = text.split('\n').count();
    let mut out = String::with_capacity(count.saturating_mul(4));
    for idx in 1..=count {
        if idx > 1 {
            out.push('\n');
        }
        out.push_str(&idx.to_string());
    }
    out
}

/// Projects the artifact saved by a completed MCP tool call (`goat_artifact_create|update|promote`
/// or `goat_call` targeting `artifact.create|update|promote`), matching RN `turnArtifactCards.logic.ts`.
pub fn project_turn_artifact(
    tool_name: &str,
    input_json: &str,
    output_json: &str,
    source_item_id: &str,
) -> Option<TurnArtifactRef> {
    let decoded_input = parse_json_maybe_wrapped(input_json);
    let (op_kind, args_val) = if is_goat_call_tool(tool_name) {
        let (path_val, args_val) = goat_call_target(decoded_input.as_ref())?;
        let path = path_val.and_then(Value::as_str)?;
        let op = match path {
            "artifact.create" => "create",
            "artifact.update" => "update",
            "artifact.promote" => "promote",
            _ => return None,
        };
        (op, args_val.cloned())
    } else {
        let op = direct_artifact_tool_op(tool_name)?;
        (op, decoded_input)
    };

    let decoded_output = parse_json_maybe_wrapped(output_json);
    if decoded_output
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|obj| obj.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return None;
    }

    let args_obj = args_val.as_ref().and_then(Value::as_object);
    let found = extract_artifact_result(decoded_output.as_ref());

    let artifact_id = found.as_ref().map(|f| f.0.clone()).or_else(|| {
        if op_kind == "update" {
            args_obj
                .and_then(|o| o.get("artifactId"))
                .and_then(valid_turn_artifact_id)
        } else {
            None
        }
    });

    let expected_version = args_obj
        .and_then(|o| o.get("expectedVersion"))
        .and_then(positive_safe_i32);

    let title = found
        .as_ref()
        .and_then(|f| f.1.clone())
        .or_else(|| {
            args_obj
                .and_then(|o| o.get("title"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();

    let version = found.as_ref().and_then(|f| f.2).or_else(|| {
        if artifact_id.is_some() {
            expected_version.and_then(|v| v.checked_add(1))
        } else {
            None
        }
    });

    let (id, pending_source_item_id) = match &artifact_id {
        Some(aid) => (aid.clone(), None),
        None => (
            format!("item:{source_item_id}"),
            Some(source_item_id.to_owned()),
        ),
    };

    Some(TurnArtifactRef {
        id,
        artifact_id,
        title,
        version,
        pending_source_item_id,
    })
}

fn parse_json_maybe_wrapped(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    if let Value::String(inner) = &val
        && let Ok(parsed) = serde_json::from_str::<Value>(inner)
    {
        return Some(parsed);
    }
    Some(val)
}

fn extract_artifact_result(value: Option<&Value>) -> Option<(String, Option<String>, Option<i32>)> {
    let unwrapped = unwrap_result_value(value?, 0)?;
    let obj = unwrapped.as_object()?;
    let artifact = obj.get("artifact")?.as_object()?;
    let id = valid_turn_artifact_id(artifact.get("artifactId")?)?;
    let title = artifact
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let version = obj
        .get("version")
        .and_then(Value::as_object)
        .and_then(|v| v.get("version"))
        .and_then(positive_safe_i32)
        .or_else(|| artifact.get("version").and_then(positive_safe_i32))
        .or_else(|| artifact.get("latestVersion").and_then(positive_safe_i32));
    Some((id, title, version))
}

/// The kind of the artifact a tool result names.
pub(super) fn artifact_result_kind(output_json: &str) -> Option<String> {
    let value = unwrap_result_value(&parse_json_maybe_wrapped(output_json)?, 0)?;
    value
        .get("artifact")?
        .get("kind")?
        .as_str()
        .map(str::to_owned)
}

fn unwrap_result_value(value: &Value, depth: u8) -> Option<Value> {
    if depth > 4 {
        return None;
    }
    if let Value::String(text) = value {
        let parsed: Value = serde_json::from_str(text).ok()?;
        return unwrap_result_value(&parsed, depth + 1);
    }
    let obj = value.as_object()?;
    if obj.get("isError").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if let Some(structured) = obj.get("structuredContent").filter(|v| v.is_object()) {
        return unwrap_result_value(structured, depth + 1);
    }
    if obj.get("status").and_then(Value::as_str) == Some("ok")
        && let Some(inner) = obj.get("value")
    {
        return unwrap_result_value(inner, depth + 1);
    }
    if let Some(content) = obj.get("content").and_then(Value::as_array) {
        let first_text = content
            .first()
            .and_then(Value::as_object)
            .and_then(|entry| entry.get("text"))?;
        return unwrap_result_value(first_text, depth + 1);
    }
    Some(value.clone())
}

fn valid_turn_artifact_id(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    let rest = raw.strip_prefix("art_")?;
    if !rest.is_empty() && rest.len() <= 64 && rest.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some(raw.to_owned())
    } else {
        None
    }
}

fn positive_safe_i32(value: &Value) -> Option<i32> {
    if let Some(n) = value.as_i64() {
        if n > 0 && n <= i64::from(i32::MAX) {
            return i32::try_from(n).ok();
        }
        return None;
    }
    if let Some(n) = value.as_u64() {
        if n > 0 && n <= u64::try_from(i32::MAX).unwrap_or(0) {
            return i32::try_from(n).ok();
        }
        return None;
    }
    if let Some(f) = value.as_f64()
        && f.is_finite()
        && f > 0.0
        && f.fract() == 0.0
        && f <= MAX_SAFE_JS_INT as f64
        && f <= f64::from(i32::MAX)
    {
        return Some(f as i32);
    }
    None
}

fn strip_completion_suffix(name: &str) -> &str {
    let trimmed_end = name.trim_end();
    let lower = trimmed_end.to_ascii_lowercase();
    for suffix in ["completed", "complete"] {
        if lower.ends_with(suffix) {
            let prefix = &trimmed_end[..trimmed_end.len() - suffix.len()];
            if prefix.ends_with(char::is_whitespace) {
                return prefix.trim_end();
            }
        }
    }
    trimmed_end
}

fn direct_artifact_tool_op(tool_name: &str) -> Option<&'static str> {
    let clean = strip_completion_suffix(tool_name).trim();
    for (suffix, op) in [
        ("goat_artifact_create", "create"),
        ("goat_artifact_update", "update"),
        ("goat_artifact_promote", "promote"),
    ] {
        if let Some(prefix) = clean.strip_suffix(suffix)
            && (prefix.is_empty()
                || prefix.ends_with('.')
                || prefix.ends_with('_')
                || prefix.ends_with(':')
                || prefix.ends_with('-'))
        {
            return Some(op);
        }
    }
    None
}

fn is_goat_call_tool(tool_name: &str) -> bool {
    let mut label = strip_completion_suffix(tool_name).trim();
    for verb in ["Run ", "Running ", "Ran "] {
        if let Some(rest) = label.strip_prefix(verb) {
            let candidate = rest.strip_suffix('?').unwrap_or(rest);
            if candidate.starts_with("mcp_") && !candidate.contains(char::is_whitespace) {
                label = candidate;
            }
            break;
        }
    }
    if label == "goat_call" {
        return true;
    }
    let lower = label.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
        && SERVER_ALIASES.contains(&server)
        && tool == "goat_call"
    {
        return true;
    }
    for alias in SERVER_ALIASES {
        if let Some(rest) = lower.strip_prefix(alias) {
            let trimmed_sep = rest
                .strip_prefix('.')
                .or_else(|| rest.strip_prefix(':'))
                .or_else(|| rest.strip_prefix('/'))
                .or_else(|| rest.strip_prefix("__"))
                .or_else(|| rest.strip_prefix('_'))
                .or_else(|| rest.strip_prefix('-'))
                .or_else(|| rest.strip_prefix(' '))
                .or_else(|| rest.trim_start().strip_prefix('·').map(str::trim_start));
            if trimmed_sep == Some("goat_call") {
                return true;
            }
        }
    }
    if let Some(rest) = lower
        .strip_prefix("mcp__")
        .or_else(|| lower.strip_prefix("mcp_"))
        .or_else(|| lower.strip_prefix("mcp-"))
    {
        for alias in SERVER_ALIASES {
            if let Some(after_alias) = rest.strip_prefix(alias) {
                let tail = after_alias
                    .strip_prefix("__")
                    .or_else(|| after_alias.strip_prefix('_'))
                    .or_else(|| after_alias.strip_prefix('-'))
                    .or_else(|| after_alias.strip_prefix('.'))
                    .or_else(|| after_alias.strip_prefix(':'))
                    .or_else(|| after_alias.strip_prefix('/'))
                    .or_else(|| after_alias.strip_prefix(' '));
                if tail == Some("goat_call") {
                    return true;
                }
            }
        }
    }
    (lower.starts_with("goat-") || lower.starts_with("t3-code-")) && lower.ends_with("_goat_call")
}

fn goat_call_target(input: Option<&Value>) -> Option<(Option<&Value>, Option<&Value>)> {
    let payload = input?.as_object()?;
    let mut paths: Vec<Value> = Vec::new();
    for key in ["path", "name", "tool"] {
        if let Some(v) = payload.get(key) {
            paths.push(v.clone());
        }
    }
    if let (Some(resource), Some(verb)) = (
        payload.get("resource").and_then(Value::as_str),
        payload.get("verb").and_then(Value::as_str),
    ) {
        paths.push(Value::String(format!("{resource}.{verb}")));
    }
    if !all_json_equal(&paths) {
        return None;
    }

    let mut args_refs: Vec<&Value> = Vec::new();
    for key in ["args", "arguments", "input"] {
        if let Some(v) = payload.get(key) {
            args_refs.push(v);
        }
    }
    if !all_json_refs_equal(&args_refs) {
        return None;
    }

    let path_ref = payload
        .get("path")
        .or_else(|| payload.get("name"))
        .or_else(|| payload.get("tool"));
    // If only resource+verb was provided, synthesize path check via direct match below.
    if path_ref.is_none()
        && let (Some(resource), Some(verb)) = (
            payload.get("resource").and_then(Value::as_str),
            payload.get("verb").and_then(Value::as_str),
        )
    {
        if resource == "artifact" && matches!(verb, "create" | "update" | "promote") {
            let static_path: &'static Value = match verb {
                "create" => static_artifact_create(),
                "update" => static_artifact_update(),
                _ => static_artifact_promote(),
            };
            return Some((Some(static_path), args_refs.first().copied()));
        }
        return None;
    }

    Some((path_ref, args_refs.first().copied()))
}

fn static_artifact_create() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    V.get_or_init(|| Value::String("artifact.create".to_owned()))
}

fn static_artifact_update() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    V.get_or_init(|| Value::String("artifact.update".to_owned()))
}

fn static_artifact_promote() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    V.get_or_init(|| Value::String("artifact.promote".to_owned()))
}

fn all_json_equal(values: &[Value]) -> bool {
    match values.first() {
        None => true,
        Some(first) => values.iter().skip(1).all(|v| v == first),
    }
}

fn all_json_refs_equal(values: &[&Value]) -> bool {
    match values.first() {
        None => true,
        Some(first) => values.iter().skip(1).all(|v| v == first),
    }
}
