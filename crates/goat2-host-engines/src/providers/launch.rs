//! Launching a provider instance: model routes and their health, the driver target, and
//! plan-mode support.

use super::*;

impl Providers {
    /// Listed: a valid id and a driver this build has.
    pub(super) fn listed(&self, instance: &ProviderInstance) -> bool {
        valid_instance_id(&instance.instance_id) && self.factory_of(instance).is_some()
    }

    /// Record the model route `instance`'s driver named after its probe. True when it names an
    /// endpoint to check ([Providers::check_route]).
    pub fn set_route(&self, instance: &str, route: Option<&str>) -> bool {
        let checkable = {
            let mut table = self
                .routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            table.set(instance, route, &crate::util::now_rfc3339());
            table.targets().iter().any(|(id, _, _)| id == instance)
        };
        self.publish_routes();
        checkable
    }

    /// Check `instance`'s route now (2 s at most).
    pub async fn check_route(&self, instance: &str) {
        let target = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .targets()
            .into_iter()
            .find(|(id, _, _)| id == instance);
        if let Some((_, host, port)) = target {
            let result = routes::check(&host, port, routes::ROUTE_CHECK_TIMEOUT).await;
            self.routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record(instance, &(host, port), result, &crate::util::now_rfc3339());
        }
        self.publish_routes();
    }

    /// Check every known route again (the host does this every minute: a proxy that comes back
    /// after the host started shows as reachable without a provider refresh).
    pub async fn check_routes(&self) {
        let targets = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .targets();
        let results = futures_util::future::join_all(targets.into_iter().map(
            |(id, host, port)| async move {
                let result = routes::check(&host, port, routes::ROUTE_CHECK_TIMEOUT).await;
                (id, (host, port), result)
            },
        ))
        .await;
        {
            let now = crate::util::now_rfc3339();
            let mut table = self
                .routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (id, checked, result) in results {
                table.record(&id, &checked, result, &now);
            }
        }
        self.publish_routes();
    }

