//! `mcp_server.list` and `mcp_server.status` host handlers.

use super::*;

// ------------------------------------------------------------------ 3. mcp_server.*

/// Returns ONLY `scheme://host[:port]` for an HTTP MCP server URL.
/// Strips userinfo, path, query, and fragment so path/query tokens can never leak.
pub(super) fn sanitize_http_url_origin(raw: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw) else {
        return "[REDACTED_URL]".to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return "[REDACTED_URL]".to_owned();
    };
    match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    }
}

/// Returns ONLY the redacted executable basename for a stdio MCP server command.
pub(super) fn sanitize_stdio_command_basename(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "[REDACTED]".to_owned();
    }
    let basename = Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty());
    match basename {
        Some(name) => crate::secrets::redact::redact_text(name),
        None => "[REDACTED]".to_owned(),
    }
}

pub(super) fn secret_slot_metadata_json(key: &str, slot: &McpSecretSlot) -> Value {
    let mut map = Map::new();
    map.insert("key".into(), json!(key));
    map.insert("hasValue".into(), json!(slot.has_value));
    map.insert("source".into(), json!(slot.source));
    if let Some(ref provider) = slot.reference_provider {
        map.insert("referenceProvider".into(), json!(provider));
    }
    Value::Object(map)
}

pub(super) fn engine_compatibility_for_transport(
    host: &Host,
    transport: McpTransportKind,
) -> Vec<Value> {
    host.inner
        .providers
        .current()
        .unwrap_or_default()
        .into_iter()
        .map(|provider| {
            let supported =
                supported_transports_for_driver_kind(&provider.driver).contains(&transport);
            json!({
                "instanceId": provider.instance_id,
                "driver": provider.driver,
                "enabled": provider.enabled,
                "supported": supported,
            })
        })
        .collect()
}

pub(super) fn mcp_server_entry_json(host: &Host, name: &str, config: &McpServerConfig) -> Value {
    match config {
        McpServerConfig::Stdio {
            enabled,
            command,
            args,
            env,
        } => {
            let env_keys: Vec<Value> = env
                .iter()
                .map(|(k, slot)| secret_slot_metadata_json(k, slot))
                .collect();
            json!({
                "name": name,
                "providerName": goat_mcp_provider_name(name),
                "transport": "stdio",
                "enabled": enabled,
                "command": crate::control::redact_host_text(host, &sanitize_stdio_command_basename(command)),
                "argsCount": args.len(),
                "envKeys": env_keys,
                "envCount": env.len(),
                "engineCompatibility": engine_compatibility_for_transport(host, McpTransportKind::Stdio),
            })
        }
        McpServerConfig::Http {
            enabled,
            url,
            headers,
        } => {
            let header_keys: Vec<Value> = headers
                .iter()
                .map(|(k, slot)| secret_slot_metadata_json(k, slot))
                .collect();
            json!({
                "name": name,
                "providerName": goat_mcp_provider_name(name),
                "transport": "http",
                "enabled": enabled,
                "url": crate::control::redact_host_text(host, &sanitize_http_url_origin(url)),
                "headerKeys": header_keys,
                "headerCount": headers.len(),
                "engineCompatibility": engine_compatibility_for_transport(host, McpTransportKind::Http),
            })
        }
    }
}

