use goat2_contracts::TurnItemBody;

use crate::core::Host;

pub(in crate::core) fn redact_approval_item(host: &Host, item: &mut goat2_contracts::TurnItem) {
    let TurnItemBody::ApprovalRequest {
        prompt,
        reason,
        options,
        ..
    } = &mut item.body
    else {
        return;
    };
    let values = &host.inner.approval_values;
    if let Some(title) = &mut item.title {
        *title = values.redact(title);
    }
    if let Some(prompt) = prompt {
        *prompt = values.redact(prompt);
    }
    if let Some(reason) = reason {
        *reason = values.redact(reason);
    }
    if let Some(options) = options {
        for option in options {
            option.label = values.redact(&option.label);
            if let Some(warning) = &mut option.warning {
                *warning = values.redact(warning);
            }
        }
    }
}

/// A tool's output with every live MCP secret value removed (the values the shared ruleset cannot
/// recognise: approval_values), before the store keeps it in the item's blob (owner 2026-12-01). A
/// dynamic tool's strings and keys are each redacted, so its JSON stays valid.
pub(in crate::core) fn redact_tool_output_values(host: &Host, body: &mut TurnItemBody) {
    let values = &host.inner.approval_values;
    match body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => *output = values.redact(output),
        TurnItemBody::DynamicTool {
            output: Some(output),
            ..
        } => redact_json_values(values, output),
        TurnItemBody::Handoff {
            summary: Some(summary),
            ..
        } => *summary = values.redact(summary),
        _ => {}
    }
}

fn redact_json_values(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &mut serde_json::Value,
) {
    use serde_json::Value;
    match value {
        Value::String(s) => *s = values.redact(s),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_values(values, item)),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                redact_json_values(values, &mut v);
                let mut key = values.redact(&key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
            }
        }
        _ => {}
    }
}

/// Whether a live MCP secret value occurs in any string or key of a tool's output.
pub(in crate::core) fn json_values_occur(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &serde_json::Value,
) -> bool {
    use serde_json::Value;
    match value {
        Value::String(s) => values.occurs_in(s),
        Value::Array(items) => items.iter().any(|item| json_values_occur(values, item)),
        Value::Object(map) => map
            .iter()
            .any(|(key, v)| values.occurs_in(key) || json_values_occur(values, v)),
        _ => false,
    }
}

/// [redact_json_values] into a new value, the original left as it is (the host keeps a cut
/// output's original for its reseal).
pub(in crate::core) fn json_values_redacted(
    values: &crate::secrets::approval_values::ApprovalValues,
    value: &serde_json::Value,
) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(values.redact(s)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| json_values_redacted(values, item))
                .collect(),
        ),
        Value::Object(source) => {
            let mut map = serde_json::Map::new();
            for (key, v) in source {
                let v = json_values_redacted(values, v);
                let mut key = values.redact(key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
            }
            Value::Object(map)
        }
        other => other.clone(),
    }
}
