//! GOAT screen approval identity, ported from `apps/engine-helper/src/screenApproval.ts:1-186`.
#![allow(dead_code)] // The native session consumes this module in the following slice.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormattedApproval {
    pub summary: String,
    pub prompt: String,
    pub reason: Option<String>,
    pub is_screen: bool,
    pub non_cacheable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenCallKind {
    Direct,
    GoatCall,
}

/// Port of `screenApproval.ts:11-23`. JS length and slicing use UTF-16 code units.
pub(crate) fn sanitize_approval_part(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c < ' ' || c == '\u{7f}' { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    if trimmed.encode_utf16().count() <= 120 {
        return trimmed.to_owned();
    }
    let mut units = 0;
    let prefix: String = trimmed
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 120
        })
        .collect();
    format!("{prefix}...")
}

/// Port of `screenApproval.ts:31-66`; foreign MCP servers are excluded.
pub(crate) fn extract_goat_tool_name<'a>(
    raw: &'a str,
    goat_server: Option<&str>,
) -> Option<&'a str> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(server) = goat_server.filter(|s| !s.trim().is_empty()) {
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
    if lower.starts_with("goat_goat_") && trimmed.len() > 5 {
        return trimmed.get(5..);
    }
    if lower.starts_with("goat-")
        && let Some(pos) = lower.rfind("_goat_")
    {
        let thread = &lower[5..pos];
        let tool = &lower[pos + 1..];
        if !thread.is_empty()
            && thread
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            && tool[5..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && tool.len() > 5
        {
            return trimmed.get(pos + 1..);
        }
    }
    match lower.as_str() {
        "goat_screen_run" => Some("goat_screen_run"),
        "goat_call" => Some("goat_call"),
        "goat_run" => Some("goat_run"),
        "goat_code_run" => Some("goat_code_run"),
        _ => None,
    }
}

/// Port of `screenApproval.ts:72-98`, including the eight-level dispatch limit.
pub(crate) fn extract_goat_call_target(input: &Value, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let record = input.as_object()?;
    for key in ["path", "name", "tool"] {
        if let Some(value) = record
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if matches!(value, "surface.call" | "goat_call" | "goat_surface_call") {
                return ["args", "arguments", "input"].into_iter().find_map(|k| {
                    record
                        .get(k)
                        .and_then(|v| extract_goat_call_target(v, depth + 1))
                });
            }
            return Some(value.to_owned());
        }
    }
    let resource = record.get("resource")?.as_str()?.trim();
    let verb = record.get("verb")?.as_str()?.trim();
    if resource.is_empty() || verb.is_empty() {
        None
    } else {
        Some(format!("{resource}.{verb}"))
    }
}

/// Port of `screenApproval.ts:100-124`.
pub(crate) fn detect_goat_screen_call(
    candidates: &[&str],
    inputs: &[&Value],
    patterns: &[&str],
    goat_server: Option<&str>,
) -> Option<ScreenCallKind> {
    for candidate in candidates {
        let Some(tool) = extract_goat_tool_name(candidate, goat_server) else {
            continue;
        };
        if tool.eq_ignore_ascii_case("goat_screen_run") {
            return Some(ScreenCallKind::Direct);
        }
        if tool.eq_ignore_ascii_case("goat_call")
            && (inputs
                .iter()
                .filter_map(|v| extract_goat_call_target(v, 0))
                .any(|v| matches!(v.trim(), "screen.run" | "goat_screen_run"))
                || patterns
                    .iter()
                    .any(|v| matches!(v.trim(), "screen.run" | "goat_screen_run")))
        {
            return Some(ScreenCallKind::GoatCall);
        }
    }
    None
}

/// Port of `screenApproval.ts:126-154`; generic dispatchers are always non-cacheable.
pub(crate) fn is_non_cacheable_goat_approval(
    candidates: &[&str],
    goat_server: Option<&str>,
) -> bool {
    candidates
        .iter()
        .filter_map(|v| extract_goat_tool_name(v, goat_server))
        .any(|v| {
            ["goat_screen_run", "goat_call", "goat_run", "goat_code_run"]
                .iter()
                .any(|t| v.eq_ignore_ascii_case(t))
        })
}

