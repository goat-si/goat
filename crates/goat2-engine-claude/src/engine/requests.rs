//! Answers to Claude control requests (permission results, MCP elicitation forms) and the mcp_set_servers payload.

use super::*;

/// Calls that are approved one at a time: one session rule for a GOAT dispatcher or for the screen
/// tool would let every later call of it skip `can_use_tool`, whatever that call does.
pub(super) fn is_approved_per_call(tool_name: &str, input: &Value) -> bool {
    tool_name == items::GOAT_CALL_TOOL
        || items::is_goat_run_mcp_call(tool_name, input)
        || goat2_contracts::is_screen_tool_call(Some(tool_name), input)
}

/// v1 `permissionResultFromDecision` + `toSessionPermissionUpdates` (`ClaudeApproval.ts:54-103`).
pub(super) fn permission_result(
    tool_name: &str,
    tool_use_id: &str,
    input: &Value,
    suggestions: Option<&Value>,
    answer: &RequestAnswer,
) -> Value {
    match answer.outcome {
        RequestOutcome::Accept => json!({
            "behavior": "allow",
            "updatedInput": input,
            "toolUseID": tool_use_id,
            "decisionClassification": "user_temporary",
        }),
        // Claude offers no "always" grant; v1 never lists it, so it is read as this session.
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways
            if is_approved_per_call(tool_name, input) =>
        {
            json!({
                "behavior": "allow",
                "updatedInput": input,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_temporary",
            })
        }
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways => {
            let mut updates: Vec<Value> = suggestions
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|suggestion| {
                            let mut suggestion = suggestion.clone();
                            if let Some(object) = suggestion.as_object_mut() {
                                object.insert("destination".into(), json!("session"));
                            }
                            suggestion
                        })
                        .collect()
                })
                .unwrap_or_default();
            if updates.is_empty() {
                updates.push(json!({
                    "type": "addRules",
                    "rules": [{"toolName": tool_name}],
                    "behavior": "allow",
                    "destination": "session",
                }));
            }
            json!({
                "behavior": "allow",
                "updatedInput": input,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_permanent",
                "updatedPermissions": updates,
            })
        }
        _ => {
            let cancel = answer.outcome == RequestOutcome::Cancel;
            let feedback = answer
                .text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let message = match feedback {
                Some(text) => format!("The user declined this tool call and said:\n{text}"),
                None if cancel => "User cancelled tool execution.".to_string(),
                None => "User declined tool execution.".to_string(),
            };
            let mut result = json!({
                "behavior": "deny",
                "message": message,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_reject",
            });
            if cancel {
                result["interrupt"] = json!(true);
            }
            result
        }
    }
}

/// Builds the Claude `mcp_set_servers` `servers` map and list of requested server names (GOAT v1
/// `ClaudeAdapterV2.ts:818-830` and `goatMcpServers.ts:5-17` @ `916b5ccc1b2`).
///
/// External entries colliding with `"goat"` (case-insensitive) are skipped, and built-in `"goat"`
/// is inserted LAST so it always wins.
pub(super) fn build_mcp_set_servers_payload(
    mcp_url: &str,
    mcp_token: &str,
    mcp_tool_timeout_ms: u64,
    external_mcp_servers: &[ResolvedExternalMcpServer],
) -> (Map<String, Value>, Vec<String>) {
    let mut servers = Map::new();
    let mut requested = Vec::new();
    for server in external_mcp_servers {
        if server.is_reserved_goat_name() {
            continue;
        }
        let entry = match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => json!({
                "type": "stdio",
                "command": command,
                "args": args,
                "env": env,
            }),
            ExternalMcpTransport::Http { url, headers } => json!({
                "type": "http",
                "url": url,
                "headers": headers,
            }),
        };
        if !servers.contains_key(&server.provider_name) {
            requested.push(server.provider_name.clone());
        }
        servers.insert(server.provider_name.clone(), entry);
    }
    if !mcp_url.is_empty() {
        servers.insert(
            "goat".to_string(),
            json!({
                "type": "http",
                "url": mcp_url,
                "headers": {"Authorization": format!("Bearer {mcp_token}")},
                "timeout": mcp_tool_timeout_ms,
            }),
        );
        requested.push("goat".to_string());
    }
    (servers, requested)
}

pub(super) use goat2_engine_api::{
    mcp_elicitation_answers_to_content as elicitation_answers_to_content,
    mcp_elicitation_default_content as elicitation_default_content,
    mcp_elicitation_form_questions as elicitation_form_questions,
};
