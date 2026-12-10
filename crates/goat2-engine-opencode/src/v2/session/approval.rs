//! Approval copy for OpenCode 2 permission requests.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/permissions.ts:26-59,132-151`
//! (`isScreenPermissionAction`, `isNonCacheablePermissionAction`, `formatOpenCode2Approval`).

use serde_json::Value;

use crate::common::screen_approval::{
    GoatScreenCallKind, detect_goat_screen_call, format_goat_screen_approval,
    is_non_cacheable_goat_approval, sanitize_approval_part,
};

/// What GOAT shows for one approval (`screenApproval.ts` `FormattedApproval`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Formatted {
    pub summary: String,
    pub prompt: String,
    pub reason: Option<String>,
    pub non_cacheable: bool,
}

const RUNNERS: [&str; 4] = ["goat_screen_run", "goat_call", "goat_run", "goat_code_run"];

/// `permissions.ts:26-34` `isScreenPermissionAction`.
fn is_screen_action(action: &str) -> bool {
    let lower = action.trim().to_lowercase();
    lower == "goat_screen_run"
        || ["_", ".", "/"]
            .iter()
            .any(|sep| lower.ends_with(&format!("{sep}goat_screen_run")))
}

/// `permissions.ts:36-55` `isNonCacheablePermissionAction`.
fn is_non_cacheable_action(action: &str) -> bool {
    let lower = action.trim().to_lowercase();
    is_non_cacheable_goat_approval(&[action], None)
        || RUNNERS.iter().any(|name| {
            ["_", ".", "/"]
                .iter()
                .any(|sep| lower.ends_with(&format!("{sep}{name}")))
        })
}

fn from_screen(value: &Value) -> Formatted {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Formatted {
        summary: text("summary"),
        prompt: text("prompt"),
        reason: value
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
        non_cacheable: true,
    }
}

/// `permissions.ts:132-151` `formatOpenCode2Approval`: `tool` is the tracked tool's name and input.
pub(super) fn format(
    request: &Value,
    tool: Option<(&str, &Value)>,
    goat_server: Option<&str>,
) -> Formatted {
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let action = request
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let call_id = request
        .get("source")
        .and_then(|source| source.get("id"))
        .and_then(Value::as_str)
        .unwrap_or(id);
    let mut candidates = vec![action];
    if let Some((name, _)) = tool {
        candidates.push(name);
    }
    let mut inputs = Vec::new();
    if let Some((_, input)) = tool {
        inputs.push(input.clone());
    }
    if let Some(metadata) = request.get("metadata") {
        inputs.push(metadata.clone());
    }
    if let Some(screen) = detect_goat_screen_call(&candidates, &inputs, &[], goat_server) {
        return from_screen(&format_goat_screen_approval(screen, call_id));
    }
    if is_screen_action(action) && goat_server.is_none() {
        return from_screen(&format_goat_screen_approval(
            GoatScreenCallKind::Direct,
            call_id,
        ));
    }
    let verified = tool.map_or(action, |(name, _)| name);
    let clean_verified = sanitize_approval_part(verified);
    let clean_call = sanitize_approval_part(call_id);
    let non_cacheable =
        is_non_cacheable_action(action) || is_non_cacheable_goat_approval(&candidates, goat_server);
    Formatted {
        summary: format!("OpenCode {action} approval"),
        prompt: format!(
            "OpenCode {} approval",
            if clean_verified.is_empty() {
                action
            } else {
                &clean_verified
            }
        ),
        reason: tool.filter(|(name, _)| !name.is_empty()).map(|(name, _)| {
            if clean_call.is_empty() {
                format!("Tool: {}", sanitize_approval_part(name))
            } else {
                format!("Tool: {}; call {clean_call}", sanitize_approval_part(name))
            }
        }),
        non_cacheable,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ordinary_approvals_name_the_action_and_the_tool() {
        let request = json!({"id": "p", "action": "shell", "source": {"id": "call-1"}});
        let input = json!({"command": "ls"});
        let formatted = format(&request, Some(("bash", &input)), None);
        assert_eq!(formatted.summary, "OpenCode shell approval");
        assert_eq!(formatted.prompt, "OpenCode bash approval");
        assert_eq!(formatted.reason.as_deref(), Some("Tool: bash; call call-1"));
        assert!(!formatted.non_cacheable);
        let bare = format(&json!({"id": "p", "action": "edit"}), None, None);
        assert_eq!(
            (bare.prompt.as_str(), bare.reason),
            ("OpenCode edit approval", None)
        );
    }

    #[test]
    fn goat_runners_are_screen_or_never_cached() {
        let screen = format(
            &json!({"id": "p", "action": "goat-t_goat_screen_run"}),
            None,
            Some("goat-t"),
        );
        assert_eq!(screen.summary, "Screen tool");
        assert!(screen.non_cacheable);
        let direct = format(
            &json!({"id": "p", "action": "x/goat_screen_run"}),
            None,
            None,
        );
        assert_eq!(direct.summary, "Screen tool");
        let input = json!({});
        let run = format(
            &json!({"id": "p", "action": "mcp"}),
            Some(("goat-t_goat_run", &input)),
            Some("goat-t"),
        );
        assert!(run.non_cacheable, "{run:?}");
        assert!(format(&json!({"id": "p", "action": "srv.goat_call"}), None, None).non_cacheable);
    }
}
