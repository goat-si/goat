//! `skill.list`, `skill.set_enabled` and `secret.list` host handlers.

use super::*;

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
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot list personal skills; built-in skills remain available with scope built_in.",
            false,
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
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "skill_list_failed",
                    err.to_string(),
                    false,
                );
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
            return SurfaceResult::err(
                ErrorCode::Internal,
                "settings_update_failed",
                crate::control::redact_host_text(host, &message),
                false,
            );
        }
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "settings_update_failed",
                "Settings update task failed.",
                false,
            );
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
