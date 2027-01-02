//! Output formatting for `--json` and human-readable CLI modes.
//!
//! All values pass through redaction before formatting so credentials never reach stdout/stderr.

use serde_json::{Map, Value, json};

use super::args::{
    BoardCommand, BotCommand, ChannelCommand, CliCommand, ConfigCommand, McpCommand,
    ScheduleCommand, SecretCommand, SshCommand, StorageCommand,
};
use super::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};

mod connect;
mod domains;
pub(crate) mod provider;

use connect::*;
use domains::*;

/// Formats a [`CliOutcome`] for either compact `--json` output or human-readable output.
pub fn format_outcome(
    outcome: &CliOutcome,
    command: Option<&CliCommand>,
    json_mode: bool,
) -> CliOutput {
    if json_mode {
        format_json(outcome, command)
    } else {
        format_human(outcome, command)
    }
}

pub(super) fn redact_output_text(text: &str) -> String {
    let redacted = crate::secrets::redact::redact_text(text);
    crate::auth::client_tokens::redact_client_tokens(&redacted)
}

pub(super) fn redact_output_value(value: &mut Value) {
    crate::control::redact_value(value, &[]);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

fn strip_phone_pending_sas_codes(value: &mut Value, command: Option<&CliCommand>) {
    if matches!(
        command,
        Some(CliCommand::Connect(crate::connect::ConnectCommand::Phone(
            crate::connect::ConnectPhoneCommand::Pending
        )))
    ) && let Some(requests) = value.get_mut("requests").and_then(Value::as_array_mut)
    {
        for req in requests {
            if let Some(obj) = req.as_object_mut() {
                obj.remove("code");
            }
        }
    }
}

fn format_json(outcome: &CliOutcome, command: Option<&CliCommand>) -> CliOutput {
    let mut payload = match outcome {
        CliOutcome::Applied(value) => {
            let mut redacted = value.clone();
            strip_phone_pending_sas_codes(&mut redacted, command);
            redact_output_value(&mut redacted);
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
                    Value::String(redact_output_text(id)),
                );
            }
            map.insert(
                "message".to_owned(),
                Value::String(redact_output_text(message)),
            );
            if let Some(mut extra) = details.clone() {
                redact_output_value(&mut extra);
                map.insert("details".to_owned(), extra);
            }
            Value::Object(map)
        }
        CliOutcome::NeedsPerson(value) => {
            let mut redacted = value.clone();
            redact_output_value(&mut redacted);
            match redacted {
                Value::Object(entries) => {
                    let mut map = Map::with_capacity(entries.len() + 2);
                    map.insert(
                        "status".to_owned(),
                        Value::String("needs_person".to_owned()),
                    );
                    map.insert("needs_person".to_owned(), Value::Bool(true));
                    for (k, v) in entries {
                        if k != "status" && k != "needs_person" {
                            map.insert(k, v);
                        }
                    }
                    Value::Object(map)
                }
                other => json!({
                    "status": "needs_person",
                    "needs_person": true,
                    "value": other,
                }),
            }
        }
        CliOutcome::Exited { payload, .. } => {
            let mut redacted = payload.clone();
            redact_output_value(&mut redacted);
            let timed_out = redacted
                .get("timedOut")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let code = if matches!(command, Some(CliCommand::Doctor(_))) {
                "problems_found"
            } else if timed_out {
                "slot_timeout"
            } else {
                "command_failed"
            };
            match redacted {
                Value::Object(entries) => {
                    let mut map = Map::with_capacity(entries.len() + 2);
                    map.insert("status".to_owned(), Value::String("error".to_owned()));
                    map.insert("code".to_owned(), Value::String(code.to_owned()));
                    for (k, v) in entries {
                        if k != "status" && k != "code" {
                            map.insert(k, v);
                        }
                    }
                    Value::Object(map)
                }
                other => json!({
                    "status": "error",
                    "code": code,
                    "value": other,
                }),
            }
        }
        CliOutcome::Error { code, message } => json!({
            "status": "error",
            "code": redact_output_text(code),
            "message": redact_output_text(message),
        }),
    };

    redact_output_value(&mut payload);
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
            redact_output_value(&mut redacted);
            let raw = render_applied_human(&redacted, command);
            CliOutput {
                stdout: redact_output_text(&raw),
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
                stdout: redact_output_text(&text),
                stderr: String::new(),
                exit_code: EXIT_NEEDS_APPROVAL,
            }
        }
        CliOutcome::NeedsPerson(value) => {
            let mut redacted = value.clone();
            redact_output_value(&mut redacted);
            let raw = render_applied_human(&redacted, command);
            CliOutput {
                stdout: redact_output_text(&raw),
                stderr: String::new(),
                exit_code: EXIT_NEEDS_APPROVAL,
            }
        }
        CliOutcome::Exited { exit_code, payload } => {
            let mut redacted = payload.clone();
            redact_output_value(&mut redacted);
            let (stdout, stderr) = match command {
                Some(CliCommand::Doctor(_)) => {
                    (render_applied_human(&redacted, command), String::new())
                }
                _ => render_slot_human(&redacted),
            };
            CliOutput {
                stdout: redact_output_text(&stdout),
                stderr: redact_output_text(&stderr),
                exit_code: *exit_code,
            }
        }
        CliOutcome::Error { code, message } => {
            let text = format!("error[{code}]: {message}");
            CliOutput {
                stdout: String::new(),
                stderr: redact_output_text(&text),
                exit_code: EXIT_ERROR,
            }
        }
    }
}

