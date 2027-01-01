//! Cell input sanitization and turn item redaction.

use super::*;
use zeroize::Zeroize;

/// Validate a single-line safe cell title (same rules as `ScreenRunRequest.title`: trimmed
/// non-empty, `<= 80` chars, no line breaks or ASCII control characters).
pub fn validate_safe_cell_title_str(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 80
        || !trimmed
            .chars()
            .any(|c| !crate::serde_util::is_ecmascript_whitespace(c))
        || trimmed.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
                )
        })
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Extract a validated one-line `title` argument from direct or wrapped (`goat_call` / proxy)
/// cell tool input, bounded by [MAX_DISPATCH_DEPTH]. Never reads `code` or arbitrary text fields.
pub fn extract_safe_cell_title(input: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    let mut cur = input;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        let obj = cur.as_object()?;
        if let Some(title) = validate_safe_cell_title_str(obj.get("title").and_then(Value::as_str))
        {
            return Some(title);
        }
        let next = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .find_map(|key| obj.get(*key))
            .filter(|v| v.is_object());
        match next {
            Some(inner) => cur = inner,
            None => break,
        }
    }
    None
}

/// Strip raw JS `code` from a `goat_run` / `code.run` input while preserving safe structural
/// fields (`path`, validated `title`, validated `lineageId`, `reset`).
pub fn sanitize_code_run_input(input: &serde_json::Value) -> serde_json::Value {
    use serde_json::{Map, Value};
    let mut out = Map::new();
    out.insert("path".into(), Value::String("code.run".into()));
    if let Some(title) = extract_safe_cell_title(input) {
        out.insert("title".into(), Value::String(title));
    }
    // Walk nested wrapper/dispatcher args for lineageId and reset.
    let mut cur = input;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        let Some(obj) = cur.as_object() else {
            break;
        };
        if !out.contains_key("lineageId")
            && let Some(id) = obj.get("lineageId").and_then(Value::as_str)
            && (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            out.insert("lineageId".into(), Value::String(id.to_owned()));
        }
        if !out.contains_key("reset")
            && let Some(Value::Bool(reset)) = obj.get("reset")
        {
            out.insert("reset".into(), Value::Bool(*reset));
        }
        match ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .find_map(|key| obj.get(*key))
            .filter(|v| v.is_object())
        {
            Some(inner) => cur = inner,
            None => break,
        }
    }
    Value::Object(out)
}

/// Closed vocabulary shared by the recorder and sanitizer; never derive labels from arguments.
pub fn screen_call_verb(method: &str) -> Option<&'static str> {
    Some(match method {
        "list_apps"
        | "list_windows"
        | "list_menu_bar_extras"
        | "get_window_state"
        | "get_accessibility_tree"
        | "verify_state"
        | "screenshot"
        | "find_text"
        | "list_tabs"
        | "observe"
        | "tab_status"
        | "read_page"
        | "wait_for"
        | "tab_logs" => "observe",
        "bind_app" | "end_foreground" | "select_tab" | "claim_tab" | "keep_tab" => "observe",
        "click" => "click",
        "right_click" => "right-click",
        "hover" => "hover",
        "drag" => "drag",
        "scroll" => "scroll",
        "type_text" | "tab_paste" => "type",
        "press_key" => "press key",
        "set_value" => "set value",
        "bring_to_front" => "focus",
        "launch_app" => "launch",
        "open_tab" | "navigate_tab" => "open",
        "reload_tab" => "reload",
        "back_tab" => "back",
        "forward_tab" => "forward",
        "close_tab" => "close tab",
        "select" => "select",
        "select_text" => "select text",
        "select_option" => "select option",
        "invoke_menu" => "menu",
        "fetch_tab" => "fetch",
        "tab_dialog" => "dialog",
        "tab_upload" => "upload",
        "tab_evaluate" => "evaluate",
        "tab_fill_secret"
        | "tab_fill_login"
        | "tab_fill_card"
        | "tab_fill_one_time_code"
        | "app_fill_secret"
        | "app_fill_login" => "fill secret",
        "phone_bind" | "phone_describe" | "phone_observe" | "phone_wait_for"
        | "phone_wait_gone" | "phone_wait_stable" | "phone_wait_auth" | "phone_list_apps"
        | "phone_assert" => "observe",
        "phone_syslog" => "read log",
        "phone_record" => "record",
        "phone_dnd" | "phone_voiceover" => "change setting",
        "phone_files" => "exchange files",
        "phone_open_url" => "open link",
        "phone_scroll_until_visible" => "scroll",
        "phone_pinch" => "pinch",
        "phone_rotate" => "rotate",
        "phone_clipboard" => "clipboard",
        "phone_tap" => "tap",
        "phone_type" => "type",
        "phone_swipe" => "swipe",
        "phone_press" => "press",
        "phone_press_key" => "press key",
        "phone_open_app" => "open app",
        "phone_fill_secret" | "phone_fill_login" => "fill secret",
        "phone_claim_control" => "claim control",
        "phone_release_control" => "release control",
        "phone_emergency_stop" => "stop",
        "phone_release_hid" => "release input",
        "phone_batch" => "batch",
        _ => return None,
    })
}