/// Port of `screenApproval.ts:164-176`; never includes the input payload.
pub(crate) fn format_goat_screen_approval(
    kind: ScreenCallKind,
    call_id: &str,
) -> FormattedApproval {
    let tool = match kind {
        ScreenCallKind::Direct => "goat.goat_screen_run",
        ScreenCallKind::GoatCall => "goat.goat_call (screen.run)",
    };
    let id = sanitize_approval_part(call_id);
    FormattedApproval {
        summary: "Screen tool".into(),
        prompt: "Screen tool".into(),
        reason: Some(if id.is_empty() {
            format!("Tool: {tool}")
        } else {
            format!("Tool: {tool}; call {id}")
        }),
        is_screen: true,
        non_cacheable: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn screen_identity_and_dispatcher_are_non_cacheable() {
        let input = json!({"path":"screen.run", "args":{"code":"SOURCE_CANARY"}});
        let direct = detect_goat_screen_call(&["mcp__goat__goat_screen_run"], &[&input], &[], None);
        assert_eq!(direct, Some(ScreenCallKind::Direct));
        let formatted = format_goat_screen_approval(ScreenCallKind::Direct, "muse-call-1");
        assert_eq!(
            formatted.reason.as_deref(),
            Some("Tool: goat.goat_screen_run; call muse-call-1")
        );
        assert_eq!(
            detect_goat_screen_call(&["goat_call"], &[&input], &[], None),
            Some(ScreenCallKind::GoatCall)
        );
        assert_eq!(
            format_goat_screen_approval(ScreenCallKind::GoatCall, "a2")
                .reason
                .as_deref(),
            Some("Tool: goat.goat_call (screen.run); call a2")
        );
        assert!(is_non_cacheable_goat_approval(
            &["mcp__goat__goat_call"],
            None
        ));
        assert!(!is_non_cacheable_goat_approval(
            &["mcp__other__goat_screen_run", "bash"],
            None
        ));
        assert_eq!(
            extract_goat_tool_name("goat-thread-1_goat_screen_run", None),
            Some("goat_screen_run")
        );
        assert_eq!(
            extract_goat_tool_name("mcp__goat__thread_send", None),
            Some("thread_send")
        );
    }

    #[test]
    fn prefixes_never_cache_dispatchers_or_foreign_servers() {
        for action in [
            "goat_screen_run",
            "goat-thread-screen_goat_screen_run",
            "goat.goat_screen_run",
            "goat/goat_screen_run",
            "goat_call",
            "goat-thread-screen_goat_call",
            "goat.goat_call",
            "goat/goat_call",
            "goat-thread-screen_goat_run",
            "goat.goat_run",
            "goat-thread-screen_goat_code_run",
            "goat/goat_code_run",
        ] {
            assert!(is_non_cacheable_goat_approval(&[action], None), "{action}");
        }
        assert!(!is_non_cacheable_goat_approval(
            &["mcp__other__goat_screen_run"],
            None
        ));
        assert_eq!(extract_goat_tool_name("GOAT_CALL", None), Some("goat_call"));
        let payload = json!({"path":"screen.run","args":{"code":"SOURCE_CANARY","invocationToken":"TOKEN_CANARY"}});
        let kind = detect_goat_screen_call(&["goat_goat_call"], &[&payload], &[], None);
        assert_eq!(kind, Some(ScreenCallKind::GoatCall));
        let formatted = format!(
            "{:?}",
            format_goat_screen_approval(ScreenCallKind::GoatCall, "call-screen-2")
        );
        assert!(!formatted.contains("SOURCE_CANARY"));
        assert!(!formatted.contains("TOKEN_CANARY"));
    }

    #[test]
    fn nested_targets_and_clean_labels() {
        let nested = json!({"path":"surface.call", "args":{"resource":"screen", "verb":"run"}});
        assert_eq!(
            extract_goat_call_target(&nested, 0).as_deref(),
            Some("screen.run")
        );
        assert_eq!(sanitize_approval_part("  a\nb\u{7f}c  "), "a b c");
        assert_eq!(
            sanitize_approval_part(&"x".repeat(121)),
            format!("{}...", "x".repeat(120))
        );
    }
}
