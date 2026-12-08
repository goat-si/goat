//! Answers to Claude control requests (permission results, MCP elicitation forms) and the mcp_set_servers payload.

use super::*;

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
        // For `mcp__goat__goat_call` and `mcp__goat__goat_run`, never emit session-wide
        // `updatedPermissions` so approving one write target cannot bypass `can_use_tool` for
        // later destructive targets.
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways
            if tool_name == items::GOAT_CALL_TOOL
                || items::is_goat_run_mcp_call(tool_name, input) =>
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

pub(super) fn elicitation_form_questions(
    schema: &Value,
    fallback_message: &str,
) -> Vec<goat2_contracts::UserInputQuestion> {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    if props.is_empty() {
        return Vec::new();
    }
    let required: std::collections::HashSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    props
        .iter()
        .map(|(key, field)| {
            let header = field
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(key.as_str())
                .to_owned();
            let question = field
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if props.len() == 1 {
                        fallback_message.to_owned()
                    } else {
                        header.clone()
                    }
                });
            let mut options = Vec::new();
            if let Some(one_of) = field.get("oneOf").and_then(Value::as_array) {
                for entry in one_of {
                    if let Some(val) = entry.get("const").and_then(Value::as_str) {
                        let label = entry
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(val)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(val.to_owned()),
                            preview: None,
                        });
                    }
                }
            } else if let Some(enums) = field.get("enum").and_then(Value::as_array) {
                let enum_names = field.get("enumNames").and_then(Value::as_array);
                for (idx, val) in enums.iter().enumerate() {
                    if let Some(v) = val.as_str() {
                        let label = enum_names
                            .and_then(|n| n.get(idx))
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(v)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(v.to_owned()),
                            preview: None,
                        });
                    }
                }
            } else if field.get("type").and_then(Value::as_str) == Some("boolean") {
                for (val, label) in [("true", "Yes"), ("false", "No")] {
                    options.push(goat2_contracts::UserInputOption {
                        label: label.to_owned(),
                        description: label.to_owned(),
                        value: Some(val.to_owned()),
                        preview: None,
                    });
                }
            }
            let allow_custom_answer = options.is_empty();
            let initial_answer = field.get("default").and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
            goat2_contracts::UserInputQuestion {
                id: key.clone(),
                header,
                question,
                options,
                multi_select: Some(false),
                allow_custom_answer: Some(allow_custom_answer),
                initial_answer,
                required: Some(required.contains(key.as_str())),
            }
        })
        .collect()
}

pub(super) fn elicitation_default_content(schema: &Value) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (key, field) in props {
            if let Some(def) = field.get("default").filter(|v| !v.is_null()) {
                out.insert(key.clone(), def.clone());
            }
        }
    }
    out
}

pub(super) fn elicitation_answers_to_content(
    schema: &Value,
    answers: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut out = elicitation_default_content(schema);
    let props = schema.get("properties").and_then(Value::as_object);
    for (key, val) in answers {
        let field_type = props
            .and_then(|p| p.get(key))
            .and_then(|f| f.get("type"))
            .and_then(Value::as_str);
        let coerced = match (field_type, val) {
            (Some("boolean"), Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Value::Bool(true),
                "false" | "no" | "0" => Value::Bool(false),
                _ => val.clone(),
            },
            (Some("integer"), Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| val.clone()),
            (Some("number"), Value::String(s)) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| val.clone()),
            _ => val.clone(),
        };
        out.insert(key.clone(), coerced);
    }
    out
}