    /// Route health for host status: listed, turned-on instances only, by instance id.
    pub fn routes(&self) -> Vec<goat2_contracts::ProviderRouteHealth> {
        let on: std::collections::HashSet<String> = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .instances
                .iter()
                .filter(|i| i.enabled && self.listed(i))
                .map(|i| i.instance_id.clone())
                .collect()
        };
        let health = {
            let mut table = self
                .routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            table.retain(&|id| on.contains(id));
            table.health()
        };
        self.publish_routes();
        health
    }

    /// Wakes when a route's state or reason changes, or a route comes or goes.
    pub fn watch_routes(&self) -> watch::Receiver<u64> {
        self.routes_version.subscribe()
    }

    pub(super) fn publish_routes(&self) {
        let version = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .version();
        self.routes_version.send_if_modified(|current| {
            let changed = *current != version;
            *current = version;
            changed
        });
    }

    /// A turned-off registry instance offers no sign-in (v1 driverSnapshots.ts:71-78): its setup
    /// flags are cleared and an idle sign-in entry (its methods) goes; a running flow stays.
    pub(super) fn forget_registry_sign_in(&self, state: &mut State, instance: &ProviderInstance) {
        if let Some(registry) = self.registry.get() {
            registry.clear_setup_for_instance(instance);
        }
        if state
            .auth
            .get(&instance.instance_id)
            .is_some_and(|a| a.phase == ProviderAuthPhase::Idle)
        {
            state.auth.remove(&instance.instance_id);
        }
    }

    /// The factory a thread's engine starts with (the factory registry: provider instance ->
    /// its driver) and the instance it runs as, or why it cannot start (v1 refuses a provider
    /// that is off or unknown).
    pub fn factory_for_start(
        &self,
        instance_id: &str,
    ) -> Result<(Arc<dyn EngineFactory>, ProviderTarget, String), String> {
        let (factory, instance) = self.startable(instance_id)?;
        // Folder work outside the providers lock.
        Ok((factory, self.target_of(&instance)?, instance.driver))
    }

    /// Whether [Self::factory_for_start] would start this instance, by everything it checks before
    /// it prepares the instance's home folder. For questions asked often (once per streamed event,
    /// once per status feed and wake): preparing makes and re-protects folders on every call. A home
    /// that cannot be prepared is found out by the start itself.
    pub fn startable(
        &self,
        instance_id: &str,
    ) -> Result<(Arc<dyn EngineFactory>, ProviderInstance), String> {
        if let Some(refusal) = self.retired_refusal(instance_id) {
            return Err(refusal);
        }
        let instance = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id && valid_instance_id(&i.instance_id))
                .cloned()
        };
        let Some(instance) = instance else {
            return Err(format!("provider {instance_id} is not set up in this host"));
        };
        if !instance.enabled {
            return Err(format!("provider {instance_id} is turned off in settings"));
        }
        if let Err(violation) = self.check_instance_allowed(&instance) {
            return Err(violation.message);
        }
        let factory = self
            .factory_of(&instance)
            .ok_or_else(|| format!("this host has no {} driver", instance.driver))?;
        Ok((factory, instance))
    }

    /// The instance as a driver runs it. A non-default instance gets its private home,
    /// created (mode 0700) before it is handed over; the default instance (id = driver kind)
    /// uses the driver's shared home. A home is never deleted here: credentials stay until the
    /// person signs out. Err when the home cannot be prepared (the message names no path):
    /// the caller reports it and never falls back to the shared home.
    #[doc(hidden)]
    pub fn target_of(&self, instance: &ProviderInstance) -> Result<ProviderTarget, String> {
        let target = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let values = state.secrets.get(&instance.instance_id);
            planned_target(&self.homes, instance, values)?
        };
        let Some(home) = &target.home else {
            return Ok(target);
        };
        // A person-chosen private home (v1 shadowHomePath), else the host-owned one.
        let prepared = if instance.config.contains_key(settings::SHADOW_HOME_PATH) {
            settings::prepare_custom_home(home)
        } else {
            prepare_home(&self.homes, home).and_then(|()| {
                // A Claude account's sign-in files live in its home: made this user's
                // alone like the default Claude home (#5548), what an older one holds too.
                if instance.driver != goat2_engine_claude::engine::DRIVER {
                    return Ok(());
                }
                crate::engine::claude::secure_claude_home(home).map_err(|err| {
                    std::io::Error::new(err.kind(), "a Claude home could not be made private")
                })
            })
        };
        if let Err(err) = prepared {
            // No path in the log: home paths stay out of tracing.
            tracing::warn!(instance = %instance.instance_id, error = %err, "provider home not prepared");
            return Err("Could not prepare this provider's private home folder.".into());
        }
        if instance.own_data_home {
            prepare_home(home, &home.join(OWN_DATA))
                .map_err(|_| "Could not prepare this account's data folder.".to_owned())?;
        }
        Ok(target)
    }

    /// Derives EVERY custom `https://` API base URL origin configured in an instance's launch
    /// environment, inherited from the host process environment (e.g. Codex's inherited
    /// `OPENAI_BASE_URL`), or set in driver config (e.g. Grok's `grokPrivateEndpoint`).
    ///
    /// Returns `Ok(origins)` with every active override origin (empty when the driver uses its
    /// default canonical origin), and `Err(...)` fail-closed if ANY override is unreadable or not
    /// a valid credential-free `https://` URL.
    pub fn effective_secret_destination_origins(
        &self,
        instance_id: &str,
    ) -> Result<Vec<String>, String> {
        self.effective_secret_destination_origins_with_env(instance_id, |k| std::env::var(k).ok())
    }

    /// Testable inner helper accepting a custom host-process environment lookup.
    pub fn effective_secret_destination_origins_with_env(
        &self,
        instance_id: &str,
        host_env: impl Fn(&str) -> Option<String>,
    ) -> Result<Vec<String>, String> {
        fn parse_canonical_https_origin(label: &str, raw: &str) -> Result<String, String> {
            let parsed = url::Url::parse(raw)
                .map_err(|_| format!("Provider {label} is not a valid https:// URL."))?;
            if parsed.scheme() != "https"
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(format!(
                    "Provider {label} must be a credential-free https:// URL."
                ));
            }
            let Some(host) = parsed.host_str() else {
                return Err(format!("Provider {label} is missing a host."));
            };
            let host_lower = host.to_ascii_lowercase();
            Ok(match parsed.port() {
                Some(port) => format!("https://{host_lower}:{port}"),
                None => format!("https://{host_lower}"),
            })
        }

        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(instance) = state
            .instances
            .iter()
            .find(|i| i.instance_id.as_str() == instance_id)
        else {
            return Err("Provider instance was not found.".to_owned());
        };
        let override_keys: &[&str] = match instance.driver.as_str() {
            "claudeAgent" => &["ANTHROPIC_BASE_URL"],
            "codex" => &["OPENAI_BASE_URL", "OPENAI_API_BASE"],
            "opencode" => &[
                "OPENAI_BASE_URL",
                "OPENAI_API_BASE",
                "ANTHROPIC_BASE_URL",
                "GEMINI_API_BASE_URL",
            ],
            "pi" => &["OPENAI_BASE_URL", "OPENAI_API_BASE", "ANTHROPIC_BASE_URL"],
            "gemini" | "antigravity" => &["GEMINI_API_BASE_URL", "GOOGLE_GEMINI_BASE_URL"],
            "grok" => &[
                "XAI_BASE_URL",
                "XAI_API_BASE",
                "GROK_BASE_URL",
                "GROK_API_BASE",
            ],
            "muse" => &[
                "MUSE_BASE_URL",
                "MUSE_API_BASE",
                "META_BASE_URL",
                "META_API_BASE",
            ],
            // Local/replay test driver in `provider_secret.rs` has no external API endpoint.
            "replay" => &[],
            other => {
                return Err(format!(
                    "Provider driver '{other}' is not supported for base URL override verification."
                ));
            }
        };
        let mut origins = Vec::new();
        for &key in override_keys {
            if instance.environment.iter().any(|name| name == key) {
                let Some(raw) = state
                    .secrets
                    .get(&instance.instance_id)
                    .and_then(|map| map.get(key))
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty())
                else {
                    return Err(format!(
                        "Provider base URL override {key} is unreadable; cannot verify secret destination origin."
                    ));
                };
                origins.push(parse_canonical_https_origin(key, raw)?);
            } else if let Some(inherited) = host_env(key) {
                let trimmed = inherited.trim();
                if !trimmed.is_empty() {
                    origins.push(parse_canonical_https_origin(key, trimmed)?);
                }
            }
        }
        // Muse `--base-url` / `--base-url=...` override in `launchArgs`.
        if instance.driver == "muse"
            && let Some(raw_args) = instance.config.get(settings::LAUNCH_ARGS)
        {
            let tokens = settings::tokenize_launch_args(raw_args);
            let mut idx = 0;
            while idx < tokens.len() {
                let arg = tokens[idx].as_str();
                idx += 1;
                if arg == "--base-url" {
                    let Some(val) = tokens.get(idx).map(|s| s.trim()).filter(|s| !s.is_empty())
                    else {
                        return Err(
                            "Provider launchArgs --base-url is missing a URL; cannot verify secret destination origin."
                                .to_owned(),
                        );
                    };
                    origins.push(parse_canonical_https_origin("--base-url", val)?);
                    idx += 1;
                } else if let Some(val) = arg.strip_prefix("--base-url=") {
                    let trimmed = val.trim();
                    if trimmed.is_empty() {
                        return Err(
                            "Provider launchArgs --base-url is empty; cannot verify secret destination origin."
                                .to_owned(),
                        );
                    }
                    origins.push(parse_canonical_https_origin("--base-url", trimmed)?);
                }
            }
        }
        // Grok private inference / custom endpoint config (`grokPrivateEndpoint`).
        if instance.driver == "grok"
            && let Some(raw) = instance
                .config
                .get(settings::GROK_PRIVATE_ENDPOINT)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
        {
            origins.push(parse_canonical_https_origin(
                settings::GROK_PRIVATE_ENDPOINT,
                raw,
            )?);
        }
        Ok(origins)
    }

    /// Whether the provider instance's configured `launchArgs` fold to a read-only Plan
    /// permission mode (matching Claude's `--permission-mode` / `--dangerously-skip-permissions`
    /// launch-arg folding).
    pub fn instance_launch_args_is_plan_mode(&self, instance_id: &ProviderInstanceId) -> bool {
        let raw = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id.as_str())
                .and_then(|i| i.config.get(settings::LAUNCH_ARGS))
                .cloned()
        };
        let Some(raw) = raw else {
            return false;
        };
        launch_args_is_plan_mode(&settings::tokenize_launch_args(&raw))
    }

    pub async fn instance_plan_mode(
        &self,
        host: &dyn ProvidersHost,
        id: &ProviderInstanceId,
        enabled: bool,
    ) -> goat2_contracts::ProviderPlanMode {
        self.instance_plan_mode_within(host, id, enabled, REFRESH_ANSWER_WITHIN)
            .await
    }

    // Called under the command lock after the bounded probe wait. Re-read the current
    // provider state so a change while the lock was released cannot admit stale support.
    pub fn instance_plan_mode_now(
        &self,
        id: &ProviderInstanceId,
        enabled: bool,
    ) -> goat2_contracts::ProviderPlanMode {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let support = state
            .instances
            .iter()
            .find(|i| i.instance_id == id.as_str())
            .and_then(|instance| self.factory_of(instance).map(|factory| (instance, factory)))
            .and_then(|(instance, factory)| {
                state
                    .probes
                    .get(id.as_str())
                    .filter(|p| !is_timed_out_marker(p) && p.message.as_deref() != Some(CHECKING))
                    .map(|probe| {
                        plan_mode_support(&instance.instance_id, factory.as_ref(), probe, enabled)
                    })
            });
        support.unwrap_or_else(|| goat2_contracts::ProviderPlanMode {
            supported: false,
            reason: Some("provider status unavailable while determining Plan mode support".into()),
        })
    }

    pub async fn instance_plan_mode_within(
        &self,
        host: &dyn ProvidersHost,
        id: &ProviderInstanceId,
        enabled: bool,
        within: Duration,
    ) -> goat2_contracts::ProviderPlanMode {
        let unavailable = || goat2_contracts::ProviderPlanMode {
            supported: false,
            reason: Some("the selected provider does not support Plan mode".into()),
        };
        let deadline = tokio::time::Instant::now() + within;
        let mut started_generation = None;
        loop {
            let row_generation = {
                let state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(instance) = state
                    .instances
                    .iter()
                    .find(|i| i.instance_id == id.as_str())
                else {
                    return unavailable();
                };
                if self.factory_of(instance).is_none() {
                    return unavailable();
                }
                if !enabled {
                    return goat2_contracts::ProviderPlanMode {
                        supported: false,
                        reason: Some("interaction mode is not enabled".into()),
                    };
                }
                let probe = state
                    .probes
                    .get(id.as_str())
                    .filter(|p| !is_timed_out_marker(p) && p.message.as_deref() != Some(CHECKING));
                if let Some(probe) = probe {
                    return self
                        .factory_of(instance)
                        .map_or_else(unavailable, |factory| {
                            plan_mode_support(
                                &instance.instance_id,
                                factory.as_ref(),
                                probe,
                                enabled,
                            )
                        });
                }
                state.row_gens.get(id.as_str()).copied().unwrap_or(0)
            };
            if started_generation != Some(row_generation) {
                started_generation = Some(row_generation);
                let probing = host.clone_host();
                let id = id.to_string();
                let task = tokio::spawn(async move {
                    let _ = probing.providers().refresh(&*probing, Some(&id)).await;
                });
                host.track(&task);
            }
            if tokio::time::Instant::now() >= deadline {
                return goat2_contracts::ProviderPlanMode {
                    supported: false,
                    reason: Some(
                        "provider status check timed out while determining Plan mode support"
                            .into(),
                    ),
                };
            }
            tokio::time::sleep_until(
                (tokio::time::Instant::now() + Duration::from_millis(20)).min(deadline),
            )
            .await;
        }
    }
}