/// Lists stored secret filenames via `SecretStore::names()` ONLY.
/// NEVER calls `SecretStore::get()` and NEVER returns raw filenames to callers.
pub(super) async fn list_secret_store_names(host: &Host) -> Result<HashSet<String>, String> {
    let store = match host.mcp_state().mcp_servers() {
        Ok(store) => Arc::clone(store),
        Err(err) => return Err(err.clone()),
    };
    tokio::task::spawn_blocking(move || {
        store
            .secret_store()
            .names()
            .map(|names| names.into_iter().collect())
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|_| "Secret store listing task failed.".to_owned())?
}

pub(super) fn handle_mcp_server_list(host: &Host, args: Value) -> SurfaceResult {
    let args: McpServerListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let enabled_only = args.enabled_only.unwrap_or(false);
    let settings = host.settings_store().get();

    let servers: Vec<Value> = settings
        .mcp_servers
        .iter()
        .filter(|(_, config)| {
            if !enabled_only {
                return true;
            }
            match config {
                McpServerConfig::Stdio { enabled, .. } | McpServerConfig::Http { enabled, .. } => {
                    *enabled
                }
            }
        })
        .map(|(name, config)| mcp_server_entry_json(host, name, config))
        .collect();

    let mut out = json!({
        "servers": servers,
        "total": servers.len(),
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) fn mcp_server_status_json(
    host: &Host,
    name: &str,
    config: &McpServerConfig,
    secret_names: Option<&HashSet<String>>,
) -> Value {
    let (enabled, kind, slots) = match config {
        McpServerConfig::Stdio { enabled, env, .. } => (*enabled, McpSecretKind::Env, env),
        McpServerConfig::Http {
            enabled, headers, ..
        } => (*enabled, McpSecretKind::Header, headers),
    };

    let expected_secret_count = slots.len();
    let secret_store_ready = secret_names.is_some();
    let mut present_secret_count = 0usize;
    let mut missing_secret_keys: Vec<String> = Vec::new();

    for (key, slot) in slots {
        let store_key = secret_store_key(name, kind, key);
        let present =
            slot.has_value && secret_names.is_some_and(|names| names.contains(&store_key));
        if present {
            present_secret_count += 1;
        } else {
            missing_secret_keys.push(key.clone());
        }
    }

    // W4-5: an HTTP server's OAuth state; a refused session asks the person to sign in again.
    let oauth = match (config, host.mcp_state().oauth()) {
        (McpServerConfig::Http { .. }, Some(broker)) => {
            Some(broker.connection(&host.settings_store().get(), name))
        }
        _ => None,
    };
    let needs_sign_in = oauth
        .as_ref()
        .is_some_and(|c| c.state == goat2_contracts::McpOAuthState::NeedsSignIn);
    let status = if !enabled {
        "disabled"
    } else if !secret_store_ready && expected_secret_count > 0 {
        "store_unavailable"
    } else if !missing_secret_keys.is_empty() {
        "missing_secrets"
    } else if needs_sign_in {
        "needs_sign_in"
    } else {
        "ready"
    };

    let mut base = mcp_server_entry_json(host, name, config);
    if let Some(obj) = base.as_object_mut() {
        obj.insert("status".into(), json!(status));
        obj.insert("expectedSecretCount".into(), json!(expected_secret_count));
        obj.insert("presentSecretCount".into(), json!(present_secret_count));
        obj.insert("missingSecretKeys".into(), json!(missing_secret_keys));
        obj.insert("secretStoreReady".into(), json!(secret_store_ready));
        if let Some(oauth) = oauth {
            obj.insert("oauth".into(), json!(oauth));
        }
    }
    base
}

pub(super) async fn handle_mcp_server_status(host: &Host, args: Value) -> SurfaceResult {
    let args: McpServerStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let settings = host.settings_store().get();
    let secret_names = list_secret_store_names(host).await.ok();
    let secret_store_ready = secret_names.is_some();

    if let Some(raw_name) = args.name {
        let name = raw_name.trim();
        if name.is_empty() {
            return invalid_params("name must not be blank");
        }
        let Some(config) = settings.mcp_servers.get(name) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "mcp_server_not_found",
                format!(
                    "MCP server '{}' was not found.",
                    crate::secrets::redact::redact_text(name)
                ),
                false,
            );
        };
        let server = mcp_server_status_json(host, name, config, secret_names.as_ref());
        let mut out = json!({
            "server": server,
            "secretStoreReady": secret_store_ready,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let mut ready_count = 0usize;
    let mut disabled_count = 0usize;
    let mut missing_secrets_count = 0usize;
    let mut servers = Vec::with_capacity(settings.mcp_servers.len());

    for (name, config) in &settings.mcp_servers {
        let entry = mcp_server_status_json(host, name, config, secret_names.as_ref());
        match entry["status"].as_str() {
            Some("ready") => ready_count += 1,
            Some("disabled") => disabled_count += 1,
            Some("missing_secrets" | "store_unavailable") => missing_secrets_count += 1,
            _ => {}
        }
        servers.push(entry);
    }

    let mut out = json!({
        "servers": servers,
        "total": servers.len(),
        "readyCount": ready_count,
        "disabledCount": disabled_count,
        "missingSecretsCount": missing_secrets_count,
        "secretStoreReady": secret_store_ready,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
