//! Output formatting for `--json` and human-readable CLI modes.
//!
//! All values pass through redaction before formatting so credentials never reach stdout/stderr.

use serde_json::{Map, Value, json};

use super::args::{
    BotCommand, ChannelCommand, CliCommand, ConfigCommand, McpCommand, ScheduleCommand,
    SecretCommand, SshCommand,
};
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

fn redact_output_text(text: &str) -> String {
    let redacted = crate::secrets::redact::redact_text(text);
    crate::auth::client_tokens::redact_client_tokens(&redacted)
}

fn redact_output_value(value: &mut Value) {
    crate::control::redact_value(value, &[]);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

fn format_json(outcome: &CliOutcome) -> CliOutput {
    let mut payload = match outcome {
        CliOutcome::Applied(value) => {
            let mut redacted = value.clone();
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
        CliOutcome::Exited { payload, .. } => {
            let mut redacted = payload.clone();
            redact_output_value(&mut redacted);
            let timed_out = redacted
                .get("timedOut")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let code = if timed_out {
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
        CliOutcome::Exited { exit_code, payload } => {
            let mut redacted = payload.clone();
            redact_output_value(&mut redacted);
            let (stdout, stderr) = render_slot_human(&redacted);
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
        Some(CliCommand::Usage { .. }) => {
            if let Some(rendered) = render_usage_human(value) {
                return rendered;
            }
        }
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
        Some(CliCommand::Channel(cmd)) => {
            if let Some(rendered) = render_channel_human(value, cmd) {
                return rendered;
            }
        }
        Some(
            CliCommand::Help | CliCommand::Version | CliCommand::Auth(_) | CliCommand::Repl(_),
        )
        | None => {}
    }

    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn render_connect_human(value: &Value, command: &crate::connect::ConnectCommand) -> Option<String> {
    use crate::connect::ConnectCommand;
    match command {
        ConnectCommand::Status => {
            let host_running = value.get("hostRunning")?.as_bool()?;
            let mut lines = Vec::new();
            if host_running {
                let pid = value
                    .get("pid")
                    .and_then(Value::as_u64)
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "-".to_owned());
                let owner = value
                    .get("owner")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let version = value
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                lines.push(format!(
                    "Host: running (pid {pid}, owner {owner}, version {version})"
                ));
                if let Some(ws_url) = value.get("wsUrl").and_then(Value::as_str) {
                    lines.push(format!("WebSocket: {ws_url}"));
                }
            } else {
                let reason = value
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("not running");
                lines.push(format!("Host: stopped ({reason})"));
            }
            if let Some(data_dir) = value.get("dataDir").and_then(Value::as_str) {
                lines.push(format!("Data directory: {data_dir}"));
            }
            let pen_node = value
                .get("penNodeId")
                .and_then(Value::as_str)
                .unwrap_or("not configured");
            lines.push(format!("Pen node: {pen_node}"));
            let mesh = value
                .get("meshId")
                .and_then(Value::as_str)
                .unwrap_or("none");
            let linked = value
                .get("linkedMachines")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let paired = value
                .get("pairedDevices")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "Mesh: {mesh} (linked machines: {linked}, paired devices: {paired})"
            ));
            let relay_mode = value
                .get("relayMode")
                .and_then(Value::as_str)
                .unwrap_or("offline");
            lines.push(format!("Relay mode: {relay_mode}"));
            if let Some(acct) = value.get("account") {
                let status = acct
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("anonymous");
                let label = acct
                    .get("profile")
                    .and_then(|p| p.get("email").or_else(|| p.get("displayName")))
                    .and_then(Value::as_str)
                    .or_else(|| acct.get("accountId").and_then(Value::as_str));
                if let Some(who) = label {
                    lines.push(format!("Account: {status} ({who})"));
                } else {
                    lines.push(format!("Account: {status}"));
                }
            }
            if let Some(hint) = value.get("hint").and_then(Value::as_str) {
                lines.push(format!("Hint: {hint}"));
            }
            Some(lines.join("\n"))
        }
        ConnectCommand::Invite { phone, .. } => {
            let invite = value.get("invite").unwrap_or(value);
            let invite_id = invite.get("inviteId")?.as_str()?;
            let expires_at = invite
                .get("expiresAt")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let status = invite
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active");
            let is_phone = *phone
                || invite.get("kind").and_then(Value::as_str) == Some("phone")
                || invite.get("qr").is_some();
            if is_phone {
                let qr = invite
                    .get("qr")
                    .or_else(|| invite.get("uri"))
                    .or_else(|| invite.get("code"))
                    .and_then(Value::as_str)?;
                let lines = [
                    format!("Phone invite ID: {invite_id}"),
                    format!("Pair URI / QR: {qr}"),
                    format!("Expires: {expires_at}"),
                    format!("Status: {status}"),
                    "Scan this QR/URI in the GOAT mobile app and confirm the pairing code on this host.".to_owned(),
                ];
                return Some(lines.join("\n"));
            }
            let code = invite.get("code")?.as_str()?;
            let mut lines = vec![format!("Invite ID: {invite_id}"), format!("Code: {code}")];
            if let Some(uri) = invite.get("uri").and_then(Value::as_str) {
                lines.push(format!("URI: {uri}"));
            }
            lines.push(format!("Expires: {expires_at}"));
            lines.push(format!("Status: {status}"));
            Some(lines.join("\n"))
        }
        ConnectCommand::Join { .. } => {
            let mesh = value.get("meshId").and_then(Value::as_str).unwrap_or("-");
            let node = value.get("nodeId").and_then(Value::as_str).unwrap_or("-");
            let count = value
                .get("memberCount")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            if let Some(name) = value.get("name").and_then(Value::as_str) {
                Some(format!(
                    "Joined mesh {mesh} as {node} ({name}, {count} members)."
                ))
            } else {
                Some(format!("Joined mesh {mesh} as {node} ({count} members)."))
            }
        }
        ConnectCommand::Login { .. } => {
            let provider = value.get("provider")?.as_str()?;
            let login_url = value.get("loginUrl")?.as_str()?;
            let mut lines = vec![
                format!("Login provider: {provider}"),
                format!("Login URL: {login_url}"),
            ];
            if let Some(uri) = value.get("verificationUri").and_then(Value::as_str) {
                lines.push(format!("Verification URI: {uri}"));
            }
            if let Some(code) = value.get("userCode").and_then(Value::as_str) {
                lines.push(format!("User code: {code}"));
            }
            if let Some(exp) = value.get("expiresAt").and_then(Value::as_str) {
                lines.push(format!("Expires: {exp}"));
            }
            if let Some(status) = value
                .get("account")
                .and_then(|a| a.get("status"))
                .and_then(Value::as_str)
            {
                lines.push(format!("Account status: {status}"));
            }
            Some(lines.join("\n"))
        }
        ConnectCommand::Logout { .. }
        | ConnectCommand::Unbind
        | ConnectCommand::Leave { .. }
        | ConnectCommand::Redeem { .. } => {
            let msg = value.get("message")?.as_str()?;
            Some(msg.to_owned())
        }
        ConnectCommand::Revoke { compromised, .. } => {
            let msg = value.get("message")?.as_str()?;
            if *compromised {
                let base_msg = msg
                    .strip_suffix(crate::connect::COMPROMISED_ROTATION_WARNING)
                    .or_else(|| msg.split_once(" ACTION REQUIRED:").map(|(head, _)| head))
                    .unwrap_or(msg)
                    .trim_end();
                let header = if base_msg.is_empty() {
                    String::new()
                } else {
                    format!("{base_msg}\n\n")
                };
                return Some(format!(
                    "{header}\
WARNING: Target was revoked as COMPROMISED. Mandatory key & credential rotation required:\n\
  - Rotate SSH keys and authorized keys on all remaining machines.\n\
  - Rotate provider API keys, tokens, and stored secrets accessible to this node.\n\
  - Rotate inbound webhook signing secrets and revoke/re-issue active guest share links.\n\
  - Review linked account sessions and lock mesh admissions if unauthorized access is suspected."
                ));
            }
            Some(msg.to_owned())
        }
    }
}

fn render_config_human(value: &Value, cmd: &ConfigCommand) -> Option<String> {
    match cmd {
        ConfigCommand::Keys => {
            let keys = value.get("keys").and_then(Value::as_array)?;
            if keys.is_empty() {
                return Some("No setting keys found.".to_owned());
            }
            let mut lines = Vec::with_capacity(keys.len() + 1);
            lines.push("KEY\tTYPE\tSCOPE\tDESCRIPTION".to_owned());
            for entry in keys {
                let key = entry.get("key").and_then(Value::as_str).unwrap_or("-");
                let ty = entry.get("type").and_then(Value::as_str).unwrap_or("-");
                let scope = entry.get("scope").and_then(Value::as_str).unwrap_or("-");
                let desc = entry
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                lines.push(format!("{key}\t{ty}\t{scope}\t{desc}"));
            }
            Some(lines.join("\n"))
        }
        ConfigCommand::Export => {
            let settings = value.get("settings")?;
            Some(serde_json::to_string_pretty(settings).unwrap_or_else(|_| settings.to_string()))
        }
    }
}

fn render_mcp_human(value: &Value, cmd: &McpCommand) -> Option<String> {
    match cmd {
        McpCommand::List => {
            let servers = value.get("servers").and_then(Value::as_array)?;
            if servers.is_empty() {
                return Some("No MCP servers configured.".to_owned());
            }
            let mut lines = Vec::with_capacity(servers.len() + 1);
            lines.push("NAME\tTRANSPORT\tSTATE\tTARGET\tSECRETS".to_owned());
            for server in servers {
                let name = server.get("name").and_then(Value::as_str).unwrap_or("-");
                let transport = server
                    .get("transport")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let state = if server
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "enabled"
                } else {
                    "disabled"
                };
                let target = server
                    .get("command")
                    .or_else(|| server.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let secret_count = server
                    .get("envKeys")
                    .or_else(|| server.get("headerKeys"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                lines.push(format!(
                    "{name}\t{transport}\t{state}\t{target}\t{secret_count}"
                ));
            }
            Some(lines.join("\n"))
        }
        McpCommand::Get { .. } => {
            let server = value.get("server")?;
            let name = value
                .get("name")
                .or_else(|| server.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            let transport = server
                .get("transport")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let state = if server
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "enabled"
            } else {
                "disabled"
            };
            let mut lines = vec![
                format!("MCP server: {name}"),
                format!("Transport: {transport}"),
                format!("State: {state}"),
            ];
            if let Some(cmd_str) = server.get("command").and_then(Value::as_str) {
                lines.push(format!("Command: {cmd_str}"));
            }
            if let Some(args) = server.get("args").and_then(Value::as_array)
                && !args.is_empty()
            {
                let rendered: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Args: {}", rendered.join(" ")));
            }
            if let Some(url) = server.get("url").and_then(Value::as_str) {
                lines.push(format!("URL: {url}"));
            }
            if let Some(env_keys) = server.get("envKeys").and_then(Value::as_array)
                && !env_keys.is_empty()
            {
                let keys: Vec<&str> = env_keys.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Env keys: {}", keys.join(", ")));
            }
            if let Some(header_keys) = server.get("headerKeys").and_then(Value::as_array)
                && !header_keys.is_empty()
            {
                let keys: Vec<&str> = header_keys.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Header keys: {}", keys.join(", ")));
            }
            Some(lines.join("\n"))
        }
        McpCommand::AddStdio { .. } | McpCommand::AddHttp { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            let server = value.get("server");
            let transport = server
                .and_then(|s| s.get("transport"))
                .and_then(Value::as_str)
                .unwrap_or("mcp");
            let state = if server
                .and_then(|s| s.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                "enabled"
            } else {
                "disabled"
            };
            Some(format!(
                "Configured MCP server {name} ({transport}, {state})."
            ))
        }
        McpCommand::Enable { .. } | McpCommand::Disable { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            let enabled = value.get("enabled").and_then(Value::as_bool)?;
            let state = if enabled { "enabled" } else { "disabled" };
            Some(format!("MCP server {name} {state}."))
        }
        McpCommand::Remove { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Removed MCP server {name}."))
        }
    }
}

fn format_bot_model(bot: &Value) -> String {
    let Some(sel) = bot.get("defaultModelSelection") else {
        return "-".to_owned();
    };
    let provider = sel.get("instanceId").and_then(Value::as_str).unwrap_or("-");
    let model = sel.get("model").and_then(Value::as_str).unwrap_or("-");
    format!("{provider}/{model}")
}

fn render_bot_human(value: &Value, cmd: &BotCommand) -> Option<String> {
    match cmd {
        BotCommand::List => {
            let bots = value.get("bots").and_then(Value::as_array)?;
            if bots.is_empty() {
                return Some("No bots found.".to_owned());
            }
            let mut lines = Vec::with_capacity(bots.len() + 1);
            lines.push("BOT_ID\tNAME\tROLE\tMODEL".to_owned());
            for bot in bots {
                let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
                let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
                let role = bot.get("role").and_then(Value::as_str).unwrap_or("-");
                let model = format_bot_model(bot);
                lines.push(format!("{id}\t{name}\t{role}\t{model}"));
            }
            Some(lines.join("\n"))
        }
        BotCommand::Get { .. } => {
            let bot = value.get("bot")?;
            let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
            let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
            let role = bot.get("role").and_then(Value::as_str).unwrap_or("-");
            let thread_id = bot
                .get("sessionThreadId")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let model = format_bot_model(bot);
            let mut lines = vec![
                format!("Bot: {name} ({id})"),
                format!("Role: {role}"),
                format!("Model: {model}"),
                format!("Session thread: {thread_id}"),
            ];
            if let Some(instructions) = bot.get("instructions").and_then(Value::as_str)
                && !instructions.is_empty()
            {
                lines.push(format!("Instructions: {instructions}"));
            }
            Some(lines.join("\n"))
        }
        BotCommand::Create { .. } => {
            let bot = value.get("bot")?;
            let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
            let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
            let model = format_bot_model(bot);
            Some(format!("Created bot {name} ({id}, model: {model})."))
        }
        BotCommand::Update { .. } => {
            if let Some(bot) = value.get("bot") {
                let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
                let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
                return Some(format!("Updated bot {name} ({id})."));
            }
            let id = value.get("botId").and_then(Value::as_str)?;
            Some(format!("Updated bot {id}."))
        }
    }
}

fn render_secret_human(value: &Value, cmd: &SecretCommand) -> Option<String> {
    match cmd {
        SecretCommand::List => {
            let secrets = value.get("secrets").and_then(Value::as_array)?;
            if secrets.is_empty() {
                return Some("No secrets stored.".to_owned());
            }
            let mut lines = Vec::with_capacity(secrets.len() + 1);
            lines.push("NAME\tSTATE".to_owned());
            for entry in secrets {
                let name = entry.get("name").and_then(Value::as_str).unwrap_or("-");
                let state = if entry.get("set").and_then(Value::as_bool).unwrap_or(true) {
                    "set"
                } else {
                    "unset"
                };
                lines.push(format!("{name}\t{state}"));
            }
            Some(lines.join("\n"))
        }
        SecretCommand::Set { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Stored secret {name}."))
        }
        SecretCommand::Delete { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Deleted secret {name}."))
        }
    }
}

fn render_schedule_human(value: &Value, cmd: &ScheduleCommand) -> Option<String> {
    match cmd {
        ScheduleCommand::List => {
            let tasks = value.get("tasks").and_then(Value::as_array)?;
            if tasks.is_empty() {
                return Some("No scheduled tasks found.".to_owned());
            }
            let mut lines = Vec::with_capacity(tasks.len() + 1);
            lines.push("ID\tTITLE\tSTATE\tTYPE\tLAST_RUN\tNEXT_RUN".to_owned());
            for task in tasks {
                let id = task
                    .get("scheduledTaskId")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let title = task.get("title").and_then(Value::as_str).unwrap_or("-");
                let state = if task
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "enabled"
                } else {
                    "disabled"
                };
                let kind = task
                    .get("schedule")
                    .and_then(|s| s.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let last_status = task
                    .get("lastRunStatus")
                    .and_then(Value::as_str)
                    .unwrap_or("never");
                let next_run = task.get("nextRunAt").and_then(Value::as_str).unwrap_or("-");
                lines.push(format!(
                    "{id}\t{title}\t{state}\t{kind}\t{last_status}\t{next_run}"
                ));
            }
            Some(lines.join("\n"))
        }
        ScheduleCommand::Status => {
            let host_running = value
                .get("hostRunning")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let total = value.get("total").and_then(Value::as_u64)?;
            let enabled = value.get("enabled").and_then(Value::as_u64).unwrap_or(0);
            let disabled = value.get("disabled").and_then(Value::as_u64).unwrap_or(0);
            let running = value.get("running").and_then(Value::as_u64).unwrap_or(0);
            let succeeded = value.get("succeeded").and_then(Value::as_u64).unwrap_or(0);
            let failed = value.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let never_run = value.get("neverRun").and_then(Value::as_u64).unwrap_or(0);
            let host_label = if host_running { "running" } else { "stopped" };

            let next_line = match (
                value.get("nextRunAt").and_then(Value::as_str),
                value.get("nextTaskId").and_then(Value::as_str),
            ) {
                (Some(at), Some(id)) => format!("Next run: {at} ({id})"),
                (Some(at), None) => format!("Next run: {at}"),
                _ => "Next run: none".to_owned(),
            };
            Some(
                [
                    format!(
                        "Schedule status: host={host_label} | total={total} (enabled={enabled}, disabled={disabled})"
                    ),
                    format!(
                        "Runs: running={running}, succeeded={succeeded}, failed={failed}, never={never_run}"
                    ),
                    next_line,
                ]
                .join("\n"),
            )
        }
        ScheduleCommand::Run { .. } => {
            let id = value.get("taskId").and_then(Value::as_str)?;
            let next_run = value
                .get("nextRunAt")
                .and_then(Value::as_str)
                .unwrap_or("now");
            Some(format!(
                "Queued scheduled task {id} for dispatch (nextRunAt: {next_run})."
            ))
        }
        ScheduleCommand::Delete { .. } => {
            let id = value.get("taskId").and_then(Value::as_str)?;
            Some(format!("Deleted scheduled task {id}."))
        }
    }
}

fn render_ssh_human(value: &Value, cmd: &SshCommand) -> Option<String> {
    match cmd {
        SshCommand::Hosts => return render_ssh_targets_human(value),
        SshCommand::Add { .. } => return render_ssh_connected_human(value),
        SshCommand::Forget { .. } => {
            let alias = value.get("alias").and_then(Value::as_str)?;
            return Some(if value.get("removed").and_then(Value::as_bool)? {
                format!("Forgot {alias}: removed its alias and pinned host key.")
            } else {
                format!("GOAT had nothing to forget for {alias}.")
            });
        }
        SshCommand::List | SshCommand::Status { .. } => {}
    }
    let hosts = value.get("hosts").and_then(Value::as_array)?;
    let mut lines: Vec<String> = Vec::new();
    if matches!(cmd, SshCommand::Status { .. })
        && let (Some(reachable), Some(total)) = (
            value.get("reachable").and_then(Value::as_u64),
            value.get("total").and_then(Value::as_u64),
        )
    {
        lines.push(format!("Hosts: {reachable}/{total} reachable"));
    }

    if hosts.is_empty() {
        lines.push("No remote hosts found.".to_owned());
    } else {
        lines.push("HOST\tNAME\tSTATE\tREACHABLE".to_owned());
        for host in hosts {
            let id = host.get("host").and_then(Value::as_str).unwrap_or("-");
            let name = host.get("name").and_then(Value::as_str).unwrap_or("-");
            let state = host
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let reachable = if host
                .get("reachable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "yes"
            } else {
                "no"
            };
            lines.push(format!("{id}\t{name}\t{state}\t{reachable}"));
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

    Some(lines.join("\n"))
}

/// `goat2 ssh hosts`: one target per line with where it came from.
fn render_ssh_targets_human(value: &Value) -> Option<String> {
    let hosts = value.get("hosts").and_then(Value::as_array)?;
    if hosts.is_empty() {
        return Some(
            "No SSH hosts found in ~/.ssh/config, Pen, GOAT's own aliases or ~/.ssh/known_hosts. Add one by address: goat2 ssh add user@host[:port]".to_owned(),
        );
    }
    let mut lines = vec!["TARGET\tSOURCE".to_owned()];
    for host in hosts {
        let target = host.get("target").and_then(Value::as_str)?;
        let source = host.get("source").and_then(Value::as_str).unwrap_or("-");
        lines.push(format!("{target}\t{source}"));
    }
    Some(lines.join("\n"))
}

/// `goat2 ssh add` once the machine joined.
fn render_ssh_connected_human(value: &Value) -> Option<String> {
    let target = value.get("target").and_then(Value::as_str)?;
    let machine = value.get("machine")?;
    let name = machine.get("name").and_then(Value::as_str).unwrap_or("-");
    let node = machine.get("nodeId").and_then(Value::as_str).unwrap_or("-");
    let via = match value.get("alias").and_then(Value::as_str) {
        Some(alias) if alias != target => format!(" ({alias})"),
        _ => String::new(),
    };
    let mut text = format!("Connected {target}{via}: {name} ({node}) joined this fleet.");
    if let Some(prepare) = value.get("prepare") {
        let field = |k: &str| prepare.get(k).and_then(Value::as_str);
        if let (Some(version), Some(os), Some(arch)) =
            (field("version"), field("os"), field("arch"))
        {
            text.push_str(&format!("\nGOAT {version} runs there ({os}/{arch})."));
        }
    }
    Some(text)
}

fn render_channel_human(value: &Value, cmd: &ChannelCommand) -> Option<String> {
    match cmd {
        ChannelCommand::List => {
            let channels = value.get("channels").and_then(Value::as_array)?;
            let alerts_policy = value
                .get("alertsPolicy")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let external_mcp = value
                .get("externalMcpCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let phones_label = if value
                .get("phonesAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "available"
            } else {
                "unavailable"
            };

            let mut lines = vec![format!(
                "Alerts policy: {alerts_policy} | External MCP servers: {external_mcp} | Phones: {phones_label}"
            )];
            if channels.is_empty() {
                lines.push("No channels found.".to_owned());
            } else {
                lines.push("KIND\tID\tNAME\tSTATUS".to_owned());
                for ch in channels {
                    let kind = ch.get("kind").and_then(Value::as_str).unwrap_or("-");
                    let id = ch.get("id").and_then(Value::as_str).unwrap_or("-");
                    let name = ch.get("name").and_then(Value::as_str).unwrap_or("-");
                    let status = ch.get("status").and_then(Value::as_str).unwrap_or("-");
                    lines.push(format!("{kind}\t{id}\t{name}\t{status}"));
                }
            }
            Some(lines.join("\n"))
        }
        ChannelCommand::Status => {
            let alerts_policy = value.get("alertsPolicy").and_then(Value::as_str)?;
            let bot_count = value.get("botCount").and_then(Value::as_u64).unwrap_or(0);
            let phones_available = value
                .get("phonesAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let phones_total = value
                .get("phonesTotal")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let phones_connected = value
                .get("phonesConnected")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let recent_attention = value
                .get("recentAttentionCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let external_mcp = value
                .get("externalMcpCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let host_pressure = value
                .get("hostPressure")
                .and_then(|p| {
                    p.as_str()
                        .or_else(|| p.get("level").and_then(Value::as_str))
                })
                .unwrap_or("unknown");
            let phones_state = if phones_available {
                "available"
            } else {
                "unavailable"
            };
            Some(
                [
                    format!(
                        "Channels status: alerts={alerts_policy} | hostPressure={host_pressure}"
                    ),
                    format!(
                        "Bots: {bot_count} | Phones: {phones_connected}/{phones_total} connected ({phones_state})"
                    ),
                    format!(
                        "Recent attention events: {recent_attention} | External MCP servers: {external_mcp}"
                    ),
                ]
                .join("\n"),
            )
        }
    }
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

fn render_slot_human(value: &Value) -> (String, String) {
    let slot_id = value.get("slotId").and_then(Value::as_str).unwrap_or("-");
    let duration_ms = value.get("durationMs").and_then(Value::as_u64).unwrap_or(0);
    let timed_out = value
        .get("timedOut")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let exit_code = value.get("exitCode").and_then(Value::as_i64);
    let out = value
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('\n');
    let err = value
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('\n');

    let header = if timed_out {
        format!("slot {slot_id} timed out after {duration_ms}ms")
    } else if let Some(code) = exit_code {
        format!("slot {slot_id} exited with code {code} in {duration_ms}ms")
    } else {
        format!("slot {slot_id} terminated in {duration_ms}ms")
    };

    if timed_out || exit_code != Some(0) {
        let mut stderr_lines = vec![header];
        if !err.is_empty() {
            stderr_lines.push(err.to_owned());
        }
        (out.to_owned(), stderr_lines.join("\n"))
    } else {
        let mut stdout_lines = vec![header];
        if !out.is_empty() {
            stdout_lines.push(out.to_owned());
        }
        (stdout_lines.join("\n"), err.to_owned())
    }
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
