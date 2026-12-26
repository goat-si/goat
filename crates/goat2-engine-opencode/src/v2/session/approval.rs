//! Approval copy for OpenCode 2 permission requests.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/permissions.ts:26-59,132-151`
//! (`isScreenPermissionAction`, `isNonCacheablePermissionAction`, `formatOpenCode2Approval`).

use serde_json::{Map, Value, json};

use crate::common::approval_text::{Ask, describe, options};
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
    /// Prompt and reason are the whole command or target.
    pub exact: bool,
}

impl Formatted {
    /// The approval item body for request id.
    pub(super) fn body(&self, id: &str, request_kind: &str) -> Map<String, Value> {
        let mut body = Map::from_iter([
            ("requestId".to_owned(), json!(id)),
            ("requestKind".to_owned(), json!(request_kind)),
            ("prompt".to_owned(), json!(self.prompt)),
            ("options".to_owned(), json!(options(self.non_cacheable))),
        ]);
        if let Some(reason) = &self.reason {
            body.insert("reason".into(), json!(reason));
        }
        if self.exact {
            body.insert("exact".into(), json!(true));
        }
        body
    }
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
        exact: false,
    }
}

/// `permissions.ts:132-151` `formatOpenCode2Approval`: `tool` is the tracked tool with its input. An ordinary request
/// shows the command, file or resource it is about ([describe]). A GOAT tool keeps its fixed copy without the input.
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
    let resources: Vec<&str> = request
        .get("resources")
        .and_then(Value::as_array)
        .map(|resources| resources.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let described = (!non_cacheable)
        .then(|| {
            describe(&Ask {
                permission: action,
                tool: tool.map(|(name, _)| name),
                inputs: &inputs,
                patterns: &resources,
            })
        })
        .flatten();
    let asker = tool.filter(|(name, _)| !name.is_empty()).map(|(name, _)| {
        if clean_call.is_empty() {
            format!("Tool: {}", sanitize_approval_part(name))
        } else {
            format!("Tool: {}; call {clean_call}", sanitize_approval_part(name))
        }
    });
    let Some(described) = described else {
        let action = sanitize_approval_part(action);
        return Formatted {
            summary: format!("OpenCode {action} approval"),
            prompt: format!(
                "OpenCode {} approval",
                if clean_verified.is_empty() {
                    &action
                } else {
                    &clean_verified
                }
            ),
            reason: asker,
            non_cacheable,
            exact: false,
        };
    };
    let reason: Vec<String> = asker.into_iter().chain(described.detail).collect();
    Formatted {
        summary: described.prompt.clone(),
        prompt: described.prompt,
        reason: (!reason.is_empty()).then(|| reason.join("; ")),
        non_cacheable,
        exact: described.exact,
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
        assert_eq!(formatted.summary, "ls");
        assert_eq!(formatted.prompt, "ls");
        assert_eq!(formatted.reason.as_deref(), Some("Tool: bash; call call-1"));
        assert!(!formatted.non_cacheable);
        let body = Value::Object(formatted.body("p", "command"));
        assert_eq!(body["exact"], true);
        assert_eq!(body["options"].as_array().map(Vec::len), Some(3));
        let named = format(
            &json!({"id": "p", "action": "edit", "resources": ["src/a.rs"]}),
            None,
            None,
        );
        assert_eq!(named.prompt, "Edit src/a.rs");
        let bare = format(&json!({"id": "p", "action": "edit"}), None, None);
        assert_eq!(
            (bare.prompt.as_str(), bare.reason),
            ("OpenCode edit approval", None)
        );
    }

    #[test]
    fn an_unknown_action_name_is_cleaned_before_it_is_shown() {
        let action = format!("x\u{1b}[2K\n{}", "long ".repeat(500));
        let shown = format(&json!({"id": "p", "action": action}), None, None);
        for text in [&shown.summary, &shown.prompt] {
            assert!(
                !text.contains(['\u{1b}', '\n']) && text.len() < 200,
                "{text:?}"
            );
        }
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
        let input = json!({"command": "secret plan"});
        let run = format(
            &json!({"id": "p", "action": "mcp"}),
            Some(("goat-t_goat_run", &input)),
            Some("goat-t"),
        );
        assert!(run.non_cacheable, "{run:?}");
        assert!(!format!("{run:?}").contains("secret plan"));
        for goat in [&screen, &run] {
            let body = Value::Object(goat.body("p", "command"));
            assert!(body.get("exact").is_none());
            assert_eq!(
                body["options"],
                json!([{"decision": "accept", "label": "Approve"}, {"decision": "decline", "label": "Decline"}])
            );
        }
        assert!(format(&json!({"id": "p", "action": "srv.goat_call"}), None, None).non_cacheable);
    }
}
