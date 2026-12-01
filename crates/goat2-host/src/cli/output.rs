//! Output formatting for `--json` and human-readable CLI modes.
//!
//! All values pass through redaction before formatting so credentials never reach stdout/stderr.

use serde_json::{Map, Value, json};

use super::args::CliCommand;
use super::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};

/// Formats a [`CliOutcome`] for either compact `--json` output or human-readable output.
pub fn format_outcome(
    outcome: &CliOutcome,
    command: Option<&CliCommand>,
    json_mode: bool,
) -> CliOutput {
    if json_mode {
        format_json(outcome)
    } else {
        format_human(outcome, command)
    }
}

fn format_json(outcome: &CliOutcome) -> CliOutput {
    let mut payload = match outcome {
        CliOutcome::Applied(value) => {
            let mut redacted = value.clone();
            crate::control::redact_value(&mut redacted, &[]);
            match redacted {
                Value::Object(entries) => {
                    let mut map = Map::with_capacity(entries.len() + 1);
                    map.insert("status".to_owned(), Value::String("ok".to_owned()));
                    for (k, v) in entries {
                        if k != "status" {
                            map.insert(k, v);
                        }
                    }
                    Value::Object(map)
                }
                other => json!({
                    "status": "ok",
                    "value": other,
                }),
            }
        }
        CliOutcome::NeedsApproval {
            handoff_id,
            message,
            details,
        } => {
            let mut map = Map::new();
            map.insert(
                "status".to_owned(),
                Value::String("needs_approval".to_owned()),
            );
            if let Some(id) = handoff_id {
                map.insert(
                    "handoffId".to_owned(),
                    Value::String(crate::secrets::redact::redact_text(id)),
                );
            }
            map.insert(
                "message".to_owned(),
                Value::String(crate::secrets::redact::redact_text(message)),
            );
            if let Some(mut extra) = details.clone() {
                crate::control::redact_value(&mut extra, &[]);
                map.insert("details".to_owned(), extra);
            }
            Value::Object(map)
        }
        CliOutcome::Error { code, message } => json!({
            "status": "error",
            "code": crate::secrets::redact::redact_text(code),
            "message": crate::secrets::redact::redact_text(message),
        }),
    };

    crate::control::redact_value(&mut payload, &[]);
    let rendered = serde_json::to_string(&payload).unwrap_or_else(|_| {
        r#"{"status":"error","code":"format_error","message":"failed to serialize output"}"#
            .to_owned()
    });

    CliOutput {
        stdout: rendered,
        stderr: String::new(),
        exit_code: outcome.exit_code(),
    }
}

fn format_human(outcome: &CliOutcome, command: Option<&CliCommand>) -> CliOutput {
    match outcome {
        CliOutcome::Applied(value) => {
            let mut redacted = value.clone();
            crate::control::redact_value(&mut redacted, &[]);
            let raw = render_applied_human(&redacted, command);
            CliOutput {
                stdout: crate::secrets::redact::redact_text(&raw),
                stderr: String::new(),
                exit_code: EXIT_OK,
            }
        }
        CliOutcome::NeedsApproval {
            handoff_id,
            message,
            ..
        } => {
            let mut text = format!("Approval required: {message}");
            if let Some(id) = handoff_id {
                text.push_str(&format!("\nHandoff ID: {id}"));
            }
            CliOutput {
                stdout: crate::secrets::redact::redact_text(&text),
                stderr: String::new(),
                exit_code: EXIT_NEEDS_APPROVAL,
            }
        }
        CliOutcome::Error { code, message } => {
            let text = format!("error[{code}]: {message}");
            CliOutput {
                stdout: String::new(),
                stderr: crate::secrets::redact::redact_text(&text),
                exit_code: EXIT_ERROR,
            }
        }
    }
}

