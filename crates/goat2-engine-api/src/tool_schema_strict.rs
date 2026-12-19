//! Fail-closed OpenAI function-tool strict schema emission.
//!
//! Strict mode is safe to request only after the provider supports it and the host has wired both
//! streamed argument validation and permission/D5 policy mediation. A per-provider preference is
//! a preference on an already verified route, never evidence that the route is verified.
//!
//! Only a tool whose authoritative metadata says it only reads may get `strict: false`: the GOAT
//! catalog's `effect: "read"` or an MCP tool's `readOnlyHint: true` (the same fail-closed rule
//! as `tool_approval_policy`'s always-allow). Every other tool (write, destructive, unknown,
//! `destructiveHint: true`, or a name that reads as deleting, handing off, `pull_request.action`,
//! approving, permissions or credentials: [is_strict_protected]) gets `strict: true` on a verified
//! route whatever the provider prefers. An unverified route omits the key for every tool.

use serde_json::Value;

/// The provider and host facts needed before an OpenAI tool may carry a `strict` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolSchemaStrictRoute {
    pub supports_strict_mode: Option<bool>,
    pub host_argument_validation_wired: bool,
    pub permission_mediation_wired: bool,
    /// Per-provider override. `None` uses the safe default (`false`) on a verified route.
    pub tool_schema_strict: Option<bool>,
}

/// Today's live route is unverified: no provider serializer wires
/// [`crate::tool_assembler::StreamingToolCallAssembler`], so host argument validation and
/// permission mediation are not connected to streamed tool calls. Keep every field conservative.
pub const LIVE_ROUTE: ToolSchemaStrictRoute = ToolSchemaStrictRoute {
    supports_strict_mode: None,
    host_argument_validation_wired: false,
    permission_mediation_wired: false,
    tool_schema_strict: None,
};

/// Who the tool is, as far as strict mode cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolStrictIdentity<'a> {
    /// The tool's name as the model sees it (`delete_thread`, `pull_request.action`,
    /// `mcp__goat__handoff_create`, `deleteThread`, ...).
    pub name: &'a str,
    /// Authoritative metadata says the tool only reads: the GOAT catalog entry's `effect` is
    /// `read`, or the MCP tool declares `readOnlyHint: true`. False when unknown.
    pub read_only: bool,
    /// The MCP `destructiveHint` annotation, when the tool declares one.
    pub destructive_hint: Option<bool>,
}

impl<'a> ToolStrictIdentity<'a> {
    /// A GOAT catalog tool: `effect` is the entry's `read` / `write` / `destructive`.
    pub fn from_catalog_effect(name: &'a str, effect: Option<&str>) -> Self {
        Self {
            name,
            read_only: effect == Some("read"),
            destructive_hint: (effect == Some("destructive")).then_some(true),
        }
    }
}

/// Word stems that mark a destructive or security tool. A name token starting with one of them
/// protects the tool; a false match only keeps a tool strict, never loosens one.
pub const STRICT_PROTECTED_STEMS: &[&str] = &[
    "delet",
    "remov",
    "destroy",
    "purg",
    "wipe",
    "eras",
    "drop",
    "truncat",
    "revok",
    "kill",
    "terminat",
    "reset",
    "force",
    "merg",
    "handoff",
    "approv",
    "deny",
    "denied",
    "decision",
    "consent",
    "grant",
    "permission",
    "escalat",
    "elevat",
    // A prefix covers sudo and sudoers tools alike.
    "sud",
    "secret",
    "credential",
    "password",
    "token",
    "authoriz",
    "authenticat",
    "login",
    "logout",
    "vault",
    "uninstall",
];
/// Token sequences that protect a tool as a whole (`pull_request.action` merges and closes).
pub const STRICT_PROTECTED_SEQUENCES: &[&[&str]] = &[&["pull", "request", "action"]];

