use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    AcpRegistryUrlAuthAction, ProviderAuthPhase, ProviderInstanceId, ServerProviderEntry,
    ServerProviderState,
};
use tokio::sync::watch;

use super::settings;
use super::state::{
    ACP_REGISTRY, FILE, HOMES, ProviderInstance, ProviderList, ProviderRefusal, Providers,
    RegistryAgents, SECRETS_FILE, State, is_secret_config_storage_key, latest_usage_in,
    merged_config, prepare_home, secret_config_storage_key, valid_instance_id, valid_sign_in_url,
};
use crate::core::Host;
use crate::engine::{EngineFactory, ProviderTarget};

impl Providers {
    /// `factories`: driver kind (v1 `ProviderDriverKind` slug) -> its factory.
    pub fn open(data_dir: &Path, factories: BTreeMap<String, Arc<dyn EngineFactory>>) -> Self {
        let path = data_dir.join(FILE);
        // An unreadable file is kept aside under a timestamped name, never overwritten.
        let set_aside = |why: &dyn std::fmt::Display| {
            let aside = path.with_extension(format!(
                "json.unreadable-{}",
                crate::util::now_rfc3339().replace(':', "-")
            ));
            tracing::error!(%why, aside = %aside.display(), "provider instances unreadable; using defaults");
            let _ = std::fs::rename(&path, &aside);
        };
        let mut instances: Vec<ProviderInstance> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                set_aside(&err);
                Vec::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                set_aside(&err);
                Vec::new()
            }
        };
        for driver in factories.keys() {
            if !instances.iter().any(|i| &i.instance_id == driver) {
                instances.push(ProviderInstance {
                    instance_id: driver.clone(),
                    driver: driver.clone(),
                    enabled: true,
                    ..Default::default()
                });
            }
        }
        // Variable values. An unreadable file is kept aside (never overwritten, its content
        // never logged); the instances then start without values.
        let secrets_path = data_dir.join(SECRETS_FILE);
        let secrets: BTreeMap<String, BTreeMap<String, String>> = match std::fs::read(&secrets_path)
        {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                let aside = secrets_path.with_extension(format!(
                    "json.unreadable-{}",
                    crate::util::now_rfc3339().replace(':', "-")
                ));
                tracing::error!("provider environment values unreadable; kept aside");
                let _ = std::fs::rename(&secrets_path, &aside);
                BTreeMap::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => {
                // Unreadable (permissions, I/O): kept aside too, never overwritten.
                let aside = secrets_path.with_extension(format!(
                    "json.unreadable-{}",
                    crate::util::now_rfc3339().replace(':', "-")
                ));
                tracing::error!("provider environment values unreadable; kept aside");
                let _ = std::fs::rename(&secrets_path, &aside);
                BTreeMap::new()
            }
        };
        for instance in &instances {
            if instance.driver == crate::engine::acp::ANTIGRAVITY {
                let full_config = merged_config(instance, secrets.get(&instance.instance_id));
                crate::engine::acp::update_antigravity_auth(
                    data_dir,
                    &instance.instance_id,
                    &full_config,
                );
            }
        }
        Self {
            data_dir: data_dir.to_path_buf(),
            path,
            secrets_path,
            homes: data_dir.join(HOMES),
            factories,
            registry: OnceLock::new(),
            state: Mutex::new(State {
                instances,
                probes: HashMap::new(),
                auth: HashMap::new(),
                installs: HashMap::new(),
                usage: HashMap::new(),
                usage_seq: 0,
                usage_epochs: HashMap::new(),
                gens: HashMap::new(),
                row_gens: HashMap::new(),
                ready: false,
                secrets,
                settings_version: 0,
            }),
            writer: Mutex::new(()),
            list: watch::channel(None).0,
            initial_probe: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<ProviderList> {
        self.list.subscribe()
    }

    /// Serve `acpRegistry` instances from `registry`. Set once, and before the first probe, as
    /// `server.rs` does through `Host::set_acp_registry`: an instance probed before it is set
    /// has no factory and is left out of the list.
    pub fn set_registry(&self, registry: Arc<dyn RegistryAgents>) {
        if self.registry.set(Arc::clone(&registry)).is_ok() {
            let instances: Vec<ProviderInstance> = self
                .state
                .lock()
                .expect("providers")
                .instances
                .iter()
                .filter(|i| i.driver == ACP_REGISTRY)
                .cloned()
                .collect();
            for instance in &instances {
                registry.sync_instance(instance);
            }
        }
    }

    /// The factory an instance runs on: its driver's, or for `acpRegistry` its agent's / local
    /// command's engine.
    pub(super) fn factory_of(&self, instance: &ProviderInstance) -> Option<Arc<dyn EngineFactory>> {
        if instance.driver == ACP_REGISTRY {
            return self.registry.get()?.factory_for_instance(instance);
        }
        self.factories.get(&instance.driver).cloned()
    }

    /// The instance's setup flags: a registry agent's per instance, else its driver's.
    pub(super) fn setup_of(
        &self,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
    ) -> goat2_contracts::ProviderSetup {
        match (instance.driver == ACP_REGISTRY, self.registry.get()) {
            (true, Some(registry)) => registry.setup_for_instance(instance),
            _ => factory.setup(),
        }
    }

    /// True exactly once: the caller starts the initial probes.
    pub fn claim_initial_probe(&self) -> bool {
        !self
            .initial_probe
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// The latest published list (`None` before the first probes finished).
    pub fn current(&self) -> ProviderList {
        self.list.borrow().clone()
    }

    /// Every non-empty stored secret value, for provider.list's redaction. Values must remain in
    /// memory and must never be logged or returned to clients. Values of at least
    /// [MIN_SECRET_CHARS] are redacted as substrings; shorter ones (stored before saves refused
    /// them) only by exact whole-field equality, since short needles corrupt normal text.
    pub(crate) fn redaction_values(&self) -> Vec<String> {
        let state = self.state.lock().expect("providers");
        state
            .secrets
            .values()
            .flat_map(|values| values.values())
            .filter(|value| !value.is_empty())
            .cloned()
            .collect()
    }

    /// The capabilities an instance's driver reports (G16: a provider move needs both sides to
    /// support switching through a handoff). None when the instance or its driver is unknown.
    pub fn capabilities_of(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderCapabilities> {
        let instance = self.instance(instance_id)?;
        Some(self.factory_of(&instance)?.capabilities())
    }

    /// A saved provider instance, if any.
    pub fn instance(&self, instance_id: &str) -> Option<ProviderInstance> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id)
            .cloned()
    }

    /// Configured provider instance IDs in saved order.
    pub fn instance_ids(&self) -> Vec<String> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect()
    }

    /// Gap G9c: an instance of another driver that lists `model` when no instance of
    /// `instance_id`'s driver does (a model id meant for another provider). Models belong to
    /// the driver: two accounts of one driver can list different catalogs, so another instance
    /// of the same driver never counts. None when the own instance's list is unknown (no
    /// successful probe with models: failed, signed out, still checking), when no list exists
    /// yet, or when no other provider's catalog lists the model (custom ids stay allowed, also
    /// when another provider carries them as custom entries). Lane E and review P2 on 6188928354.
    pub fn model_elsewhere(&self, instance_id: &str, model: &str) -> Option<String> {
        let list = self.current()?;
        let lists = |e: &ServerProviderEntry| e.probe.models.iter().any(|m| m.slug == model);
        // Another provider owns a model only through its catalog: custom entries are ids a
        // person typed in (review r3 P2).
        let catalogs = |e: &ServerProviderEntry| {
            e.probe
                .models
                .iter()
                .any(|m| m.slug == model && !m.is_custom)
        };
        // Registry agents share the acpRegistry driver but each runs its own agent
        // (factory_of picks it by acp_agent_id or local command): each agent is a provider of its own.
        let same = |a: &ServerProviderEntry, b: &ServerProviderEntry| {
            a.driver == b.driver
                && (a.driver != ACP_REGISTRY
                    || a.instance_id == b.instance_id
                    || (a.acp_agent_id.is_some() && a.acp_agent_id == b.acp_agent_id))
        };
        let own = list
            .iter()
            .find(|e| e.instance_id.to_string() == instance_id)?;
        // The own list is known only from a probe that succeeded: a failed one can still carry
        // fallback entries (Fx's "Default"), an empty one is checking or signed out (review r3 P2).
        let known = own.probe.status == ServerProviderState::Ready && !own.probe.models.is_empty();
        if !known || list.iter().any(|e| same(e, own) && lists(e)) {
            return None;
        }
        list.iter()
            .find(|e| !same(e, own) && catalogs(e))
            .map(|e| e.instance_id.to_string())
    }

    /// The factory a thread's engine starts with (the factory registry: provider instance ->
    /// its driver) and the instance it runs as, or why it cannot start (v1 refuses a provider
    /// that is off or unknown).
    pub fn factory_for_start(
        &self,
        instance_id: &str,
    ) -> Result<(Arc<dyn EngineFactory>, ProviderTarget, String), String> {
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
        let factory = self
            .factory_of(&instance)
            .ok_or_else(|| format!("this host has no {} driver", instance.driver))?;
        // Folder work outside the providers lock.
        Ok((factory, self.target_of(&instance)?, instance.driver))
    }

    /// Refuse an instance id no listed instance has (before any probe starts).
    pub fn check_listed(&self, instance_id: &str) -> Result<(), ProviderRefusal> {
        let state = self.state.lock().expect("providers");
        if state
            .instances
            .iter()
            .any(|i| i.instance_id == instance_id && self.listed(i))
        {
            Ok(())
        } else {
            Err(ProviderRefusal::NotFound(format!(
                "No provider instance {instance_id}."
            )))
        }
    }

    /// Rebuild the list and push it when it changed. Built and sent under the state lock, so
    /// an older list never replaces a newer one. Nothing is published before the first list
    /// has a row for every listed instance.
    pub fn publish(&self, host: &Host) {
        let state = self.state.lock().expect("providers");
        self.publish_locked(host, &state);
    }

    /// [Providers::publish] with the state the caller already holds.
    pub(super) fn publish_locked(&self, host: &Host, state: &State) {
        // Order: providers state, then sign-in links, then store reads (no path takes them the
        // other way round), so the links match the state the list is built from.
        if !state.ready {
            return;
        }
        let links = host.signin_links();
        let entries = self.entries(host, state, &links);
        self.list.send_if_modified(|current| {
            if current.as_ref() == Some(&entries) {
                false
            } else {
                *current = Some(entries);
                true
            }
        });
    }

    /// Rows of listed instances that have a probe result; one still waiting for its first probe
    /// is left out (no placeholder row).
    fn entries(
        &self,
        host: &Host,
        state: &State,
        links: &[crate::core::SigninLink],
    ) -> Vec<ServerProviderEntry> {
        let mut out = Vec::new();
        for instance in &state.instances {
            if !valid_instance_id(&instance.instance_id) {
                continue; // Kept in the file, never listed or given a home.
            }
            let Some(factory) = self.factory_of(instance) else {
                continue; // A driver this build does not have: kept in the file, not listed.
            };
            let Some(probe) = state.probes.get(&instance.instance_id) else {
                continue;
            };
            let mut probe = probe.clone();
            // v1 applyAcpRegistryUrlAuthAction (driverSnapshots.ts:108-120): a registry agent's
            // sign-in waiting for consent is the row's action.
            if let Some(registry) = self
                .registry
                .get()
                .filter(|_| instance.driver == ACP_REGISTRY)
                && let Some(action) = registry
                    .url_auth_action(&instance.instance_id)
                    .filter(|a| valid_sign_in_url(&a.url))
            {
                probe.auth.action = Some(action);
            }
            if probe.auth.action.is_none()
                // Newest link first; one that is not a usable sign-in URL is never attached (it
                // would not serialize and would stop the whole frame).
                && let Some(link) = links.iter().rev().find(|l| {
                    goat2_contracts::serde_util::sign_in_url::check(&l.url).is_ok()
                        && host.store().card(&l.thread_id).is_some_and(|c| {
                            c.engine.provider_instance_id.as_str() == instance.instance_id
                        })
                })
            {
                probe.auth.action = Some(AcpRegistryUrlAuthAction {
                    elicitation_id: link.request_id.to_string(),
                    url: link.url.clone(),
                    message: link.message.clone(),
                    created_at: None,
                    expires_at: None,
                });
            }
            out.push(ServerProviderEntry {
                instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
                driver: instance.driver.clone(),
                display_name: instance.display_name.clone(),
                enabled: instance.enabled,
                acp_agent_id: instance.acp_agent_id.clone(),
                setup: Some(self.setup_of(instance, factory.as_ref())),
                capabilities: factory.capabilities(),
                probe,
                auth_flow: state.auth.get(&instance.instance_id).cloned(),
                install: state.installs.get(&instance.driver).cloned(),
                usage: latest_usage_in(state, &instance.instance_id).map(Into::into),
                // Names only: values (paths, secrets) never go on the frame.
                // `readMiniMaxCodeQuota` is exposed iff enabled (`"true"`), so the UI toggle
                // matches host polling behavior 1:1 even if `"false"` was stored.
                config: {
                    let mut names: std::collections::BTreeSet<String> = instance
                        .config
                        .iter()
                        .filter(|(k, v)| {
                            k.as_str() != settings::READ_MINIMAX_CODE_QUOTA
                                || v.trim().eq_ignore_ascii_case("true")
                        })
                        .map(|(k, _)| k.clone())
                        .collect();
                    names.extend(instance.secret_config.iter().cloned());
                    names.into_iter().collect()
                },
                environment: instance
                    .environment
                    .iter()
                    .filter(|name| !is_secret_config_storage_key(name))
                    .cloned()
                    .collect(),
                code_mode: Some(settings::code_mode_of(&instance.config)),
                code_mode_note: {
                    let mode = settings::code_mode_of(&instance.config);
                    if mode == goat2_contracts::ProviderCodeMode::Auto {
                        if matches!(
                            instance.driver.as_str(),
                            "codex" | "opencode" | "opencode2" | "pi"
                        ) {
                            Some("Native Code Mode active".to_owned())
                        } else {
                            host.inner
                                .sandbox_probe
                                .gate_reason()
                                .map(|reason| format!("Auto (currently Off: {reason})"))
                        }
                    } else {
                        None
                    }
                },
            });
        }
        out
    }

    /// Listed: a valid id and a driver this build has.
    pub(super) fn listed(&self, instance: &ProviderInstance) -> bool {
        valid_instance_id(&instance.instance_id) && self.factory_of(instance).is_some()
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

    /// The instance as a driver runs it. A non-default instance gets its private home,
    /// created (mode 0700) before it is handed over; the default instance (id = driver kind)
    /// uses the driver's shared home. A home is never deleted here: credentials stay until the
    /// person signs out. Err when the home cannot be prepared (the message names no path):
    /// the caller reports it and never falls back to the shared home.
    pub(super) fn target_of(&self, instance: &ProviderInstance) -> Result<ProviderTarget, String> {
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
        let home = if instance.instance_id == instance.driver {
            None
        } else {
            // A person-chosen private home (v1 shadowHomePath), else the host-owned one.
            let (home, prepared) = match path_of(settings::SHADOW_HOME_PATH) {
                Some(home) => {
                    let prepared = settings::prepare_custom_home(&home);
                    (home, prepared)
                }
                None => {
                    let home = self.homes.join(&instance.instance_id);
                    let prepared = prepare_home(&self.homes, &home);
                    (home, prepared)
                }
            };
            if let Err(err) = prepared {
                // No path in the log: home paths stay out of tracing.
                tracing::warn!(instance = %instance.instance_id, error = %err, "provider home not prepared");
                return Err("Could not prepare this provider's private home folder.".into());
            }
            Some(home)
        };
        // Only the variables the instance names: a value left over from a save that failed
        // halfway is never used. Secret config entries (`__config__:<key>`) are explicitly
        // excluded from child-process environment variables.
        let (mut env, server_password): (BTreeMap<String, String>, Option<String>) = {
            let state = self.state.lock().expect("providers");
            let values = state.secrets.get(&instance.instance_id);
            let env = instance
                .environment
                .iter()
                .filter(|name| !is_secret_config_storage_key(name))
                .filter_map(|name| Some((name.clone(), values?.get(name)?.clone())))
                .collect();
            let server_password = if instance.driver == "opencode"
                && instance
                    .secret_config
                    .iter()
                    .any(|key| key == settings::SERVER_PASSWORD)
            {
                values
                    .and_then(|map| map.get(&secret_config_storage_key(settings::SERVER_PASSWORD)))
                    .cloned()
            } else {
                None
            };
            (env, server_password)
        };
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
        let server_url = if instance.driver == "opencode" {
            instance.config.get(settings::SERVER_URL).cloned()
        } else {
            None
        };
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
}