fn render_applied_human(value: &Value, command: Option<&CliCommand>) -> String {
    match command {
        Some(CliCommand::SettingsGet { key: Some(_) }) => {
            if let (Some(k), Some(v)) =
                (value.get("key").and_then(Value::as_str), value.get("value"))
            {
                return format!("{k} = {}", format_scalar_or_json(v));
            }
        }
        Some(CliCommand::SettingsGet { key: None }) => {
            if let Some(settings) = value.get("settings").and_then(Value::as_object) {
                let mut lines: Vec<String> = settings
                    .iter()
                    .map(|(k, v)| format!("{k} = {}", format_scalar_or_json(v)))
                    .collect();
                lines.sort();
                return lines.join("\n");
            }
        }
        Some(CliCommand::SettingsSet { .. }) => {
            if let (Some(k), Some(v)) =
                (value.get("key").and_then(Value::as_str), value.get("value"))
            {
                return format!("Updated {k} = {}", format_scalar_or_json(v));
            }
        }
        Some(CliCommand::ProviderList | CliCommand::ProviderCheck { .. }) => {
            if let Some(providers) = value.get("providers").and_then(Value::as_array) {
                if providers.is_empty() {
                    return "No providers found.".to_owned();
                }
                let lines: Vec<String> = providers
                    .iter()
                    .map(|p| {
                        let id = p.get("instanceId").and_then(Value::as_str).unwrap_or("-");
                        let driver = p.get("driver").and_then(Value::as_str).unwrap_or("-");
                        let enabled = if p.get("enabled").and_then(Value::as_bool).unwrap_or(false)
                        {
                            "enabled"
                        } else {
                            "disabled"
                        };
                        let state = p.get("state").and_then(Value::as_str).unwrap_or("unknown");
                        let auth = p
                            .get("authStatus")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        let models = p.get("modelCount").and_then(Value::as_u64).unwrap_or(0);
                        format!("{id}\t{driver}\t{enabled}\t{state}\t{auth}\t{models} models")
                    })
                    .collect();
                return lines.join("\n");
            }
        }
        Some(CliCommand::ProviderEnable { .. } | CliCommand::ProviderDisable { .. }) => {
            if let (Some(id), Some(enabled)) = (
                value.get("instanceId").and_then(Value::as_str),
                value.get("enabled").and_then(Value::as_bool),
            ) {
                let state = if enabled { "enabled" } else { "disabled" };
                return format!("Provider {id} {state}.");
            }
        }
        Some(CliCommand::ProviderDefault { .. }) => {
            if let (Some(id), Some(model)) = (
                value.get("instanceId").and_then(Value::as_str),
                value.get("model").and_then(Value::as_str),
            ) {
                return format!("Default provider set to {id} (model: {model}).");
            }
        }
        Some(CliCommand::MachinesStatus { .. }) => {
            if let Some(machines) = value.get("machines").and_then(Value::as_array) {
                let mut lines: Vec<String> = Vec::new();
                if machines.is_empty() {
                    lines.push("No machines found.".to_owned());
                } else {
                    for machine in machines {
                        let status = machine.get("status");
                        let node_id = status
                            .and_then(|s| s.get("machine"))
                            .and_then(|m| m.get("nodeId"))
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        let name = status
                            .and_then(|s| s.get("machine"))
                            .and_then(|m| m.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        let state = status
                            .and_then(|s| s.get("state"))
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        lines.push(format!("{node_id}\t{name}\t{state}"));
                    }
                }
                if let Some(alerts) = value.get("alerts").and_then(Value::as_array) {
                    for alert in alerts {
                        let kind = alert.get("kind").and_then(Value::as_str).unwrap_or("alert");
                        let node = alert
                            .get("machine")
                            .and_then(|m| m.get("nodeId"))
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        let label = alert.get("label").and_then(Value::as_str).unwrap_or("");
                        let detail = alert.get("detail").and_then(Value::as_str).unwrap_or("");
                        lines.push(format!("Alert [{kind}] {node}: {label} - {detail}"));
                    }
                }
                return lines.join("\n");
            }
        }
        Some(CliCommand::MachinesConnect { .. }) => {
            if let Some(node_id) = value.get("nodeId").and_then(Value::as_str) {
                let name = value.get("name").and_then(Value::as_str).unwrap_or(node_id);
                if let Some(interest) = value.get("interest").and_then(Value::as_str) {
                    return format!(
                        "Connected to machine {node_id} ({name}, interest: {interest})."
                    );
                }
                return format!("Connected to machine {node_id} ({name}).");
            }
        }
        Some(CliCommand::MachinesTrust { .. }) => {
            if let (Some(pen), Some(dev)) = (
                value.get("penNodeId").and_then(Value::as_str),
                value.get("deviceId").and_then(Value::as_str),
            ) {
                return format!("Trusted Pen node {pen} for device {dev}.");
            }
        }
        Some(CliCommand::MachinesForget { .. }) => {
            if let Some(node_id) = value.get("nodeId").and_then(Value::as_str) {
                return format!("Forgot machine {node_id}.");
            }
        }
        Some(CliCommand::ComputerUse { .. }) => {
            if let Some(enabled) = value.get("computerUseEnabled").and_then(Value::as_bool) {
                return format!(
                    "Computer use: {}",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
        }
        Some(CliCommand::Usage { .. }) => {
            if let Some(rendered) = render_usage_human(value) {
                return rendered;
            }
        }
        Some(CliCommand::Help) | None => {}
    }

    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn render_usage_human(value: &Value) -> Option<String> {
    let bucket = value.get("bucket")?;
    let totals = bucket.get("totals")?;
    let window = value
        .get("window")
        .and_then(Value::as_str)
        .or_else(|| bucket.get("window").and_then(Value::as_str))
        .unwrap_or("today");
    let generated_at = value
        .get("generatedAt")
        .and_then(Value::as_str)
        .unwrap_or("-");

    let event_count = totals
        .get("eventCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if event_count == 0 {
        return Some(format!(
            "Usage ({window}, generated {generated_at})\nNo usage recorded."
        ));
    }

    let total_tokens = totals
        .get("totalTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let input_tokens = totals
        .get("inputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = totals
        .get("cacheReadTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = totals
        .get("cacheWriteTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = totals
        .get("outputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = totals
        .get("reasoningTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_hit_pct = totals
        .get("cacheHitRate")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        * 100.0;
    let effective_cost = totals
        .get("effectiveCostUsd")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let mut lines = vec![
        format!("Usage ({window}, generated {generated_at})"),
        format!(
            "Totals: {total_tokens} tokens (in {input_tokens}, cache-read {cache_read}, cache-write {cache_write}, out {output_tokens}, reasoning {reasoning_tokens}) | cache hit {cache_hit_pct:.1}% | ${effective_cost:.4} ({event_count} events)"
        ),
    ];

    if let Some(providers) = bucket.get("byProvider").and_then(Value::as_array)
        && !providers.is_empty()
    {
        lines.push("By provider:".to_owned());
        for row in providers {
            let provider = row.get("provider").and_then(Value::as_str).unwrap_or("-");
            let agg = row.get("aggregate");
            let tokens = agg
                .and_then(|a| a.get("totalTokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cost = agg
                .and_then(|a| a.get("effectiveCostUsd"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let events = agg
                .and_then(|a| a.get("eventCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "  {provider}\t{tokens} tokens\t${cost:.4}\t({events} events)"
            ));
        }
    }

    if let Some(models) = bucket.get("byModel").and_then(Value::as_array)
        && !models.is_empty()
    {
        lines.push("By model:".to_owned());
        for row in models {
            let provider = row.get("provider").and_then(Value::as_str).unwrap_or("-");
            let model = row.get("model").and_then(Value::as_str).unwrap_or("-");
            let agg = row.get("aggregate");
            let tokens = agg
                .and_then(|a| a.get("totalTokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cost = agg
                .and_then(|a| a.get("effectiveCostUsd"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let events = agg
                .and_then(|a| a.get("eventCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "  {provider}/{model}\t{tokens} tokens\t${cost:.4}\t({events} events)"
            ));
        }
    }

    Some(lines.join("\n"))
}

fn format_scalar_or_json(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_owned(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}