/// The lowercase words of a tool name: split at every non-alphanumeric character and at each
/// lower-to-upper camelCase step (`pullRequest.action` -> `pull`, `request`, `action`).
fn name_tokens(name: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            previous_lower = false;
            continue;
        }
        if c.is_uppercase() && previous_lower && !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
        previous_lower = c.is_lowercase() || c.is_ascii_digit();
        current.extend(c.to_lowercase());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Whether the tool must never get `strict: false`: it is not known to only read, it declares
/// `destructiveHint: true`, it has no name to judge by, or its name reads as deleting, handing
/// off, acting on a pull request, approving, or touching permissions or credentials.
pub fn is_strict_protected(tool: &ToolStrictIdentity<'_>) -> bool {
    if !tool.read_only || tool.destructive_hint == Some(true) {
        return true;
    }
    let tokens = name_tokens(tool.name);
    if tokens.is_empty() {
        return true;
    }
    let stem = |t: &String| STRICT_PROTECTED_STEMS.iter().any(|s| t.starts_with(s));
    let sequence = |seq: &&[&str]| {
        tokens
            .windows(seq.len())
            .any(|w| w.iter().zip(seq.iter()).all(|(t, s)| t == s))
    };
    tokens.iter().any(stem) || STRICT_PROTECTED_SEQUENCES.iter().any(sequence)
}

/// Resolves the value to emit for `tool`, or `None` to omit `strict` on an unverified route.
/// A protected tool ([is_strict_protected]) is `Some(true)` on a verified route, even when the
/// provider prefers `strict: false`.
pub fn resolve_openai_tool_strict(
    route: &ToolSchemaStrictRoute,
    tool: &ToolStrictIdentity<'_>,
) -> Option<bool> {
    if route.supports_strict_mode != Some(true)
        || !route.host_argument_validation_wired
        || !route.permission_mediation_wired
    {
        return None;
    }
    if is_strict_protected(tool) {
        return Some(true);
    }
    Some(route.tool_schema_strict.unwrap_or(false))
}