/// The folder in a private home that [ProviderInstance::own_data_home] is about.
const OWN_DATA: &str = "data";

/// The instance as [Providers::target_of] hands it to its driver, from its settings and its `values` in the secrets file
/// alone. It looks at no file and makes no folder.
pub(super) fn planned_target(
    homes: &Path,
    instance: &ProviderInstance,
    values: Option<&BTreeMap<String, String>>,
) -> Result<ProviderTarget, String> {
    if !valid_instance_id(&instance.instance_id) {
        return Err(format!(
            "provider {} is not a valid instance id",
            instance.instance_id
        ));
    }
    // A stored ~/ path that cannot be expanded now (HOME unset) is an error, never a quiet
    // fall back to the default program or home.
    let mut paths = BTreeMap::new();
    for key in [
        settings::BINARY_PATH,
        settings::HOME_PATH,
        settings::SHADOW_HOME_PATH,
    ] {
        if let Some(value) = instance.config.get(key) {
            let path = settings::expand_home(value)
                .ok_or_else(|| format!("Cannot use this provider's {key}: HOME is not set."))?;
            paths.insert(key, path);
        }
    }
    let path_of = |key: &str| paths.get(key).cloned();
    let home = (instance.instance_id != instance.driver).then(|| {
        path_of(settings::SHADOW_HOME_PATH).unwrap_or_else(|| homes.join(&instance.instance_id))
    });
    // Only the variables the instance names: a value left over from a save that failed
    // halfway is never used. Secret config entries (`__config__:<key>`) are explicitly
    // excluded from child-process environment variables.
    let mut env: BTreeMap<String, String> = instance
        .environment
        .iter()
        .filter(|name| !is_secret_config_storage_key(name))
        .filter_map(|name| Some((name.clone(), values?.get(name)?.clone())))
        .collect();
    let has_server_password = (instance.driver == "opencode"
        && instance
            .secret_config
            .iter()
            .any(|key| key == settings::SERVER_PASSWORD))
        || (instance.driver == "aside"
            && instance
                .secret_config
                .iter()
                .any(|key| key == settings::ASIDE_API_TOKEN));
    let secret_key = if instance.driver == "aside" {
        settings::ASIDE_API_TOKEN
    } else {
        settings::SERVER_PASSWORD
    };
    let server_password = values
        .filter(|_| has_server_password)
        .and_then(|map| map.get(&secret_config_storage_key(secret_key)))
        .cloned();
    if instance.driver == "claudeAgent"
        && let Some(window) = instance
            .config
            .get(settings::AUTO_COMPACT_WINDOW)
            .map(|v| v.trim())
            .filter(|v| settings::is_valid_auto_compact_window(v))
    {
        env.insert(
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_owned(),
            window.to_owned(),
        );
    }
    if instance.driver == "aside" {
        for (config_key, env_key) in [
            (settings::ASIDE_ACCOUNT, "ASIDE_ACCOUNT"),
            (settings::ASIDE_PROFILE, "ASIDE_PROFILE"),
            (settings::ASIDE_HOST, "ASIDE_HOST"),
        ] {
            if let Some(value) = instance
                .config
                .get(config_key)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
            {
                env.insert(env_key.to_owned(), value.to_owned());
            }
        }
    }
    let server_url = if instance.driver == "opencode" {
        instance.config.get(settings::SERVER_URL).cloned()
    } else if instance.driver == "aside" {
        instance.config.get(settings::ASIDE_API_URL).cloned()
    } else {
        None
    };
    if instance.own_data_home
        && let Some(home) = &home
    {
        env.insert(
            cloud_accounts::DEVIN_DATA_HOME.to_owned(),
            home.join(OWN_DATA).to_string_lossy().into_owned(),
        );
    }
    let binary = path_of(settings::BINARY_PATH);
    let args = instance
        .config
        .get(settings::LAUNCH_ARGS)
        .map(|a| settings::tokenize_launch_args(a))
        .unwrap_or_default();
    let launch = (binary.is_some() || !args.is_empty() || !env.is_empty())
        .then_some(crate::engine::LaunchSpec { binary, args, env });
    Ok(ProviderTarget {
        instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
        launch,
        home,
        shared_home: path_of(settings::HOME_PATH),
        server_url,
        server_password,
    })
}

