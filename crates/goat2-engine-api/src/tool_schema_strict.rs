//! Fail-closed OpenAI function-tool strict schema emission.
//!
//! Strict mode is safe to request only after the provider supports it and the host has wired both
//! streamed argument validation and permission/D5 policy mediation. A per-provider preference is
//! a preference on an already verified route, never evidence that the route is verified.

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

/// Resolves the value to emit, or `None` to omit `strict` on an unverified route.
pub fn resolve_openai_tool_strict(route: &ToolSchemaStrictRoute) -> Option<bool> {
    if route.supports_strict_mode != Some(true)
        || !route.host_argument_validation_wired
        || !route.permission_mediation_wired
    {
        return None;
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
                        let actual = resolve_openai_tool_strict(&route(
                            supports,
                            validation,
                            mediation,
                            override_value,
                        ));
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
            assert_eq!(resolve_openai_tool_strict(&unverified), None);
        }
        assert_eq!(
            resolve_openai_tool_strict(&route(Some(true), true, true, Some(true))),
            Some(true)
        );
        assert_eq!(
            resolve_openai_tool_strict(&route(Some(true), true, true, None)),
            Some(false)
        );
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
        assert_eq!(resolve_openai_tool_strict(&LIVE_ROUTE), None);
        let mut tool = json!({"type": "function", "name": "lookup", "strict": true});
        apply_openai_tool_strict(&mut tool, resolve_openai_tool_strict(&LIVE_ROUTE));
        assert_eq!(tool, json!({"type": "function", "name": "lookup"}));
    }
}
