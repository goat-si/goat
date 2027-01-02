//! CLI subcommand handler for `goat2 mcp ...`.
//!
//! Manages external MCP servers through the verified host WebSocket API while ensuring
//! write-only environment variables and HTTP headers are never printed or echoed.

use std::collections::BTreeMap;
use std::path::Path;

use goat2_contracts::{
    ClientFrame, MCP_ENV_KEY_MAX_LEN, McpSecretInput, McpSecretSlot, McpSecretSource,
    McpServerConfig, McpServerInput, RESERVED_MCP_SERVER_NAME_ERROR,
    has_control_or_outer_whitespace, is_forbidden_mcp_http_header, is_reserved_mcp_server_name,
    is_valid_env_key, is_valid_header_name, url_has_raw_userinfo_at, validate_mcp_server_name,
};
use serde_json::{Map, Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::McpCommand;
use crate::cli::client::{COMMAND_TIMEOUT, HostClient, scrub_text};

/// Minimum trimmed length for an env/header value to be added to literal text scrubbing,
/// matching `mcp_servers` so short flags like `DEBUG=1` never mangle unrelated output.
const MIN_LITERAL_SCRUB_LEN: usize = 8;

/// Executes a parsed `mcp` subcommand against the running host at `data_dir`.
pub async fn execute(data_dir: &Path, command: &McpCommand) -> CliOutcome {
    match command {
        McpCommand::List => execute_list(data_dir).await,
        McpCommand::Get { name } => execute_get(data_dir, name).await,
        McpCommand::AddStdio {
            name,
            command,
            args,
            env,
            env_from_env,
            disabled,
        } => execute_add_stdio(data_dir, name, command, args, env, env_from_env, *disabled).await,
        McpCommand::AddHttp {
            name,
            url,
            headers,
            headers_from_env,
            disabled,
        } => execute_add_http(data_dir, name, url, headers, headers_from_env, *disabled).await,
        McpCommand::Enable { name } => execute_toggle(data_dir, name, true).await,
        McpCommand::Disable { name } => execute_toggle(data_dir, name, false).await,
        McpCommand::Remove { name } => execute_remove(data_dir, name).await,
    }
}

fn collect_scrub_secrets(pairs: &[(String, String)]) -> Vec<String> {
    pairs
        .iter()
        .filter(|(_, value)| value.trim().len() >= MIN_LITERAL_SCRUB_LEN)
        .map(|(_, value)| value.clone())
        .collect()
}

fn resolve_from_env_pairs(pairs: &[(String, String)]) -> Result<Vec<(String, String)>, CliOutcome> {
    let mut resolved = Vec::with_capacity(pairs.len());
    for (target_key, env_var) in pairs {
        if !is_valid_env_key(env_var) {
            return Err(CliOutcome::error(
                "invalid_env_var",
                "environment variable name must start with a letter or underscore and contain only letters, numbers, or underscores",
            ));
        }
        let value = std::env::var(env_var).ok().filter(|v| !v.is_empty());
        let Some(value) = value else {
            return Err(CliOutcome::error(
                "missing_env_var",
                format!("environment variable '{env_var}' is not set or empty"),
            ));
        };
        resolved.push((target_key.clone(), value));
    }
    Ok(resolved)
}

fn summarize_secret_slot(slot: &McpSecretSlot) -> Value {
    let mut map = Map::new();
    map.insert("hasValue".to_owned(), Value::Bool(slot.has_value));
    let source = match slot.source {
        McpSecretSource::Stored => "stored",
        McpSecretSource::Reference => "reference",
        McpSecretSource::SecretRef => "secret_ref",
    };
    map.insert("source".to_owned(), Value::String(source.to_owned()));
    if let Some(provider) = &slot.reference_provider {
        map.insert(
            "referenceProvider".to_owned(),
            Value::String(provider.clone()),
        );
    }
    Value::Object(map)
}

fn summarize_mcp_server(name: &str, config: &McpServerConfig) -> Value {
    match config {
        McpServerConfig::Stdio {
            enabled,
            command,
            args,
            env,
        } => {
            let env_keys: Vec<&str> = env.keys().map(String::as_str).collect();
            let env_slots: Map<String, Value> = env
                .iter()
                .map(|(k, slot)| (k.clone(), summarize_secret_slot(slot)))
                .collect();
            json!({
                "name": name,
                "transport": "stdio",
                "enabled": enabled,
                "command": command,
                "args": args,
                "envKeys": env_keys,
                "env": Value::Object(env_slots),
            })
        }
        McpServerConfig::Http {
            enabled,
            url,
            headers,
        } => {
            let header_keys: Vec<&str> = headers.keys().map(String::as_str).collect();
            let header_slots: Map<String, Value> = headers
                .iter()
                .map(|(k, slot)| (k.clone(), summarize_secret_slot(slot)))
                .collect();
            json!({
                "name": name,
                "transport": "http",
                "enabled": enabled,
                "url": url,
                "headerKeys": header_keys,
                "headers": Value::Object(header_slots),
            })
        }
    }
}

fn scrub_outcome(outcome: CliOutcome, extra_secrets: &[String]) -> CliOutcome {
    match outcome {
        CliOutcome::Applied(mut value) => {
            crate::control::redact_value(&mut value, extra_secrets);
            CliOutcome::Applied(value)
        }
        CliOutcome::NeedsApproval {
            handoff_id,
            message,
            mut details,
        } => {
            if let Some(ref mut d) = details {
                crate::control::redact_value(d, extra_secrets);
            }
            CliOutcome::NeedsApproval {
                handoff_id: handoff_id.map(|id| scrub_text(&id, extra_secrets)),
                message: scrub_text(&message, extra_secrets),
                details,
            }
        }
        CliOutcome::NeedsPerson(mut value) => {
            crate::control::redact_value(&mut value, extra_secrets);
            CliOutcome::NeedsPerson(value)
        }
        CliOutcome::Exited {
            exit_code,
            mut payload,
        } => {
            crate::control::redact_value(&mut payload, extra_secrets);
            CliOutcome::Exited { exit_code, payload }
        }
        CliOutcome::Error { code, message } => CliOutcome::Error {
            code: scrub_text(&code, extra_secrets),
            message: scrub_text(&message, extra_secrets),
        },
    }
}

fn validate_name(name: &str) -> Result<(), CliOutcome> {
    if is_reserved_mcp_server_name(name) {
        return Err(CliOutcome::error(
            "invalid_mcp_server_name",
            RESERVED_MCP_SERVER_NAME_ERROR,
        ));
    }
    if let Err(msg) = validate_mcp_server_name(name) {
        return Err(CliOutcome::error("invalid_mcp_server_name", msg));
    }
    Ok(())
}

async fn execute_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_settings().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let settings = match res {
        Ok(s) => s,
        Err(err) => return scrub_outcome(err, &secrets),
    };

    let servers: Vec<Value> = settings
        .mcp_servers
        .iter()
        .map(|(name, cfg)| summarize_mcp_server(name, cfg))
        .collect();
    let mut payload = json!({ "servers": servers });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_get(data_dir: &Path, name: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_settings().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let settings = match res {
        Ok(s) => s,
        Err(err) => return scrub_outcome(err, &secrets),
    };

    let Some(cfg) = settings.mcp_servers.get(name) else {
        return CliOutcome::error(
            "mcp_server_not_found",
            scrub_text(&format!("MCP server not found: {name}"), &secrets),
        );
    };

    let server_summary = summarize_mcp_server(name, cfg);
    let mut payload = json!({
        "name": name,
        "server": server_summary,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_add_stdio(
    data_dir: &Path,
    name: &str,
    command: &str,
    args: &[String],
    env: &[(String, String)],
    env_from_env: &[(String, String)],
    disabled: bool,
) -> CliOutcome {
    let mut all_env = env.to_vec();
    match resolve_from_env_pairs(env_from_env) {
        Ok(resolved) => all_env.extend(resolved),
        Err(err) => return err,
    }
    let local_secrets = collect_scrub_secrets(&all_env);

    if let Err(err) = validate_name(name) {
        return err;
    }
    if command.trim().is_empty() || has_control_or_outer_whitespace(command) {
        return CliOutcome::error(
            "invalid_mcp_server",
            "command must not be empty, have surrounding whitespace, or contain control characters",
        );
    }

    let mut env_input = BTreeMap::new();
    for (key, value) in &all_env {
        if !is_valid_env_key(key) {
            return CliOutcome::error(
                "invalid_env_key",
                scrub_text(
                    &format!(
                        "invalid environment variable name '{key}': must start with a letter or underscore, use letters, numbers, or underscores, and be at most {MCP_ENV_KEY_MAX_LEN} characters"
                    ),
                    &local_secrets,
                ),
            );
        }
        env_input.insert(
            key.clone(),
            McpSecretInput::Value {
                value: value.clone(),
            },
        );
    }

    let server = McpServerInput::Stdio {
        enabled: !disabled,
        command: command.to_owned(),
        args: args.to_vec(),
        env: env_input,
    };

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return scrub_outcome(err, &local_secrets),
    };

    let req_id = client.next_id("mcp-upsert");
    let frame = ClientFrame::UpsertMcpServer {
        machine: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        name: name.to_owned(),
        server,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let mut all_secrets = client.secrets().to_vec();
    all_secrets.extend(local_secrets);
    client.close().await;

    let cmd_value = match res {
        Ok(val) => val,
        Err(err) => return scrub_outcome(err, &all_secrets),
    };

    let server_summary = match cmd_value.and_then(|v| v.mcp_server) {
        Some(cfg) => summarize_mcp_server(name, &cfg),
        None => {
            let fallback = McpServerConfig::Stdio {
                enabled: !disabled,
                command: command.to_owned(),
                args: args.to_vec(),
                env: all_env
                    .iter()
                    .map(|(k, _)| (k.clone(), McpSecretSlot::default()))
                    .collect(),
            };
            summarize_mcp_server(name, &fallback)
        }
    };

    let mut payload = json!({
        "name": name,
        "server": server_summary,
    });
    crate::control::redact_value(&mut payload, &all_secrets);
    CliOutcome::Applied(payload)
}

async fn execute_add_http(
    data_dir: &Path,
    name: &str,
    url: &str,
    headers: &[(String, String)],
    headers_from_env: &[(String, String)],
    disabled: bool,
) -> CliOutcome {
    let mut all_headers = headers.to_vec();
    match resolve_from_env_pairs(headers_from_env) {
        Ok(resolved) => all_headers.extend(resolved),
        Err(err) => return err,
    }
    let local_secrets = collect_scrub_secrets(&all_headers);

    if let Err(err) = validate_name(name) {
        return err;
    }
    if url.trim().is_empty() || url_has_raw_userinfo_at(url) {
        return CliOutcome::error(
            "invalid_mcp_server",
            "URL must use HTTPS or loopback HTTP without credentials or surrounding whitespace",
        );
    }
    if let Err(msg) = crate::mcp_servers::validate_mcp_server_url(url) {
        return CliOutcome::error("invalid_mcp_server", msg);
    }

    let mut header_input = BTreeMap::new();
    for (key, value) in &all_headers {
        if !is_valid_header_name(key) {
            return CliOutcome::error(
                "invalid_header_name",
                scrub_text(
                    &format!(
                        "invalid HTTP header name '{key}': must use 1 to 64 letters, numbers, or hyphens"
                    ),
                    &local_secrets,
                ),
            );
        }
        if is_forbidden_mcp_http_header(key) {
            return CliOutcome::error(
                "forbidden_header_name",
                scrub_text(
                    &format!(
                        "HTTP header '{key}' is forbidden for MCP servers (framing, hop-by-hop, proxy, and MCP protocol headers are managed by GOAT)"
                    ),
                    &local_secrets,
                ),
            );
        }
        header_input.insert(
            key.clone(),
            McpSecretInput::Value {
                value: value.clone(),
            },
        );
    }

    let server = McpServerInput::Http {
        enabled: !disabled,
        url: url.to_owned(),
        headers: header_input,
    };

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return scrub_outcome(err, &local_secrets),
    };

    let req_id = client.next_id("mcp-upsert");
    let frame = ClientFrame::UpsertMcpServer {
        machine: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        name: name.to_owned(),
        server,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let mut all_secrets = client.secrets().to_vec();
    all_secrets.extend(local_secrets);
    client.close().await;

    let cmd_value = match res {
        Ok(val) => val,
        Err(err) => return scrub_outcome(err, &all_secrets),
    };

    let server_summary = match cmd_value.and_then(|v| v.mcp_server) {
        Some(cfg) => summarize_mcp_server(name, &cfg),
        None => {
            let fallback = McpServerConfig::Http {
                enabled: !disabled,
                url: url.to_owned(),
                headers: all_headers
                    .iter()
                    .map(|(k, _)| (k.clone(), McpSecretSlot::default()))
                    .collect(),
            };
            summarize_mcp_server(name, &fallback)
        }
    };

    let mut payload = json!({
        "name": name,
        "server": server_summary,
    });
    crate::control::redact_value(&mut payload, &all_secrets);
    CliOutcome::Applied(payload)
}

async fn execute_toggle(data_dir: &Path, name: &str, enabled: bool) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let settings = match client.get_settings().await {
        Ok(s) => s,
        Err(err) => {
            let secrets = client.secrets().to_vec();
            client.close().await;
            return scrub_outcome(err, &secrets);
        }
    };

    let Some(existing) = settings.mcp_servers.get(name).cloned() else {
        let secrets = client.secrets().to_vec();
        client.close().await;
        return CliOutcome::error(
            "mcp_server_not_found",
            scrub_text(&format!("MCP server not found: {name}"), &secrets),
        );
    };

    // Preserve all stored secrets in FileSecretStore via McpSecretInput::Keep.
    let server_input = match &existing {
        McpServerConfig::Stdio {
            command, args, env, ..
        } => McpServerInput::Stdio {
            enabled,
            command: command.clone(),
            args: args.clone(),
            env: env
                .keys()
                .map(|k| (k.clone(), McpSecretInput::Keep))
                .collect(),
        },
        McpServerConfig::Http { url, headers, .. } => McpServerInput::Http {
            enabled,
            url: url.clone(),
            headers: headers
                .keys()
                .map(|k| (k.clone(), McpSecretInput::Keep))
                .collect(),
        },
    };

    let req_id = client.next_id("mcp-toggle");
    let frame = ClientFrame::UpsertMcpServer {
        machine: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        name: name.to_owned(),
        server: server_input,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let cmd_value = match res {
        Ok(val) => val,
        Err(err) => return scrub_outcome(err, &secrets),
    };

    let server_summary = match cmd_value.and_then(|v| v.mcp_server) {
        Some(cfg) => summarize_mcp_server(name, &cfg),
        None => {
            let fallback = match existing {
                McpServerConfig::Stdio {
                    command, args, env, ..
                } => McpServerConfig::Stdio {
                    enabled,
                    command,
                    args,
                    env,
                },
                McpServerConfig::Http { url, headers, .. } => McpServerConfig::Http {
                    enabled,
                    url,
                    headers,
                },
            };
            summarize_mcp_server(name, &fallback)
        }
    };

    let mut payload = json!({
        "name": name,
        "enabled": enabled,
        "server": server_summary,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_remove(data_dir: &Path, name: &str) -> CliOutcome {
    if name.trim().is_empty() {
        return CliOutcome::error("invalid_arguments", "MCP server name must not be empty");
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("mcp-remove");
    let frame = ClientFrame::RemoveMcpServer {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        name: name.to_owned(),
        machine: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    if let Err(err) = res {
        return scrub_outcome(err, &secrets);
    }

    let mut payload = json!({
        "name": name,
        "removed": true,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}