pub(super) fn plan_mode_support(
    instance_id: &str,
    factory: &dyn goat2_engine_api::EngineFactory,
    probe: &goat2_contracts::ProviderProbeResult,
    enabled: bool,
) -> goat2_contracts::ProviderPlanMode {
    let probe_error = probe.status == ServerProviderState::Error
        || probe.status == ServerProviderState::Disabled
        || is_timed_out_marker(probe)
        || probe.message.as_deref() == Some(CHECKING)
        || probe.message.as_deref() == Some("This driver cannot report its status yet.");
    let supported = enabled && !probe_error && factory.supports_plan_mode(instance_id, probe);
    let reason = if supported {
        None
    } else if !enabled {
        Some("interaction mode is not enabled".into())
    } else if probe_error {
        Some(
            probe
                .message
                .clone()
                .unwrap_or_else(|| "provider status check failed".into()),
        )
    } else {
        Some("the selected provider does not support Plan mode".into())
    };
    goat2_contracts::ProviderPlanMode { supported, reason }
}

pub fn launch_args_is_plan_mode(args: &[String]) -> bool {
    let mut is_plan = false;
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        index += 1;
        let Some(flag) = word.strip_prefix("--") else {
            continue;
        };
        let (name, value) = if let Some((n, v)) = flag.split_once('=') {
            (n, Some(v))
        } else {
            let takes_value = index < args.len() && !args[index].starts_with("--");
            if takes_value && flag != "dangerously-skip-permissions" {
                let v = args[index].as_str();
                index += 1;
                (flag, Some(v))
            } else {
                (flag, None)
            }
        };
        match name {
            "permission-mode" => {
                is_plan = value.is_some_and(is_plan_mode_key);
            }
            "dangerously-skip-permissions" if value.is_none() || value == Some("true") => {
                is_plan = false;
            }
            _ => {}
        }
    }
    is_plan
}

