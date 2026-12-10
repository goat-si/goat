//! Screen approval detection, ported from apps/engine-helper/src/screenApproval.ts.
use serde_json::Value;

/// apps/engine-helper/src/screenApproval.ts:10: remove controls and bound approval labels.
pub(crate) fn sanitize_approval_part(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|ch| if ch < ' ' || ch == '\u{7f}' { ' ' } else { ch })
        .collect();
    let trimmed = clean.trim();
    if trimmed.encode_utf16().count() <= 120 {
        return trimmed.to_owned();
    }
    let mut count = 0;
    let prefix: String = trimmed
        .chars()
        .take_while(|ch| {
            count += ch.len_utf16();
            count <= 120
        })
        .collect();
    format!("{prefix}...")
}
/// apps/engine-helper/src/screenApproval.ts:29: recognize GOAT's own tool namespace.
pub(crate) fn extract_goat_tool_name<'a>(
    raw: &'a str,
    goat_server: Option<&str>,
) -> Option<&'a str> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(server) = goat_server.filter(|server| !server.trim().is_empty()) {
        let prefix = format!("{}_", server.trim().to_ascii_lowercase());
        if lower.starts_with(&prefix) && trimmed.len() > prefix.len() {
            return trimmed.get(prefix.len()..);
        }
    }
    for prefix in ["mcp__goat__", "goat__", "goat.", "goat/"] {
        if lower.starts_with(prefix) && trimmed.len() > prefix.len() {
            return trimmed.get(prefix.len()..);
        }
    }
    if lower.starts_with("goat_goat_") {
        return trimmed.get(5..);
    }
    if let Some(tail) = lower.strip_prefix("goat-") {
        if let Some(index) = tail.rfind("_goat_") {
            let name = &tail[index + 1..];
            if !tail[..index].is_empty()
                && tail[..index]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return trimmed.get(5 + index + 1..);
            }
        }
    }
    if ["goat_screen_run", "goat_call", "goat_run", "goat_code_run"].contains(&lower.as_str()) {
        return Some(trimmed);
    }
    None
}
/// apps/engine-helper/src/screenApproval.ts:81: unwrap GOAT call envelopes, bounded to eight levels.
pub(crate) fn extract_goat_call_target(input: &Value) -> Option<String> {
    fn inner(input: &Value, depth: usize) -> Option<String> {
        if depth > 8 {
            return None;
        }
        let obj = input.as_object()?;
        for key in ["path", "name", "tool"] {
            let Some(value) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            if ["surface.call", "goat_call", "goat_surface_call"].contains(&value) {
                return ["args", "arguments", "input"]
                    .iter()
                    .find_map(|key| obj.get(*key).and_then(|v| inner(v, depth + 1)));
            }
            return Some(value.to_owned());
        }
        let resource = obj.get("resource")?.as_str()?.trim();
        let verb = obj.get("verb")?.as_str()?.trim();
        if resource.is_empty() || verb.is_empty() {
            None
        } else {
            Some(format!("{resource}.{verb}"))
        }
    }
    inner(input, 0)
}
/// apps/engine-helper/src/screenApproval.ts:115: exact screen route matching.
pub(crate) fn is_screen_target_path(target: &str) -> bool {
    matches!(target.trim(), "screen.run" | "goat_screen_run")
}
/// apps/engine-helper/src/screenApproval.ts:121: screen request classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoatScreenCallKind {
    Direct,
    GoatCall,
}
/// apps/engine-helper/src/screenApproval.ts:123: identify direct or dispatched screen calls.
pub(crate) fn detect_goat_screen_call(
    candidates: &[&str],
    inputs: &[Value],
    patterns: &[&str],
    server: Option<&str>,
) -> Option<GoatScreenCallKind> {
    for candidate in candidates {
        let Some(tool) = extract_goat_tool_name(candidate, server) else {
            continue;
        };
        if tool.eq_ignore_ascii_case("goat_screen_run") {
            return Some(GoatScreenCallKind::Direct);
        }
        if tool.eq_ignore_ascii_case("goat_call")
            && (inputs
                .iter()
                .filter_map(extract_goat_call_target)
                .any(|target| is_screen_target_path(&target))
                || patterns.iter().any(|target| is_screen_target_path(target)))
        {
            return Some(GoatScreenCallKind::GoatCall);
        }
    }
    None
}
/// apps/engine-helper/src/screenApproval.ts:169: never cache approval for GOAT runners.
pub(crate) fn is_non_cacheable_goat_approval(candidates: &[&str], server: Option<&str>) -> bool {
    candidates
        .iter()
        .filter_map(|candidate| extract_goat_tool_name(candidate, server))
        .any(|tool| {
            ["goat_screen_run", "goat_call", "goat_run", "goat_code_run"]
                .iter()
                .any(|known| tool.eq_ignore_ascii_case(known))
        })
}
/// apps/engine-helper/src/screenApproval.ts:185: fixed approval copy without raw tool inputs.
pub(crate) fn format_goat_screen_approval(kind: GoatScreenCallKind, call_id: &str) -> Value {
    let tool = match kind {
        GoatScreenCallKind::Direct => "goat.goat_screen_run",
        GoatScreenCallKind::GoatCall => "goat.goat_call (screen.run)",
    };
    let id = sanitize_approval_part(call_id);
    let reason = if id.is_empty() {
        format!("Tool: {tool}")
    } else {
        format!("Tool: {tool}; call {id}")
    };
    serde_json::json!({"summary":"Screen tool","prompt":"Screen tool","reason":reason,"isScreen":true,"nonCacheable":true})
}
