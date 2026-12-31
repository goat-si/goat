//! `skill.list`, `skill.set_enabled`, `secret.list` and `secret.fetch` host handlers.

use super::*;
use crate::mcp::refusal;

use tokio::sync::broadcast;

use crate::secrets::{
    ManagedSecretsVault, ManagedSecretsVaultAdapter, SecretFetchError, SecretFetchRequest,
    VaultError, fetch_secret, system_clock,
};
use goat2_contracts::VaultAgentAccessPolicy;
use goat2_host_ports::mcp::outbound::WRITE_RECEIPT_HARD_MAX_BYTES;

// ------------------------------------------------------------------ 4. skill.*

pub(super) async fn handle_skill_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SkillListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let scope = args.scope.as_deref().unwrap_or("all");
    if matches!(scope, "all" | "global")
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .personal_skills
    {
        return refusal::denied(
            "capability_denied",
            "This thread cannot list personal skills; built-in skills remain available with scope built_in.",
        );
    }
    if !matches!(scope, "all" | "global" | "built_in") {
        return invalid_params("scope must be 'all', 'global', or 'built_in'");
    }
    let include_built_in = args.include_built_in.unwrap_or(true);
    let enabled_only = args.enabled_only.unwrap_or(false);

    let settings = host.settings_store().get();
    let disabled_global_skills = settings.disabled_global_skills.clone();
    let disabled_built_in_skills = settings.disabled_built_in_skills.clone();

    let caller_cwd = match host.store().card(&caller.thread_id) {
        Some(card) => crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok()
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from),
        None => None,
    };
    let skills = host.global_skills().clone();
    let home_dir = host.options().skills_home_dir.clone();
    let global_skills_dir = skills.dir().to_string_lossy().into_owned();

    let global_skills = if matches!(scope, "all" | "global") {
        let disabled_global = disabled_global_skills.clone();
        let disabled_builtin = disabled_built_in_skills.clone();
        let inventory = match tokio::task::spawn_blocking(move || {
            skills.list_unified(&SkillListOptions {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                cwd: caller_cwd.as_deref(),
                home_dir: home_dir.as_deref(),
                include_built_in: false,
            })
        })
        .await
        {
            Ok(inv) => inv,
            Err(err) => {
                return refusal::internal("skill_list_failed", err.to_string());
            }
        };
        inventory
            .skills
            .into_iter()
            .filter(|entry| !enabled_only || entry.enabled)
            .collect()
    } else {
        Vec::new()
    };

    let built_in_skills: Vec<Value> = if include_built_in && matches!(scope, "all" | "built_in") {
        let disabled_set: HashSet<&str> = disabled_built_in_skills
            .iter()
            .map(String::as_str)
            .collect();
        BUILT_IN_SKILL_REGISTRY
            .iter()
            .filter_map(|entry| {
                let name = entry.slug;
                let enabled = !disabled_set.contains(name);
                if enabled_only && !enabled {
                    return None;
                }
                Some(json!({
                    "name": name,
                    "scope": "built_in",
                    "enabled": enabled,
                    "kind": entry.kind.as_str(),
                    "description": entry.description,
                }))
            })
            .chain(
                crate::skills::builtin::EXTRA_NAMED_BUILT_IN_SKILLS
                    .iter()
                    .filter_map(|&(name, _, description)| {
                        let enabled = !disabled_set.contains(name);
                        if enabled_only && !enabled {
                            return None;
                        }
                        Some(json!({
                            "name": name,
                            "scope": "built_in",
                            "enabled": enabled,
                            "kind": "named",
                            "description": description,
                        }))
                    }),
            )
            .collect()
    } else {
        Vec::new()
    };

    let total = global_skills.len() + built_in_skills.len();
    let mut out = json!({
        "globalSkillsDir": global_skills_dir,
        "globalSkills": global_skills,
        "builtInSkills": built_in_skills,
        "disabledGlobalSkills": disabled_global_skills,
        "disabledBuiltInSkills": disabled_built_in_skills,
        "total": total,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) fn dedup_strings(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    out
}

pub(super) async fn handle_skill_set_enabled(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    const PATH: &str = "skill.set_enabled";

    let args: SkillSetEnabledArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if let Err(msg) = validate_skill_set_enabled(&args.name, args.scope.as_deref()) {
        return invalid_params(msg);
    }

    let trimmed = args.name.trim();
    let resolved_scope = match args.scope.as_deref() {
        Some("built_in") => "built_in",
        Some("global") => "global",
        None => {
            if canonical_built_in_skill_name(trimmed).is_some() {
                "built_in"
            } else {
                "global"
            }
        }
        Some(_) => return invalid_params("scope must be 'global' or 'built_in'"),
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let (canonical_name, alias) = if resolved_scope == "built_in" {
        let Some(built_in) = canonical_built_in_skill_name(trimmed) else {
            return invalid_params(format!(
                "Unknown built-in skill '{}'.",
                crate::secrets::redact::redact_text(trimmed)
            ));
        };
        (built_in.to_owned(), None)
    } else {
        let canonical = trimmed.to_owned();
        let alias = if let Some(folder) = trimmed.strip_prefix(GOAT_SKILL_NAME_PREFIX) {
            Some(folder.to_owned())
        } else if !trimmed.contains(':') {
            Some(format!("{GOAT_SKILL_NAME_PREFIX}{trimmed}"))
        } else {
            None
        };
        (canonical, alias)
    };

    // Perform the read-modify-write atomically inside SettingsStore::update (holds its internal
    // write lock, persists atomically, and publishes to all subscribers) so concurrent UI or
    // agent updates to disabled skill lists are never clobbered.
    let host_for_update = host.clone();
    let canonical_for_update = canonical_name.clone();
    let enabled = args.enabled;
    let is_built_in = resolved_scope == "built_in";
    let updated = match tokio::task::spawn_blocking(move || {
        host_for_update.settings_store().update(|s| {
            if is_built_in {
                let mut next = dedup_strings(&s.disabled_built_in_skills);
                if enabled {
                    next.retain(|item| item != &canonical_for_update);
                } else if !next.iter().any(|item| item == &canonical_for_update) {
                    next.push(canonical_for_update.clone());
                }
                s.disabled_built_in_skills = next;
            } else {
                let mut next = dedup_strings(&s.disabled_global_skills);
                if enabled {
                    next.retain(|item| {
                        item != &canonical_for_update && alias.as_deref() != Some(item.as_str())
                    });
                } else {
                    if let Some(ref alias_name) = alias {
                        next.retain(|item| item != alias_name);
                    }
                    if !next.iter().any(|item| item == &canonical_for_update) {
                        next.push(canonical_for_update.clone());
                    }
                }
                s.disabled_global_skills = next;
            }
        })
    })
    .await
    {
        Ok(Ok(settings)) => settings,
        Ok(Err(message)) => {
            return refusal::internal(
                "settings_update_failed",
                crate::control::redact_host_text(host, &message),
            );
        }
        Err(_) => {
            return refusal::internal("settings_update_failed", "Settings update task failed.");
        }
    };

    let mut out = json!({
        "name": canonical_name,
        "scope": resolved_scope,
        "enabled": args.enabled,
        "disabledGlobalSkills": updated.disabled_global_skills,
        "disabledBuiltInSkills": updated.disabled_built_in_skills,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 5. secret.list

pub(super) async fn handle_secret_list(host: &Host, args: Value) -> SurfaceResult {
    let args: SecretListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let scope = args.scope.as_deref().unwrap_or("all");
    if !matches!(scope, "all" | "mcp_server" | "provider") {
        return invalid_params("scope must be 'all', 'mcp_server', or 'provider'");
    }

    let secret_names = list_secret_store_names(host).await.ok();
    let secret_store_available = secret_names.is_some();
    let mut secrets: Vec<Value> = Vec::new();

    if matches!(scope, "all" | "mcp_server") {
        let settings = host.settings_store().get();
        for (server_name, config) in &settings.mcp_servers {
            let (kind, kind_str, slots) = match config {
                McpServerConfig::Stdio { env, .. } => (McpSecretKind::Env, "env", env),
                McpServerConfig::Http { headers, .. } => (McpSecretKind::Header, "header", headers),
            };
            for (key, slot) in slots {
                let store_key = secret_store_key(server_name, kind, key);
                let present = slot.has_value
                    && secret_names
                        .as_ref()
                        .is_some_and(|names| names.contains(&store_key));
                let mut item = Map::new();
                item.insert("scope".into(), json!("mcp_server"));
                item.insert("owner".into(), json!(server_name));
                item.insert("kind".into(), json!(kind_str));
                item.insert("name".into(), json!(key));
                item.insert("present".into(), json!(present));
                item.insert("source".into(), json!(slot.source));
                if let Some(ref provider) = slot.reference_provider {
                    item.insert("referenceProvider".into(), json!(provider));
                }
                secrets.push(Value::Object(item));
            }
        }
    }

    if matches!(scope, "all" | "provider") {
        let providers = host.provider_registry().current().unwrap_or_default();
        for entry in providers {
            let Some(instance) = host
                .provider_registry()
                .instance(entry.instance_id.as_str())
            else {
                continue;
            };
            for key in &instance.secret_config {
                secrets.push(json!({
                    "scope": "provider",
                    "owner": instance.instance_id,
                    "driver": instance.driver,
                    "kind": "config",
                    "name": key,
                    "present": true,
                    "source": "stored",
                }));
            }
            for key in &instance.environment {
                let is_sign_in = instance.sign_in_environment.contains(key);
                secrets.push(json!({
                    "scope": "provider",
                    "owner": instance.instance_id,
                    "driver": instance.driver,
                    "kind": if is_sign_in { "sign_in_env" } else { "env" },
                    "name": key,
                    "present": true,
                    "source": "stored",
                }));
            }
        }
    }

    let mut out = json!({
        "secrets": secrets,
        "total": secrets.len(),
        "secretStoreAvailable": secret_store_available,
        "guidance": "Secret values are never returned to agents. Use handoff.create to request a secret from the person when needed.",
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

// ------------------------------------------------------------------ 6. secret.fetch

/// Room for the status, the final URL and the reply envelope beside the headers and the body.
const REPLY_ENVELOPE_BYTES: usize = 1024;

/// Whether an agent may ask to use a saved secret at all. Always, because the write gate asks a person for each request, unless
/// the session counts as enforced behind the Vault fence (crate::control::gate).
fn may_ask_for_vault_use(_host: &Host, _caller: &Caller) -> bool {
    true
}

pub(super) fn personal_vaults_denied() -> SurfaceResult {
    refusal::denied(
        "capability_denied",
        "This thread cannot access personal vaults.",
    )
}

// discipline-allow: suppression-reason the refusal goes back to the MCP caller unchanged, as in precheck_write
#[allow(clippy::result_large_err)]
fn check_vault_use(
    host: &Host,
    caller: &Caller,
    vault_use_allowed: fn(&Host, &Caller) -> bool,
) -> Result<(), SurfaceResult> {
    if crate::auth::active_outside_client().is_some() || crate::auth::active_remote_mcp().is_some()
    {
        return Err(SurfaceResult::err(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "secret.fetch needs an agent running inside a GOAT thread on this machine.",
            false,
        ));
    }
    if !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
        .personal_vaults
    {
        return Err(personal_vaults_denied());
    }
    if !vault_use_allowed(host, caller) {
        return Err(refusal::denied(
            "vault_use_disabled",
            "Agents cannot use saved secrets on their own right now.",
        ));
    }
    Ok(())
}

/// Decodes a call and builds its gate target. A method or URL that has no target gets the code the
/// request rules give it.
// discipline-allow: suppression-reason the refusal goes back to the MCP caller unchanged, as in precheck_write
#[allow(clippy::result_large_err)]
fn decode_secret_fetch(args: Value) -> Result<(SecretFetchArgs, String), SurfaceResult> {
    let args: SecretFetchArgs =
        serde_json::from_value(args).map_err(|err| invalid_params(err.to_string()))?;
    args.check().map_err(invalid_params)?;
    if !args.method_allowed() {
        return Err(secret_fetch_error(SecretFetchError::MethodNotAllowed));
    }
    let target = secret_fetch_gate_target(&args)
        .ok_or_else(|| secret_fetch_error(SecretFetchError::InvalidUrl))?;
    Ok((args, target))
}

/// Refuses before an approval card opens, so nobody is asked about a call that cannot run.
// discipline-allow: suppression-reason the refusal goes back to the MCP caller unchanged, as in precheck_write
#[allow(clippy::result_large_err)]
pub(super) fn precheck_secret_fetch(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    check_vault_use(host, caller, may_ask_for_vault_use)?;
    decode_secret_fetch(args.clone()).map(|_| ())
}

pub(super) async fn handle_secret_fetch(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    handle_secret_fetch_when(host, caller, args, may_ask_for_vault_use).await
}

/// [handle_secret_fetch] with the vault rule passed in, so a test can turn it off.
pub(crate) async fn handle_secret_fetch_when(
    host: &Host,
    caller: &Caller,
    args: Value,
    vault_use_allowed: fn(&Host, &Caller) -> bool,
) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, vault_use_allowed) {
        return refused;
    }
    let (args, target) = match decode_secret_fetch(args) {
        Ok(decoded) => decoded,
        Err(refused) => return refused,
    };
    let dir = host.options().data_dir.join("secrets");
    let secret = args.secret.clone();
    let opened = tokio::task::spawn_blocking(move || {
        let vault = ManagedSecretsVault::open(dir, system_clock())?;
        let access = vault.listed_access(&secret)?;
        Ok::<_, VaultError>((vault, access))
    });
    let Ok(Ok((vault, access))) = opened.await else {
        return secret_fetch_error(SecretFetchError::VaultUnavailable);
    };
    // Nobody is asked about a call that cannot run. The list only spares the card; the sealed item decides at the read.
    if access == Some(VaultAgentAccessPolicy::NeverShare) {
        return refusal::denied(
            "secret_never_shared",
            "The owner of this secret does not let agents use it.",
        );
    }
    // Subscribed before the fence, so a run that ends right after it is not missed.
    let mut run_events = host.subscribe_secret_events();
    let fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        "secret.fetch",
        Some(&target),
    )
    .await
    {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    // The wait for the fence can be long, and access can be taken away meanwhile.
    if let Err(refused) = check_vault_use(host, caller, vault_use_allowed) {
        return refused;
    }
    // Stop and the end of a run wait for this fence, and a request can take a minute. So the fence
    // is released here, and [run_ended] cancels the request instead.
    drop(fenced);

    // Asked again right before the request goes out: the fence, the mode or the run may have ended meanwhile. What a person
    // approved is still approved.
    let alone = crate::control::gate::may_use_secret_alone(host, caller, Some(&target)).await;
    let gate = crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        "secret.fetch",
        Some(&target),
    );
    if let Err(refused) = gate.await.map(drop) {
        return refused;
    }
    let request = SecretFetchRequest {
        secret: args.secret.clone(),
        url: args.url.clone(),
        method: args.method.clone(),
        headers: args.headers.clone(),
        username: args.username.clone(),
        body: args.body.clone(),
        timeout: std::time::Duration::from_millis(args.timeout_ms()),
        max_bytes: usize::try_from(args.max_bytes()).unwrap_or(usize::MAX),
    };
    let adapter = ManagedSecretsVaultAdapter::new(&vault, caller.thread_id.clone(), alone);
    let fetched = tokio::select! {
        biased;
        () = run_ended(host, caller, &mut run_events) => {
            return SurfaceResult::err(
                ErrorCode::Cancelled,
                "no_active_run",
                "The calling run ended, so the request was cancelled. The site may already have received it.",
                false,
            );
        }
        fetched = fetch_secret(&adapter, request) => fetched,
    };
    let response = match fetched {
        Ok(response) => response,
        Err(error) => return secret_fetch_error(error),
    };
    let mut out = json!({
        "status": response.status,
        "headers": response.headers,
        "finalUrl": response.final_url,
        "body": response.body,
        "truncated": response.truncated,
    });
    // The core removed this secret. This removes every other secret the host knows.
    crate::control::redact_host_value(host, &mut out);
    fit_secret_fetch_reply(&mut out);
    SurfaceResult::ok(out)
}

/// Returns once the caller's run is no longer live. Every stop, run end and host shutdown wakes it.
pub(crate) async fn run_ended(
    host: &Host,
    caller: &Caller,
    events: &mut broadcast::Receiver<Option<goat2_contracts::ThreadId>>,
) {
    while host.caller_live(caller) {
        if let Err(broadcast::error::RecvError::Closed) = events.recv().await {
            return;
        }
    }
}

/// Shortens the body until the reply fits the outbound limit. The router replaces a larger reply
/// with a short preview, which would lose the HTTP status of a request that already ran.
pub(crate) fn fit_secret_fetch_reply(out: &mut Value) {
    let Value::String(body) = out["body"].take() else {
        return;
    };
    let rest = out.to_string().len() + REPLY_ENVELOPE_BYTES;
    let mut room = WRITE_RECEIPT_HARD_MAX_BYTES.saturating_sub(rest);
    let mut keep = 0;
    for ch in body.chars() {
        // The size of the character in JSON text.
        let size = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => ch.len_utf8(),
        };
        if size > room {
            out["truncated"] = json!(true);
            break;
        }
        room -= size;
        keep += ch.len_utf8();
    }
    out["body"] = json!(&body[..keep]);
}

fn secret_fetch_error(error: SecretFetchError) -> SurfaceResult {
    use SecretFetchError as E;
    // retryable means the same call may be repeated. A request that failed on the way may have reached
    // the site, so its id stays used.
    let (code, retryable) = match error {
        E::InvalidUrl
        | E::PlaceholderRefused
        | E::MethodNotAllowed
        | E::HeaderRefused
        | E::MissingPlaceholder => (ErrorCode::InvalidRequest, false),
        E::HostNotAllowed | E::PrivateAddress => (ErrorCode::PermissionDenied, false),
        E::SecretUnavailable => (ErrorCode::NotFound, false),
        E::SecretTooShort
        | E::RedirectRefused
        | E::EncodingRefused
        | E::UnsupportedResponse
        | E::InvalidBody => (ErrorCode::FailedPrecondition, false),
        E::DnsFailed | E::VaultUnavailable => (ErrorCode::Unavailable, true),
        E::RequestFailed => (ErrorCode::Unavailable, false),
        E::Timeout => (ErrorCode::Timeout, false),
    };
    SurfaceResult::err(code, error.code(), error.to_string(), retryable)
}