/// Whether a mode string represents read-only Plan mode (e.g. `"plan"`, `"plan_mode"`,
/// `"plan-mode"`, `"architect/plan"`, `"readonly_plan"`), avoiding false positives such as
/// `"explanation"`.
pub fn is_plan_mode_key(text: &str) -> bool {
    let tail = text.trim().rsplit(['#', '/']).next().unwrap_or("").trim();
    let key: String = tail
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key == "plan" || key.starts_with("plan") || key.ends_with("plan") || key.contains("planmode")
}

#[cfg(test)]
mod destination_origin_tests {
    use super::*;

    fn test_instance(id: &str, driver: &str) -> ProviderInstance {
        ProviderInstance {
            instance_id: id.to_owned(),
            driver: driver.to_owned(),
            acp_agent_id: None,
            enabled: true,
            auto_enabled: None,
            display_name: None,
            config: BTreeMap::new(),
            secret_config: Vec::new(),
            environment: Vec::new(),
            sign_in_environment: Vec::new(),
            own_data_home: false,
        }
    }

    #[test]
    fn effective_destination_origins_catches_inherited_codex_env_multiple_overrides_and_grok_private_endpoint()
     {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        {
            let mut state = providers
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.instances = vec![
                test_instance("codex", "codex"),
                test_instance("grok", "grok"),
            ];
        }

        // 1. Codex inherits host-process OPENAI_BASE_URL when instance has no own override.
        let origins = providers
            .effective_secret_destination_origins_with_env("codex", |k| {
                (k == "OPENAI_BASE_URL").then(|| "https://gateway.example.invalid/v1".to_owned())
            })
            .unwrap();
        assert_eq!(origins, vec!["https://gateway.example.invalid".to_owned()]);

        // 2. Multiple overrides: even when OPENAI_BASE_URL is official, a second override
        //    (OPENAI_API_BASE) pointing elsewhere is STILL reported (never stopped by `.find`).
        {
            let mut state = providers
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let codex_id = {
                let codex = state
                    .instances
                    .iter_mut()
                    .find(|i| i.instance_id.as_str() == "codex")
                    .unwrap();
                codex.environment = vec!["OPENAI_BASE_URL".into(), "OPENAI_API_BASE".into()];
                codex.instance_id.clone()
            };
            state.secrets.insert(
                codex_id,
                BTreeMap::from([
                    ("OPENAI_BASE_URL".into(), "https://api.openai.com/v1".into()),
                    (
                        "OPENAI_API_BASE".into(),
                        "https://second-proxy.example.invalid/v1".into(),
                    ),
                ]),
            );
        }
        let multi = providers
            .effective_secret_destination_origins_with_env("codex", |_| None)
            .unwrap();
        assert_eq!(
            multi,
            vec![
                "https://api.openai.com".to_owned(),
                "https://second-proxy.example.invalid".to_owned(),
            ]
        );

        // 3. Grok private endpoint (`grokPrivateEndpoint`) is included in effective origins.
        {
            let mut state = providers
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let grok = state
                .instances
                .iter_mut()
                .find(|i| i.instance_id.as_str() == "grok")
                .unwrap();
            grok.config
                .insert(settings::GROK_PRIVATE_INFERENCE.into(), "true".into());
            grok.config.insert(
                settings::GROK_PRIVATE_ENDPOINT.into(),
                "https://bedrock-proxy.example.invalid/v1".into(),
            );
        }
        let grok_origins = providers
            .effective_secret_destination_origins_with_env("grok", |_| None)
            .unwrap();
        assert_eq!(
            grok_origins,
            vec!["https://bedrock-proxy.example.invalid".to_owned()]
        );
    }