/// Applies strict mode to either OpenAI function-tool JSON shape.
///
/// Chat tools (`{type: "function", function: {...}}`) carry the key on `function`; flat
/// Responses tools (`{type: "function", name, parameters}`) carry it at the top level. Passing
/// `None` removes stale keys from both locations so an unverified route cannot emit one.
pub fn apply_openai_tool_strict(tool: &mut Value, strict: Option<bool>) {
    let Some(object) = tool.as_object_mut() else {
        return;
    };
    if object.get("function").is_some_and(Value::is_object) {
        object.remove("strict");
        if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            match strict {
                Some(value) => {
                    function.insert("strict".into(), Value::Bool(value));
                }
                None => {
                    function.remove("strict");
                }
            }
        }
    } else {
        match strict {
            Some(value) => {
                object.insert("strict".into(), Value::Bool(value));
            }
            None => {
                object.remove("strict");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LOOKUP: ToolStrictIdentity<'static> = ToolStrictIdentity {
        name: "lookup",
        read_only: true,
        destructive_hint: None,
    };

    fn named(name: &str) -> ToolStrictIdentity<'_> {
        // Read-only by metadata, so only the name rules can protect it.
        ToolStrictIdentity {
            name,
            read_only: true,
            destructive_hint: None,
        }
    }

    fn route(
        supports_strict_mode: Option<bool>,
        host_argument_validation_wired: bool,
        permission_mediation_wired: bool,
        tool_schema_strict: Option<bool>,
    ) -> ToolSchemaStrictRoute {
        ToolSchemaStrictRoute {
            supports_strict_mode,
            host_argument_validation_wired,
            permission_mediation_wired,
            tool_schema_strict,
        }
    }

    #[test]
    fn resolution_covers_every_route_combination() {
        for supports in [None, Some(false), Some(true)] {
            for validation in [false, true] {
                for mediation in [false, true] {
                    for override_value in [None, Some(false), Some(true)] {
                        let actual = resolve_openai_tool_strict(
                            &route(supports, validation, mediation, override_value),
                            &LOOKUP,
                        );
                        let verified = supports == Some(true) && validation && mediation;
                        let expected = verified.then_some(override_value.unwrap_or(false));
                        assert_eq!(
                            actual, expected,
                            "supports={supports:?}, validation={validation}, mediation={mediation}, override={override_value:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn an_override_cannot_force_emission_on_an_unverified_route() {
        for unverified in [
            route(None, true, true, Some(true)),
            route(Some(false), true, true, Some(true)),
            route(Some(true), false, true, Some(true)),
            route(Some(true), true, false, Some(true)),
            route(Some(true), false, false, Some(true)),
        ] {
            assert_eq!(resolve_openai_tool_strict(&unverified, &LOOKUP), None);
        }
        assert_eq!(
            resolve_openai_tool_strict(&route(Some(true), true, true, Some(true)), &LOOKUP),
            Some(true)
        );
        assert_eq!(
            resolve_openai_tool_strict(&route(Some(true), true, true, None), &LOOKUP),
            Some(false)
        );
    }

    /// Destructive and security tools, in every naming style the routes use.
    const PROTECTED: &[&str] = &[
        "delete_thread",
        "thread.delete",
        "deleteThread",
        "artifact.delete",
        "mcp__goat__artifact_delete",
        "remove_worktree",
        "handoff.create",
        "mcp__goat_direct__handoff_create",
        "goat_handoff_create",
        "pull_request.action",
        "pull_request_action",
        "pullRequestAction",
        "mcp__goat__goat_pull_request_action",
        "approve_request",
        "approval.respond",
        "request_approval",
        "deny_permission",
        "decision.request",
        "permissions.grant",
        "revoke_token",
        "secret.write",
        "kill_process",
        "git_force_push",
        "merge_branch",
        "sudoers.read",
        "sudo.list_allowed_commands",
    ];

    #[test]
    fn destructive_and_security_tools_never_get_strict_false() {
        for name in PROTECTED {
            let tool = named(name);
            assert!(is_strict_protected(&tool), "{name} is protected");
            for supports in [None, Some(false), Some(true)] {
                for validation in [false, true] {
                    for mediation in [false, true] {
                        for override_value in [None, Some(false), Some(true)] {
                            let r = route(supports, validation, mediation, override_value);
                            let actual = resolve_openai_tool_strict(&r, &tool);
                            assert_ne!(actual, Some(false), "{name} on {r:?}");
                            let verified = supports == Some(true) && validation && mediation;
                            assert_eq!(actual, verified.then_some(true), "{name} on {r:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_provider_preferring_strict_false_still_keeps_protected_tools_strict() {
        let loose = route(Some(true), true, true, Some(false));
        assert_eq!(resolve_openai_tool_strict(&loose, &LOOKUP), Some(false));
        for name in [
            "thread.delete",
            "handoff.create",
            "pull_request.action",
            "approve",
        ] {
            let mut tool = json!({"type": "function", "name": name, "parameters": {}});
            apply_openai_tool_strict(&mut tool, resolve_openai_tool_strict(&loose, &named(name)));
            assert_eq!(tool["strict"], json!(true), "{name}");
        }
    }

    #[test]
    fn a_destructive_hint_or_a_missing_name_protects_the_tool() {
        let hinted = ToolStrictIdentity {
            name: "lookup",
            read_only: true,
            destructive_hint: Some(true),
        };
        assert!(is_strict_protected(&hinted));
        assert!(is_strict_protected(&named("")));
        assert!(is_strict_protected(&named("__")));
        let not_hinted = ToolStrictIdentity {
            name: "lookup",
            read_only: true,
            destructive_hint: Some(false),
        };
        assert!(!is_strict_protected(&not_hinted));
    }

    /// Fail closed: a tool not known to only read stays strict, whatever its name says
    /// (`memory.forget`, `storage.clean`, `machine.trust` and any unknown tool).
    #[test]
    fn a_tool_not_known_to_only_read_stays_strict() {
        let verified_loose = route(Some(true), true, true, Some(false));
        for name in [
            "memory.forget",
            "storage.clean",
            "machine.trust",
            "lookup",
            "thread.read",
        ] {
            for effect in [None, Some("write"), Some("destructive"), Some("other")] {
                let tool = ToolStrictIdentity::from_catalog_effect(name, effect);
                assert!(is_strict_protected(&tool), "{name} {effect:?}");
                assert_eq!(
                    resolve_openai_tool_strict(&verified_loose, &tool),
                    Some(true)
                );
            }
        }
        let read = ToolStrictIdentity::from_catalog_effect("thread.read", Some("read"));
        assert!(!is_strict_protected(&read));
        assert_eq!(
            resolve_openai_tool_strict(&verified_loose, &read),
            Some(false)
        );
        let destructive = ToolStrictIdentity::from_catalog_effect("x", Some("destructive"));
        assert_eq!(destructive.destructive_hint, Some(true));
    }

    #[test]
    fn ordinary_tools_follow_the_provider_preference() {
        for name in [
            "lookup",
            "thread.read",
            "pull_request.read",
            "pull_request.list",
            "web_search",
            "file_read",
            "list_models",
            "requestStatus",
        ] {
            assert!(!is_strict_protected(&named(name)), "{name} is ordinary");
            let r = route(Some(true), true, true, None);
            assert_eq!(resolve_openai_tool_strict(&r, &named(name)), Some(false));
        }
    }

    #[test]
    fn camel_case_and_separators_split_into_words() {
        assert_eq!(
            name_tokens("pullRequest.action"),
            ["pull", "request", "action"]
        );
        assert_eq!(
            name_tokens("mcp__goat__thread_send"),
            ["mcp", "goat", "thread", "send"]
        );
        assert_eq!(name_tokens("HTTPGet"), ["httpget"]);
        assert!(name_tokens("..").is_empty());
    }

    #[test]
    fn applies_to_the_chat_function_object() {
        let mut tool = json!({
            "type": "function",
            "strict": true,
            "function": {"name": "lookup", "parameters": {"type": "object"}, "strict": false}
        });
        apply_openai_tool_strict(&mut tool, Some(true));
        assert_eq!(tool["function"]["strict"], json!(true));
        assert!(tool.get("strict").is_none());

        apply_openai_tool_strict(&mut tool, Some(false));
        assert_eq!(tool["function"]["strict"], json!(false));
    }

    #[test]
    fn applies_to_the_flat_responses_object() {
        let mut tool = json!({"type": "function", "name": "lookup", "parameters": {}});
        apply_openai_tool_strict(&mut tool, Some(true));
        assert_eq!(tool["strict"], json!(true));
        apply_openai_tool_strict(&mut tool, Some(false));
        assert_eq!(tool["strict"], json!(false));
    }

    #[test]
    fn none_removes_stale_strict_keys_from_both_shapes() {
        let mut chat = json!({
            "type": "function",
            "strict": true,
            "function": {"name": "lookup", "strict": true}
        });
        apply_openai_tool_strict(&mut chat, None);
        assert!(chat.get("strict").is_none());
        assert!(chat["function"].get("strict").is_none());

        let mut responses = json!({"type": "function", "name": "lookup", "strict": true});
        apply_openai_tool_strict(&mut responses, None);
        assert!(responses.get("strict").is_none());
    }

    #[test]
    fn non_objects_are_left_unchanged() {
        let mut tool = json!(null);
        apply_openai_tool_strict(&mut tool, Some(true));
        assert_eq!(tool, json!(null));
    }

    #[test]
    fn live_route_never_emits_strict() {
        assert_eq!(resolve_openai_tool_strict(&LIVE_ROUTE, &LOOKUP), None);
        let delete = named("thread.delete");
        assert_eq!(resolve_openai_tool_strict(&LIVE_ROUTE, &delete), None);
        let mut tool = json!({"type": "function", "name": "lookup", "strict": true});
        apply_openai_tool_strict(&mut tool, resolve_openai_tool_strict(&LIVE_ROUTE, &LOOKUP));
        assert_eq!(tool, json!({"type": "function", "name": "lookup"}));
    }
}