/// Only named keys and command/control shortcuts can be displayed without exposing typed text.
pub fn safe_screen_shortcut(raw: &str) -> Option<String> {
    let parts: Vec<_> = raw.split('+').collect();
    let (key, modifiers) = parts.split_last()?;
    let named = matches!(
        *key,
        "Enter"
            | "Return"
            | "Tab"
            | "Escape"
            | "Backspace"
            | "Delete"
            | "Space"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "Up"
            | "Down"
            | "Left"
            | "Right"
    ) || key
        .strip_prefix('F')
        .and_then(|v| v.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    if modifiers
        .iter()
        .any(|m| !matches!(*m, "cmd" | "ctrl" | "alt" | "shift"))
    {
        return None;
    }
    let char_shortcut = key.len() == 1
        && key.is_ascii()
        && !key.as_bytes()[0].is_ascii_whitespace()
        && (modifiers.contains(&"cmd") || modifiers.contains(&"ctrl"))
        && !modifiers.contains(&"alt");
    (named || char_shortcut).then(|| raw.to_owned())
}

/// Sanitize a [crate::tool_output_meta::ScreenRunMeta] so only strictly whitelisted safe fields
/// survive redaction (never `extra`, never raw DOM/code/text).
pub fn sanitize_screen_run_meta(
    meta: &crate::tool_output_meta::ScreenRunMeta,
) -> Option<crate::tool_output_meta::ScreenRunMeta> {
    use crate::tool_output_meta::{ScreenRunMeta, ScreenTargetLabel};

    fn ascii_tok(s: &str, max: usize) -> Option<String> {
        let t = s.trim();
        if t.is_empty()
            || t.len() > max
            || !t
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
        {
            return None;
        }
        Some(t.to_owned())
    }

    let cell_id = meta.cell_id.as_deref().and_then(|s| ascii_tok(s, 128));
    let title = validate_safe_cell_title_str(meta.title.as_deref());
    let status = meta
        .status
        .as_deref()
        .filter(|s| {
            matches!(
                *s,
                "running" | "completed" | "failed" | "stopped" | "deadline" | "resource_exhausted"
            )
        })
        .map(str::to_owned);
    let action = meta
        .action
        .as_deref()
        .filter(|a| matches!(*a, "observe" | "open" | "launch" | "input" | "mixed"))
        .map(str::to_owned);
    let action_count = meta
        .action_count
        .as_ref()
        .and_then(|n| n.as_u64())
        .map(serde_json::Number::from);
    let duration_ms = meta
        .duration_ms
        .as_ref()
        .and_then(|n| n.as_u64())
        .map(serde_json::Number::from);
    let waited_ms = meta
        .waited_ms
        .as_ref()
        .and_then(|n| n.as_u64())
        .map(serde_json::Number::from);
    let steps = meta.steps.as_ref().and_then(|list| {
        let kept: Vec<String> = list
            .iter()
            .filter_map(|s| ascii_tok(s, 40))
            .take(16)
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let targets = meta.targets.as_ref().and_then(|list| {
        let kept: Vec<ScreenTargetLabel> = list
            .iter()
            .filter_map(|t| {
                if !matches!(t.kind.as_str(), "app" | "tab" | "phone") {
                    return None;
                }
                let label = validate_safe_cell_title_str(Some(t.label.as_str()))?;
                if t.kind == "phone" && (label.chars().count() > 40 || label.contains(['/', '\\']))
                {
                    return None;
                }
                let bundle_id = t.bundle_id.as_deref().and_then(|b| ascii_tok(b, 128));
                let tab_id = (t.kind == "tab")
                    .then(|| t.tab_id.as_deref().and_then(|id| ascii_tok(id, 128)))
                    .flatten();
                let icon_hash = t
                    .icon_hash
                    .as_deref()
                    .map(str::trim)
                    .filter(|h| crate::tool_output_meta::is_valid_surface_icon_hash(h))
                    .map(str::to_owned);
                Some(ScreenTargetLabel {
                    kind: t.kind.clone(),
                    label,
                    bundle_id,
                    tab_id,
                    icon_hash,
                    extra: std::collections::BTreeMap::new(),
                })
            })
            .take(4)
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let error_code = meta.error_code.as_deref().and_then(|s| ascii_tok(s, 64));

    let calls = meta.calls.as_ref().and_then(|calls| {
        let kept: Vec<_> = calls
            .iter()
            .take(32)
            .filter_map(|call| {
                let verb = screen_call_verb(&call.method)?;
                let outcome = match call.outcome.as_str() {
                    "confirmed" | "partial" | "unverifiable" | "suspected_noop" | "refused"
                    | "failed" | "unknown" | "unknown_outcome" => call.outcome.clone(),
                    _ => "unknown".to_owned(),
                };
                // Subject labels are already derived from host bindings, not call arguments.
                let subject = call.subject.as_ref().and_then(|target| {
                    if !matches!(target.kind.as_str(), "app" | "tab" | "phone") {
                        return None;
                    }
                    let label = validate_safe_cell_title_str(Some(&target.label))?;
                    if label.chars().count() > 40 || label.contains(['/', '\\']) {
                        return None;
                    }
                    if target.kind == "tab" && label != "localhost" && label != "web page" {
                        let parts: Vec<_> = label.split('.').collect();
                        const TLDS: &[&str] = &[
                            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
                            "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
                            "it", "es", "pl", "cz", "ca", "us", "eu",
                        ];
                        if parts.len() != 2
                            || !TLDS.contains(parts.last()?)
                            || parts.iter().any(|part| {
                                part.is_empty()
                                    || !part.bytes().all(|b| {
                                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
                                    })
                            })
                        {
                            return None;
                        }
                    }
                    Some(ScreenTargetLabel {
                        kind: target.kind.clone(),
                        label,
                        bundle_id: None,
                        tab_id: None,
                        icon_hash: None,
                        extra: Default::default(),
                    })
                });
                let shortcut = if call.method == "press_key" {
                    call.shortcut.as_deref().and_then(safe_screen_shortcut)
                } else {
                    None
                };
                Some(crate::tool_output_meta::ScreenCallMeta {
                    method: call.method.clone(),
                    verb: verb.to_owned(),
                    subject,
                    shortcut,
                    outcome,
                    error_code: call.error_code.as_deref().and_then(|s| ascii_tok(s, 64)),
                    duration_ms: call.duration_ms,
                })
            })
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let clean = ScreenRunMeta {
        calls,
        cell_id,
        title,
        status,
        action,
        action_count,
        duration_ms,
        waited_ms,
        steps,
        targets,
        error_code,
        extra: std::collections::BTreeMap::new(),
    };
    let empty = clean.cell_id.is_none()
        && clean.title.is_none()
        && clean.status.is_none()
        && clean.action.is_none()
        && clean.action_count.is_none()
        && clean.duration_ms.is_none()
        && clean.waited_ms.is_none()
        && clean.steps.is_none()
        && clean.targets.is_none()
        && clean.error_code.is_none()
        && clean.calls.is_none();
    (!empty).then_some(clean)
}

/// Format a safe single-line muted summary for a `goat_screen_run` row strictly from its
/// sanitized [crate::tool_output_meta::ScreenRunMeta] (GOAT 1 `ScreenRowText` parity).
pub fn format_screen_run_summary(meta: &crate::tool_output_meta::ScreenRunMeta) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(title) = validate_safe_cell_title_str(meta.title.as_deref()) {
        parts.push(title);
    }
    if let Some(targets) = meta.targets.as_ref() {
        let labels: Vec<&str> = targets
            .iter()
            .map(|t| t.label.as_str())
            .filter(|l| !l.is_empty())
            .collect();
        if !labels.is_empty() {
            parts.push(labels.join(", "));
        }
    }
    let count = meta.action_count.as_ref().and_then(|n| n.as_u64());
    let unique_steps: Vec<&str> = meta
        .steps
        .as_ref()
        .map(|list| {
            let mut seen = Vec::new();
            for s in list {
                if !seen.contains(&s.as_str()) {
                    seen.push(s.as_str());
                }
                if seen.len() >= 4 {
                    break;
                }
            }
            seen
        })
        .unwrap_or_default();
    if let Some(n) = count.filter(|n| *n > 0) {
        let noun = if n == 1 { "action" } else { "actions" };
        if unique_steps.is_empty() {
            parts.push(format!("{n} {noun}"));
        } else {
            parts.push(format!("{n} {noun} ({})", unique_steps.join(", ")));
        }
    } else if !unique_steps.is_empty() {
        parts.push(unique_steps.join(", "));
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" · ");
    let clipped: String = joined.chars().take(180).collect();
    (!clipped.is_empty()).then_some(clipped)
}

/// Format a concise single-line summary for a `goat_run` row from its recorded inner calls.
pub fn format_code_run_summary(
    calls: &[crate::tool_output_meta::CodeRunInnerCall],
    total: Option<u32>,
    title: Option<&str>,
) -> Option<String> {
    let count = total
        .map(u64::from)
        .unwrap_or(calls.len() as u64)
        .max(calls.len() as u64);
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = validate_safe_cell_title_str(title) {
        parts.push(t);
    }
    if count > 0 {
        let mut unique: Vec<&str> = Vec::new();
        let mut has_more = false;
        for call in calls {
            if !unique.contains(&call.path.as_str()) {
                if unique.len() < 4 {
                    unique.push(call.path.as_str());
                } else {
                    has_more = true;
                }
            }
        }
        let noun = if count == 1 { "call" } else { "calls" };
        if unique.is_empty() {
            parts.push(format!("{count} {noun}"));
        } else {
            let suffix = if has_more { ", …" } else { "" };
            parts.push(format!("{count} {noun} ({}{suffix})", unique.join(", ")));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" · ");
    let clipped: String = joined.chars().take(180).collect();
    (!clipped.is_empty()).then_some(clipped)
}

/// True when a tool call is either a screen cell (`goat_screen_run`) or a Universal Code Mode
/// cell (`goat_run` / `code.run`). Use this for shared fail-closed cell permission gating.
pub fn is_cell_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    is_code_run_tool_call(name, input) || is_screen_tool_call(name, input)
}

pub const VAULT_STORE_REDACTED: &str = "[redacted:vault.store]";

/// An approval or bridge command can echo even a refused call in free text.
pub fn redact_vault_call_text(text: &mut String) -> bool {
    if text == VAULT_STORE_REDACTED {
        return true;
    }
    let mut vault = routing::vault_text(text);
    if text.trim_start().starts_with('{')
        && let Some(mut call) = parse_string_arguments(text)
    {
        if goat_call_target(&call).is_object() {
            vault = is_vault_call(None, &call);
        }
        wipe(&mut call);
    }
    if vault {
        text.zeroize();
        text.push_str(VAULT_STORE_REDACTED);
    }
    vault
}

pub(super) fn wipe(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe),
        Value::Object(map) => {
            for (mut key, mut v) in std::mem::take(map) {
                key.zeroize();
                wipe(&mut v);
            }
        }
        _ => {}
    }
}

impl TurnItem {
    /// Keep screen source, input, output and untrusted provider labels out of GOAT frames and logs
    /// while preserving safe GOAT 1-grade metadata (`title`, bound targets, step receipts) on
    /// `goat_screen_run`. Universal Code Mode (`goat_run` / `code.run`) is kept distinct from
    /// `goat_screen_run`: raw JS `code` is stripped from `input`, while `tool_name`, `title`,
    /// `tool_summary`, `output`, and `output_meta` (`innerCalls`) are preserved.
    pub fn redact_screen_tool(&mut self) {
        if let TurnItemBody::CommandExecution {
            input,
            command_actions,
            output,
            output_omitted,
            ..
        } = &mut self.body
            && (input == VAULT_STORE_REDACTED
                || input.contains("acp-mcp-call") && redact_vault_call_text(input))
        {
            self.title.zeroize();
            self.title = Some("Vault".into());
            *command_actions = None;
            output.zeroize();
            *output_omitted = None;
            return;
        }
        let TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            output_omitted,
            tool_summary,
            output_meta,
        } = &mut self.body
        else {
            return;
        };
        if input.as_str() == Some(VAULT_STORE_REDACTED)
            || is_vault_call(tool_name.as_deref(), input)
        {
            wipe(input);
            output.iter_mut().for_each(wipe);
            self.title.zeroize();
            tool_summary.zeroize();
            self.title = Some("Vault".into());
            *tool_name = None;
            *input = serde_json::Value::from(VAULT_STORE_REDACTED);
            *output = None;
            *output_omitted = None;
            *output_meta = None;
            return;
        }
        if is_code_run_tool_call(tool_name.as_deref(), input) {
            let safe_title = extract_safe_cell_title(input);
            *input = sanitize_code_run_input(input);
            if matches!(self.title.as_deref(), None | Some("Screen tool"))
                && let Some(title) = safe_title
            {
                self.title = Some(title);
            }
            return;
        }
        if !is_screen_tool_call(tool_name.as_deref(), input) {
            return;
        }
        if is_unresolved_goat_call(tool_name.as_deref(), input) {
            // Not GOAT's screen tool, but its target is unknown and could be: drop everything it
            // carried, as for a screen call, and say what it is.
            self.title = Some(UNRESOLVED_GOAT_CALL_TITLE.into());
            *tool_name = Some("goat_call".into());
            *input = serde_json::Value::Null;
            *output = None;
            *output_omitted = None;
            *tool_summary = None;
            *output_meta = None;
            return;
        }
        let existing_meta = output_meta
            .as_deref()
            .and_then(|m| m.screen_run.as_ref())
            .and_then(sanitize_screen_run_meta);
        let safe_title = extract_safe_cell_title(input)
            .or_else(|| existing_meta.as_ref().and_then(|m| m.title.clone()));
        let merged_meta = match (existing_meta, safe_title.clone()) {
            (Some(mut meta), title) => {
                if title.is_some() {
                    meta.title = title;
                }
                sanitize_screen_run_meta(&meta)
            }
            (None, Some(title)) => Some(crate::tool_output_meta::ScreenRunMeta {
                title: Some(title),
                ..Default::default()
            }),
            (None, None) => None,
        };
        self.title = Some(safe_title.unwrap_or_else(|| "Screen tool".into()));
        *tool_name = Some("goat_screen_run".into());
        *input = serde_json::Value::Null;
        *output = None;
        *output_omitted = None;
        *tool_summary = merged_meta.as_ref().and_then(format_screen_run_summary);
        *output_meta = merged_meta.map(|sr| {
            Box::new(crate::tool_output_meta::CompactToolOutput {
                screen_run: Some(sr),
                ..Default::default()
            })
        });
    }
}