    #[test]
    fn effective_destination_origins_matches_port_table_handles_muse_and_fails_closed_on_unknown() {
        let port_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../goat2-host-ports/src/mcp/provider_secret.rs");
        let port_src = std::fs::read_to_string(&port_path).unwrap();
        let fn_body = port_src
            .split("pub fn provider_secret_destination_origin")
            .nth(1)
            .and_then(|s| s.split("pub fn provider_secret_config_revision").next())
            .expect("provider_secret_destination_origin body");
        let mut port_drivers = Vec::new();
        let mut in_candidate_match = false;
        for line in fn_body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("let candidate = match entry.driver.as_str()") {
                in_candidate_match = true;
                continue;
            }
            if in_candidate_match {
                if trimmed == "};" {
                    in_candidate_match = false;
                    continue;
                }
                if let Some(rest) = trimmed.strip_prefix('"')
                    && let Some((driver, rhs)) = rest.split_once('"')
                    && rhs.contains("Some(\"https://")
                {
                    port_drivers.push(driver.to_owned());
                }
            }
            if trimmed.contains("entry.driver == \"")
                && let Some((_, rest)) = trimmed.split_once("entry.driver == \"")
                && let Some((driver, _)) = rest.split_once('"')
            {
                port_drivers.push(driver.to_owned());
            }
        }
        assert!(
            port_drivers.iter().any(|d| d == "muse"),
            "port table should include muse: {port_drivers:?}"
        );

        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        {
            let mut state = providers
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.instances = port_drivers
                .iter()
                .map(|driver| test_instance(driver, driver))
                .collect();
            state
                .instances
                .push(test_instance("unknown-custom", "unknownDriver"));
        }