fn render_applied_human(value: &Value, command: Option<&CliCommand>) -> String {
    match command {
        Some(CliCommand::ThreadWait(_) | CliCommand::ThreadDeleteFinished(_)) => {
            let thread_id = value.get("threadId").and_then(Value::as_str).unwrap_or("-");
            let outcome = value
                .get("outcome")
                .and_then(Value::as_str)
                .unwrap_or("settled");
            let seq = value.get("lastSeq").and_then(Value::as_u64).unwrap_or(0);
            let mut out = format!("Thread {thread_id}: {outcome} (seq {seq})");
            if let Some(answer) = value.get("answer").and_then(Value::as_str)
                && !answer.is_empty()
            {
                out.push('\n');
                out.push_str(answer);
            }
            return out;
        }
        Some(CliCommand::Dispatch(_)) => {
            if let Some(text) = super::domains::dispatch_cmd::render(value) {
                return text;
            }
        }
        Some(CliCommand::Stats(_)) => {
            if let Some(text) = super::domains::stats_cmd::render_human(value) {
                return text;
            }
        }
        Some(CliCommand::Board(BoardCommand::Status { .. })) => {
            if let Some(rendered) = super::domains::board_cmd::render_status_human_value(value) {
                return rendered;
            }
        }
        Some(CliCommand::Board(BoardCommand::Wake { .. })) => {
            if let Some(rendered) = super::domains::board_cmd::render_wake_human_value(value) {
                return rendered;
            }
        }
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
        Some(CliCommand::ProviderCheck { .. }) => {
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
        Some(CliCommand::Provider(cmd)) => {
            if let Some(rendered) = provider::render_human(value, cmd) {
                return rendered;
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
        Some(CliCommand::ProviderUpdate { .. }) => {
            if let Some(id) = value.get("instanceId").and_then(Value::as_str) {
                let enabled = value
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .map(|b| if b { "enabled" } else { "disabled" })
                    .unwrap_or("unchanged");
                let code_mode = value
                    .get("codeMode")
                    .and_then(Value::as_str)
                    .unwrap_or("auto");
                return format!("Updated provider {id} ({enabled}, codeMode: {code_mode}).");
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
        Some(CliCommand::MachinesDecommission(_) | CliCommand::MachinesDecommissions { .. }) => {
            if let Some(text) = crate::cli::domains::decommission_cmd::format_record(value) {
                return text;
            }
        }
        Some(CliCommand::MachinesVoters(_)) => {
            if let Some(text) = crate::cli::domains::voters_cmd::format_outcome(value) {
                return text;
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
        Some(CliCommand::ComputerUseInstallDriver) => {
            if let (Some(version), Some(source), Some(next)) = (
                value.get("driverVersion").and_then(Value::as_str),
                value.get("source").and_then(Value::as_str),
                value.get("nextStep").and_then(Value::as_str),
            ) {
                return format!("Computer use driver {version} is ready ({source}). {next}");
            }
        }
        Some(CliCommand::ComputerUseSnapshot { .. }) => {
            let sid = value
                .get("snapshot_id")
                .or_else(|| value.get("snapshotId"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            let compact = value
                .get("compact")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let read_only = value
                .get("readOnly")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            return format!(
                "Computer use snapshot {sid} (compact={compact}, readOnly={read_only})."
            );
        }
        Some(CliCommand::Usage { .. }) => {
            if let Some(rendered) = render_usage_human(value) {
                return rendered;
            }
        }
        Some(CliCommand::Pr(cmd)) => return super::domains::pr_cmd::render_human(value, cmd),
        Some(CliCommand::Connect(connect_cmd)) => {
            if let Some(rendered) = render_connect_human(value, connect_cmd) {
                return rendered;
            }
        }
        Some(CliCommand::SlotRun(_)) => {
            let (stdout, stderr) = render_slot_human(value);
            if stderr.is_empty() {
                return stdout;
            }
            if stdout.is_empty() {
                return stderr;
            }
            return format!("{stdout}\n{stderr}");
        }
        Some(CliCommand::HostRestart { .. }) => return super::host_cmd::render(value),
        Some(CliCommand::ServiceInstall { .. }) => {
            let platform = value.get("platform").and_then(Value::as_str).unwrap_or("-");
            let path = value.get("unitPath").and_then(Value::as_str).unwrap_or("-");
            let dry_run = value
                .get("dryRun")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if dry_run {
                let def = value
                    .get("definition")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                return format!("Dry run ({platform}): would write {path}\n{def}");
            }
            return format!("Installed {platform} service at {path}.");
        }
        Some(CliCommand::ServiceUninstall { .. }) => {
            let platform = value.get("platform").and_then(Value::as_str).unwrap_or("-");
            let path = value.get("unitPath").and_then(Value::as_str).unwrap_or("-");
            let dry_run = value
                .get("dryRun")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let existed = value
                .get("existed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if dry_run {
                if existed {
                    return format!("Dry run ({platform}): would remove {path}.");
                }
                return format!("Dry run ({platform}): no service unit found at {path}.");
            }
            if existed {
                return format!("Removed {platform} service at {path}.");
            }
            return format!("No {platform} service unit installed at {path}.");
        }
        Some(CliCommand::ServiceStatus { .. }) => {
            let platform = value.get("platform").and_then(Value::as_str).unwrap_or("-");
            let label = value.get("label").and_then(Value::as_str).unwrap_or("-");
            let path = value.get("unitPath").and_then(Value::as_str).unwrap_or("-");
            let installed = value
                .get("installed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let running = value
                .get("hostRunning")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return format!(
                "Service {label} ({platform}): {}, host {} ({path})",
                if installed {
                    "installed"
                } else {
                    "not installed"
                },
                if running { "running" } else { "stopped" }
            );
        }
        Some(CliCommand::Storage(StorageCommand::Audit { .. })) => {
            let days = value
                .get("unusedAfterDays")
                .and_then(Value::as_u64)
                .unwrap_or(30);
            let scratch = value
                .get("reclaimableScratchBytes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let report_only = value
                .get("reportOnlyStaleBytes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let items = value.get("items").and_then(Value::as_array);
            let count = items.map_or(0, Vec::len);
            let mut lines = vec![format!(
                "Storage hygiene audit (>{days}d): {count} stale item(s), reclaimable scratch={scratch} B, report-only stale={report_only} B."
            )];
            if let Some(items) = items {
                for item in items.iter().take(20) {
                    let kind = item.get("kind").and_then(Value::as_str).unwrap_or("-");
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("-");
                    let bytes = item.get("bytes").and_then(Value::as_u64).unwrap_or(0);
                    let hint = item
                        .get("reclaimHint")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    lines.push(format!("  - [{kind}] {name} ({bytes} B): {hint}"));
                }
            }
            return lines.join("\n");
        }
        Some(CliCommand::Storage(StorageCommand::Breakdown { .. })) => {
            let status = value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let total_bytes = value.get("totalBytes").and_then(Value::as_u64).unwrap_or(0);
            let total_files = value.get("totalFiles").and_then(Value::as_u64).unwrap_or(0);
            let mut lines = vec![format!(
                "Storage disk breakdown ({status}): total={total_bytes} B across {total_files} file(s)."
            )];
            if let Some(cats) = value.get("categories").and_then(Value::as_object) {
                for (name, entry) in cats {
                    let bytes = entry.get("bytes").and_then(Value::as_u64).unwrap_or(0);
                    let files = entry.get("fileCount").and_then(Value::as_u64).unwrap_or(0);
                    lines.push(format!("  - {name}: {bytes} B ({files} file(s))"));
                }
            }
            if let Some(details) = value.get("details").and_then(Value::as_object) {
                for (name, entry) in details {
                    let bytes = entry.get("bytes").and_then(Value::as_u64).unwrap_or(0);
                    let counted = entry.get("inTotal").and_then(Value::as_bool) == Some(true);
                    let truncated = entry.get("truncated").and_then(Value::as_bool) == Some(true);
                    lines.push(format!(
                        "  · {name}: {bytes} B{} ({})",
                        if truncated { " or more" } else { "" },
                        if counted {
                            "part of the above"
                        } else {
                            "not in the total"
                        },
                    ));
                }
            }
            return lines.join("\n");
        }
        Some(CliCommand::Storage(StorageCommand::BuildOutputs { .. })) => {
            if let Some(text) = super::domains::storage_build_outputs::render_human(value) {
                return text;
            }
        }
        Some(CliCommand::Storage(StorageCommand::Reclaim { .. })) => {
            let dry_run = value.get("dryRun").and_then(Value::as_bool).unwrap_or(true);
            let freed = value.get("freedBytes").and_then(Value::as_u64).unwrap_or(0);
            let entries = value
                .get("entries")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if dry_run {
                return format!("Storage reclaim dry-run: {entries} candidate scratch item(s).");
            }
            return format!("Storage reclaim finished: {entries} item(s), freed {freed} B.");
        }
        Some(CliCommand::UpdateCheck { .. }) => {
            let current = value
                .get("currentVersion")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let prefix = value.get("prefix").and_then(Value::as_str).unwrap_or("-");
            let staged: Vec<&str> = value
                .get("stagedVersions")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let staged_desc = if staged.is_empty() {
                "none".to_owned()
            } else {
                staged.join(", ")
            };
            return format!(
                "Current version: {current}\nPrefix: {prefix}\nStaged versions: {staged_desc}"
            );
        }
        Some(CliCommand::UpdateApply { .. }) => {
            if let Some(msg) = value.get("message").and_then(Value::as_str) {
                return msg.to_owned();
            }
        }
        Some(CliCommand::Config(cmd)) => {
            if let Some(rendered) = render_config_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Mcp(cmd)) => {
            if let Some(rendered) = render_mcp_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Bot(cmd)) => {
            if let Some(rendered) = render_bot_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Secret(cmd)) => {
            if let Some(rendered) = render_secret_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Schedule(cmd)) => {
            if let Some(rendered) = render_schedule_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Ssh(cmd)) => {
            if let Some(rendered) = render_ssh_human(value, cmd) {
                return rendered;
            }
        }
        // Prints its own output (cli::domains::cloud_cmd).
        Some(CliCommand::Cloud(_)) => {}
        Some(CliCommand::Channel(cmd)) => {
            if let Some(rendered) = render_channel_human(value, cmd) {
                return rendered;
            }
        }
        Some(CliCommand::Doctor(cmd)) => {
            let rendered = match cmd {
                crate::cli::args::DoctorCommand::Check => {
                    super::domains::doctor_check::render_human(value)
                }
                crate::cli::args::DoctorCommand::Audit {
                    audit: crate::cli::args::DoctorAudit::Prompt,
                    ..
                }
                | crate::cli::args::DoctorCommand::PromptAudit { .. } => {
                    super::domains::prompt_audit_cmd::render_human(value)
                }
                crate::cli::args::DoctorCommand::Audit { .. } => {
                    super::domains::doctor_check::audits::render_human(value)
                }
                crate::cli::args::DoctorCommand::ReindexThreads => {
                    super::domains::history_cmd::render_doctor_human(value)
                }
                crate::cli::args::DoctorCommand::Storage { .. } => {
                    super::domains::doctor_storage::render_human(value)
                }
            };
            if let Some(rendered) = rendered {
                return rendered;
            }
        }
        Some(CliCommand::Import(_)) => {
            if let Some(rendered) = super::domains::history_cmd::render_import_human(value) {
                return rendered;
            }
        }
        Some(
            CliCommand::Help
            | CliCommand::Version
            | CliCommand::UsageReceipt(_)
            | CliCommand::Schema(_)
            | CliCommand::Auth(_)
            | CliCommand::Repl(_)
            | CliCommand::Uninstall(_)
            | CliCommand::ThreadTeleport(_)
            | CliCommand::ThreadMove(_)
            | CliCommand::Board(BoardCommand::Watch { .. }),
        )
        | None => {}
    }

    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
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