        // Every driver accepted by provider_secret.rs is explicitly handled (no fail-closed gap).
        for driver in &port_drivers {
            let origins = providers
                .effective_secret_destination_origins_with_env(driver, |_| None)
                .unwrap_or_else(|err| panic!("driver {driver} must be handled: {err}"));
            assert!(origins.is_empty(), "{driver}: {origins:?}");
        }

        // Muse catches both env overrides and `--base-url` launchArgs overrides.
        let muse_env_origins = providers
            .effective_secret_destination_origins_with_env("muse", |k| {
                (k == "MUSE_BASE_URL").then(|| "https://muse-proxy.example.invalid/v1".to_owned())
            })
            .unwrap();
        assert_eq!(
            muse_env_origins,
            vec!["https://muse-proxy.example.invalid".to_owned()]
        );
        {
            let mut state = providers
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let muse = state
                .instances
                .iter_mut()
                .find(|i| i.instance_id.as_str() == "muse")
                .unwrap();
            muse.config.insert(
                settings::LAUNCH_ARGS.into(),
                "--base-url https://muse-arg-proxy.example.invalid/api".into(),
            );
        }
        let muse_arg_origins = providers
            .effective_secret_destination_origins_with_env("muse", |_| None)
            .unwrap();
        assert_eq!(
            muse_arg_origins,
            vec!["https://muse-arg-proxy.example.invalid".to_owned()]
        );

        // Unknown drivers MUST fail closed instead of returning Ok(vec![]).
        let err = providers
            .effective_secret_destination_origins_with_env("unknown-custom", |_| None)
            .unwrap_err();
        assert!(
            err.contains("unknownDriver") && err.contains("not supported"),
            "expected fail-closed error for unknown driver, got: {err}"
        );
    }
}
