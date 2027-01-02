//! The published providers list: building each instance's entry from its probe, live catalog,
//! workspace inventories and usage, and pushing it to subscribers.

use super::account_start::AccountRefusal;
use super::*;

impl Providers {
    /// The latest published list (`None` before the first probes finished), copied.
    pub fn current(&self) -> ProviderList {
        #[cfg(any(test, feature = "test-support"))]
        self.list_copies
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.list.borrow().clone()
    }

    /// Reads the latest published list in place. [Self::publish] writes the list while it holds the
    /// providers state, so `read` must not call back into these providers: it would wait for that
    /// state while the publish waits for `read`.
    pub fn with_current<R>(&self, read: impl FnOnce(Option<&[ServerProviderEntry]>) -> R) -> R {
        read(self.list.borrow().as_deref())
    }

    /// Refuses a start that no person asks for while macOS would ask one about the program. Looks at the program itself: a host that
    /// has just started has no row yet, and a row can be a minute old.
    pub async fn check_not_held(&self, instance_id: &str) -> Result<(), AccountRefusal> {
        use goat2_engine_api::macos_asks::MACOS_ASKS;
        // Without a factory or a home the start fails by itself, and says why.
        let Ok((factory, target, _)) = self.factory_for_start(instance_id) else {
            return Ok(());
        };
        // A volume that does not answer holds up this start alone, as it would without the look. Off the worker as a whole, because
        // the search for the program reads files, too.
        let now = tokio::runtime::Handle::current();
        let look = tokio::task::spawn_blocking(move || {
            now.block_on(refresh::held_program(&*factory, &target))
        });
        let Ok(Ok(Some(_))) = tokio::time::timeout(Duration::from_secs(5), look).await else {
            return Ok(());
        };
        Err(AccountRefusal {
            reason: "provider_unavailable",
            message: format!("{instance_id} was not started. {MACOS_ASKS}"),
            retry_at: None,
            retryable: false,
        })
    }

    /// How often the list was copied since the last call.
    #[cfg(any(test, feature = "test-support"))]
    pub fn take_list_copies(&self) -> usize {
        self.list_copies
            .swap(0, std::sync::atomic::Ordering::SeqCst)
    }

    /// Rebuild the list and push it when it changed. Built and sent under the state lock, so
    /// an older list never replaces a newer one. Nothing is published before the first list
    /// has a row for every listed instance.
    pub fn publish(&self, host: &dyn ProvidersHost) {
        {
            let state = self.state.lock().expect("providers");
            self.publish_locked(host, &state);
        }
        self.save_account_health();
    }

    /// [Providers::publish] with the state the caller already holds.
    #[doc(hidden)]
    pub fn publish_locked(&self, host: &dyn ProvidersHost, state: &State) {
        self.save_session_catalogs_soon(host, state);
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

    /// Records the catalog a live session reported for its host-resolved cwd (see
    /// docs/part2/provider-wire.md): dropped when the settings epoch moved or an older process
    /// or another session of the same thread wrote last.
    #[allow(clippy::too_many_arguments)] // reason: each argument is one field of a live session's catalog report
    pub fn record_live_catalog(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        cwd: &str,
        epoch: u64,
        producer: UsageProducer,
        session_id: String,
        mut commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
        mut skills: Vec<goat2_contracts::ServerProviderSkill>,
    ) {
        // Reads the disk, so not under the lock.
        let (driver, harness, outside) = {
            let state = self.state.lock().expect("providers");
            (
                account_select::driver_of(&state, instance_id),
                registry_agents::harness_driver_of(&state, instance_id),
                live_skills::names_outside(state.probes.get(instance_id)),
            )
        };
        live_skills::drop_distrusted(&mut skills, driver.as_deref(), cwd);
        live_skills::drop_distrusted_commands(&mut commands, harness.as_deref(), cwd, &outside);
        let mut state = self.state.lock().expect("providers");
        if state
            .workspace_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
            != epoch
            || !state
                .instances
                .iter()
                .any(|instance| instance.instance_id == instance_id && self.listed(instance))
        {
            return;
        }
        if cwd.is_empty() {
            return;
        }
        let key = (instance_id.to_owned(), cwd.to_owned());
        if state.live_catalogs.get(&key).is_some_and(|previous| {
            previous.producer.thread == producer.thread
                && (previous.producer.process_generation > producer.process_generation
                    || (previous.producer.process_generation == producer.process_generation
                        && previous.session_id != session_id))
        }) {
            return;
        }
        // The same session reporting the same catalog again (ACP agents resend their commands with every update) only
        // moved the snapshot's stamp, and that republished the whole providers list to every client. It still counts
        // as use: the workspace moves to the newest end, so it is not the next one evicted.
        let now = chrono::Utc::now();
        if state.live_catalogs.get(&key).is_some_and(|previous| {
            repeats_recent_report(previous, &producer, &session_id, &commands, &skills, now)
        }) && state
            .workspaces
            .get_mut(instance_id)
            .is_some_and(|inventories| touch_workspace(inventories, cwd))
        {
            return;
        }
        let checked_at = goat2_engine_api::now_rfc3339();
        state
            .session_catalogs
            .record(instance_id, cwd, &checked_at, &commands, &skills);
        state.live_catalogs.insert(
            key,
            LiveCatalog {
                producer,
                session_id,
                checked_at: checked_at.clone(),
                commands: commands.clone(),
                skills: skills.clone(),
            },
        );
        // A cwd no workspace probe has scanned yet gets the host's machine-wide lists.
        let machine_lists = state
            .host_lists
            .get(instance_id)
            .cloned()
            .unwrap_or_default();
        let inventories = state.workspaces.entry(instance_id.to_owned()).or_default();
        if let Some(index) = inventories.iter().position(|item| item.snapshot.cwd == cwd) {
            let mut item = inventories.remove(index);
            item.snapshot.checked_at = checked_at.clone();
            live_skills::take_report(&mut item, &skills);
            inventories.push(item);
        } else {
            let skills_inherited = live_skills::says_nothing(&skills);
            inventories.push(WorkspaceInventory {
                snapshot: goat2_contracts::ServerProviderWorkspaceSnapshot {
                    cwd: cwd.to_owned(),
                    checked_at,
                    slash_commands: commands,
                    skills,
                    slash_commands_pending: None,
                },
                commands_inherited: false,
                skills_inherited,
                skills_from_session: true,
                host_lists: machine_lists,
            });
        }
        let evicted = if inventories.len() > 16 {
            Some(inventories.remove(0).snapshot.cwd)
        } else {
            None
        };
        if let Some(evicted) = evicted {
            state
                .live_catalogs
                .remove(&(instance_id.to_owned(), evicted));
        }
        self.publish_locked(host, &state);
    }

    /// Rows of listed instances that have a probe result; one still waiting for its first probe
    /// is left out (no placeholder row).
    pub(super) fn entries(
        &self,
        host: &dyn ProvidersHost,
        state: &State,
        links: &[crate::SigninLink],
    ) -> Vec<ServerProviderEntry> {
        let mut out = Vec::new();
        let settings = self.listing_settings();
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
            let mut probe = sanitize_probe(probe.clone());
            // Hydrate last-known models for settled non-live rows (unauthenticated, disabled,
            // not-installed, or cold-start) without touching transient CHECKING / CHECK_TIMED_OUT
            // markers, and never another account's models (see hydrate_cached_models). A live row
            // (enabled, installed, ready and signed in) that reports no models keeps that answer:
            // its catalog really is empty now.
            let live = instance.enabled
                && probe.installed
                && probe.status == ServerProviderState::Ready
                && matches!(
                    capability_manifest::derive_login_state(&probe, &instance.driver),
                    goat2_contracts::ProviderLoginState::SignedIn
                        | goat2_contracts::ProviderLoginState::ApiKey
                );
            if probe.models.is_empty()
                && !live
                && !refresh::holds_no_result(&probe)
                && let Some(cached) = state.catalog_cache.get(&instance.instance_id)
                && !cached.models.is_empty()
            {
                hydrate_cached_models(&mut probe, cached);
            } else if !probe.models.is_empty() && probe.catalog_freshness.is_none() {
                probe.catalog_freshness = Some(if probe.status == ServerProviderState::Ready {
                    goat2_contracts::CatalogFreshness::Live
                } else {
                    goat2_contracts::CatalogFreshness::CuratedFallback
                });
            }
            let machine_lists = state.host_lists.get(&instance.instance_id);
            let machine_lists = machine_lists.cloned().unwrap_or_default();
            let own_commands = probe.slash_commands.take();
            probe.slash_commands =
                with_file_commands(own_commands.clone(), &machine_lists.commands);
            let own_skills = probe.skills.take();
            probe.skills = row_skills(&instance.driver, machine_lists.skills, own_skills.clone());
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
            probe.auth.source =
                capability_manifest::derive_auth_source(&instance.driver, &probe.auth);
            probe.auth.login_state = Some(capability_manifest::derive_login_state(
                &probe,
                &instance.driver,
            ));
            let workspace_snapshots =
                state
                    .workspaces
                    .get(&instance.instance_id)
                    .map(|inventories| {
                        inventories
                            .iter()
                            .map(|inventory| {
                                let mut snapshot = inventory.snapshot.clone();
                                if inventory.commands_inherited {
                                    snapshot.slash_commands =
                                        own_commands.clone().unwrap_or_default();
                                }
                                let live = state
                                    .live_catalogs
                                    .get(&(instance.instance_id.clone(), snapshot.cwd.clone()));
                                // A live session catalog is the driver's own list for its cwd;
                                // the host's skills still come first (they win a name).
                                let checked = if inventory.skills_inherited {
                                    own_skills.clone()
                                } else {
                                    Some(std::mem::take(&mut snapshot.skills))
                                };
                                let own = if let Some(live) = live {
                                    snapshot.checked_at = live.checked_at.clone();
                                    snapshot.slash_commands = live.commands.clone();
                                    snapshot.slash_commands_pending = None;
                                    // Many agents list commands only. That says nothing of skills.
                                    if live_skills::says_nothing(&live.skills) {
                                        checked
                                    } else {
                                        Some(live.skills.clone())
                                    }
                                } else {
                                    checked
                                };
                                // What a session or check listed stays, the files' commands follow.
                                snapshot.slash_commands = with_file_commands(
                                    Some(std::mem::take(&mut snapshot.slash_commands)),
                                    &inventory.host_lists.commands,
                                )
                                .unwrap_or_default();
                                snapshot.skills = row_skills(
                                    &instance.driver,
                                    inventory.host_lists.skills.clone(),
                                    own,
                                )
                                .unwrap_or_default();
                                snapshot
                            })
                            .collect()
                    });
            let catalog_digest = {
                use sha2::{Digest, Sha256};
                let mut live: Vec<_> = state
                    .live_catalogs
                    .iter()
                    .filter(|((id, _), _)| id == &instance.instance_id)
                    .map(|((_, cwd), catalog)| {
                        (cwd.as_str(), &catalog.commands[..], &catalog.skills[..])
                    })
                    .collect();
                // A sleeping chat's saved list counts like a live one.
                for saved in state.session_catalogs.confirmed(&instance.instance_id) {
                    if !live.iter().any(|(cwd, ..)| *cwd == saved.cwd()) {
                        let (commands, skills) = saved.lists();
                        live.push((saved.cwd(), commands, skills));
                    }
                }
                live.sort_by(|a, b| a.0.cmp(b.0));
                let inventory = serde_json::to_vec(&(
                    probe.slash_commands.as_deref().unwrap_or_default(),
                    probe.skills.as_deref().unwrap_or_default(),
                    live,
                ))
                .expect("provider inventories serialize");
                Some(format!("{:x}", Sha256::digest(inventory)))
            };
            let plan_mode = plan_mode_support(
                &instance.instance_id,
                factory.as_ref(),
                &probe,
                host.plan_mode_enabled(),
            );
            let capabilities = factory.capabilities();
            let capability_manifest = Some(capability_manifest::build_capability_manifest(
                &instance.driver,
                &capabilities,
                &probe,
                &plan_mode,
            ));
            // When GOAT owns credentials stored in `sign_in_environment` (e.g. Claude setup-token
            // or API key), signing out removes them even if the underlying CLI
            // reports `can_logout: false` for environment-sourced credentials.
            if !instance.sign_in_environment.is_empty()
                && probe.auth.status == ServerProviderAuthStatus::Authenticated
            {
                probe.auth.can_logout = Some(true);
            }
            let account_health = self.listed_health(state, &settings, instance, &probe.auth);
            let usage = wire_usage_in(state, &instance.instance_id, &instance.driver, &probe);
            let install = (state.installs.get(&instance.driver).cloned())
                .or_else(|| self.managed_install_state(instance, &probe));
            out.push(ServerProviderEntry {
                account_health,
                show_interaction_mode_toggle: plan_mode.supported,
                plan_mode,
                workspace_snapshots,
                catalog_digest,
                instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
                driver: instance.driver.clone(),
                display_name: trim_non_empty_opt(instance.display_name.clone()),
                account_name: None,
                enabled: instance.enabled,
                acp_agent_id: trim_non_empty_opt(instance.acp_agent_id.clone()),
                setup: Some(self.setup_of(instance, factory.as_ref())),
                capabilities,
                capability_manifest,
                probe,
                auth_flow: state.auth.get(&instance.instance_id).cloned(),
                install,
                usage,
                // Names only: values (paths, secrets) never go on the frame.
                // `readMiniMaxCodeQuota` is exposed iff enabled (`"true"`), so the UI toggle
                // matches host polling behavior 1:1 even if `"false"` was stored.
                config: {
                    let mut names: std::collections::BTreeSet<String> = instance
                        .config
                        .iter()
                        .filter(|(k, v)| {
                            !matches!(
                                k.as_str(),
                                settings::READ_MINIMAX_CODE_QUOTA
                                    | settings::GROK_LEGACY_SUB
                                    | settings::GROK_PRIVATE_INFERENCE
                                    | settings::GROK_OCX_PASSTHROUGH
                                    | settings::USE_SYSTEM_LOGIN
                                    | settings::ASIDE_SHARE_ACTIVE_THREAD_MCP
                            ) || (!matches!(
                                k.as_str(),
                                settings::USE_SYSTEM_LOGIN
                                    | settings::ASIDE_SHARE_ACTIVE_THREAD_MCP
                            ) && v.trim().eq_ignore_ascii_case("true"))
                        })
                        .map(|(k, _)| k.clone())
                        .collect();
                    names.extend(instance.secret_config.iter().cloned());
                    if instance.driver == crate::engine::acp::ANTIGRAVITY
                        && instance.instance_id == instance.driver
                        && crate::engine::acp::antigravity_uses_system_login(
                            &self.data_dir,
                            &instance.config,
                        )
                    {
                        names.insert(settings::USE_SYSTEM_LOGIN.to_owned());
                    }
                    if settings::shares_active_thread_mcp(&instance.driver, &instance.config) {
                        names.insert(settings::ASIDE_SHARE_ACTIVE_THREAD_MCP.to_owned());
                    }
                    if instance.driver == crate::engine::acp::GROK {
                        let slot_store =
                            goat2_engine_acp::agents::grok_slots::GrokSlotStore::under_data_dir(
                                &self.data_dir,
                            );
                        let dual = slot_store.dual_status(&instance.instance_id);
                        if dual.unified.signed_in {
                            names.insert("grokSlotUnifiedSignedIn".to_owned());
                        }
                        if dual.legacy_sub.signed_in {
                            names.insert("grokSlotLegacySubSignedIn".to_owned());
                        }
                        if goat2_engine_acp::agents::grok_slots::probe_running_ocx(None).is_some() {
                            names.insert("grokOcxDetected".to_owned());
                        }
                    }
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
                        if capability_manifest::supports_native_code_mode(&instance.driver) {
                            Some("Native Code Mode active".to_owned())
                        } else {
                            host.sandbox_gate_reason()
                                .map(|reason| format!("Auto (currently Off: {reason})"))
                        }
                    } else {
                        None
                    }
                },
                auto_compact_window: settings::auto_compact_window_of(
                    &instance.driver,
                    &instance.config,
                ),
                share_active_thread_mcp: settings::shares_active_thread_mcp(
                    &instance.driver,
                    &instance.config,
                ),
            });
        }
        account_name::fill(&mut out, |id| sign_in_check::accepted_auth(state, id));
        out
    }

    /// What people know this account by: the name they gave it, else what its sign-in says it is.
    pub fn shown_name(&self, instance_id: &str) -> Option<String> {
        if let Some(name) = self
            .instance(instance_id)
            .and_then(|i| trim_non_empty_opt(i.display_name))
        {
            return Some(name);
        }
        self.with_current(|rows| {
            rows?
                .iter()
                .find(|row| row.instance_id.as_str() == instance_id)?
                .account_name
                .clone()
        })
    }

    /// Latest probed CLI/engine version for `instance_id` (metadata-only telemetry).
    pub fn probe_version(&self, instance_id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("providers")
            .probes
            .get(instance_id)
            .and_then(|p| p.version.clone())
    }
}

/// Moves the inventory for `cwd` to the newest end (eviction drops the oldest first); false when there is none.
fn touch_workspace(inventories: &mut Vec<WorkspaceInventory>, cwd: &str) -> bool {
    let Some(index) = inventories.iter().position(|item| item.snapshot.cwd == cwd) else {
        return false;
    };
    let item = inventories.remove(index);
    inventories.push(item);
    true
}

/// How long an unchanged live catalog report keeps the stamp its workspace snapshot already has. Clients count a
/// snapshot current for five minutes (PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS), so one restamp a minute keeps it current.
const LIVE_CATALOG_RESTAMP_SECS: i64 = 60;

/// True when this report repeats the one recorded for the cwd less than [LIVE_CATALOG_RESTAMP_SECS] ago: the same
/// session of the same process, the same commands and skills.
fn repeats_recent_report(
    previous: &LiveCatalog,
    producer: &UsageProducer,
    session_id: &str,
    commands: &[goat2_contracts::ServerProviderSlashCommand],
    skills: &[goat2_contracts::ServerProviderSkill],
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    previous.producer == *producer
        && previous.session_id == session_id
        && previous.commands == commands
        && previous.skills == skills
        && chrono::DateTime::parse_from_rfc3339(&previous.checked_at).is_ok_and(|at| {
            let age = now.signed_duration_since(at);
            age >= chrono::Duration::zero()
                && age < chrono::Duration::seconds(LIVE_CATALOG_RESTAMP_SECS)
        })
}

/// A row whose account is known only gets the cache written for that same account: after an
/// account switch the old account's models are not shown as the new one's. A row with no account
/// (signed out, disabled, cold start) keeps the last-known list, which is what the cache is for.
fn hydrate_cached_models(
    probe: &mut ProviderProbeResult,
    cached: &catalog_cache::CachedProviderCatalog,
) {
    if let Some(current_account) = catalog_cache::account_digest(probe)
        && cached.account_digest.as_deref() != Some(current_account.as_str())
    {
        return;
    }
    probe.models = cached.models.clone();
    probe.catalog_freshness = Some(goat2_contracts::CatalogFreshness::Cached);
    probe.catalog_fetched_at = Some(cached.fetched_at.clone());
}

#[cfg(test)]
mod cache_account_tests {
    use super::*;
    use goat2_contracts::ServerProviderModel;

    #[test]
    fn cache_hydration_requires_same_known_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = catalog_cache::ProviderCatalogCache::open(dir.path());
        let mut account_a = status_only(ServerProviderState::Ready, "");
        account_a.auth.email = Some("a@example.com".into());
        account_a.models.push(ServerProviderModel {
            slug: "model".into(),
            name: "model".into(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: None,
            is_legacy: None,
            supports_text_generation: None,
            capabilities: None,
        });
        cache
            .record_probe("instance", &account_a, 1)
            .unwrap()
            .write()
            .unwrap();
        let reloaded = catalog_cache::ProviderCatalogCache::open(dir.path());
        let cached = reloaded.get("instance").unwrap();
        let mut same = account_a.clone();
        same.models.clear();
        hydrate_cached_models(&mut same, cached);
        assert_eq!(same.models.len(), 1);
        let mut other = account_a.clone();
        other.models.clear();
        other.auth.email = Some("b@example.com".into());
        hydrate_cached_models(&mut other, cached);
        assert!(
            other.models.is_empty(),
            "different account must not hydrate cached models"
        );
        let mut signed_out = account_a.clone();
        signed_out.models.clear();
        signed_out.auth.email = None;
        hydrate_cached_models(&mut signed_out, cached);
        assert_eq!(
            signed_out.models.len(),
            1,
            "a signed-out row keeps the last-known models"
        );
    }
}

#[cfg(test)]
mod live_catalog_restamp_tests {
    use super::*;

    fn command(name: &str) -> goat2_contracts::ServerProviderSlashCommand {
        serde_json::from_value(serde_json::json!({ "name": name })).expect("command")
    }

    fn report(at: &str, commands: Vec<goat2_contracts::ServerProviderSlashCommand>) -> LiveCatalog {
        LiveCatalog {
            producer: UsageProducer::new("thread".into(), 1),
            session_id: "session".into(),
            checked_at: at.into(),
            commands,
            skills: vec![],
        }
    }

    fn inventory(cwd: &str) -> WorkspaceInventory {
        WorkspaceInventory {
            snapshot: goat2_contracts::ServerProviderWorkspaceSnapshot {
                cwd: cwd.into(),
                checked_at: "2026-12-18T00:00:00Z".into(),
                slash_commands: vec![],
                skills: vec![],
                slash_commands_pending: None,
            },
            commands_inherited: false,
            skills_inherited: false,
            skills_from_session: false,
            host_lists: Default::default(),
        }
    }

    #[test]
    fn a_repeated_report_still_moves_its_workspace_to_the_newest_end() {
        let mut inventories = vec![inventory("/a"), inventory("/b"), inventory("/c")];
        assert!(touch_workspace(&mut inventories, "/a"));
        let order: Vec<_> = inventories
            .iter()
            .map(|item| item.snapshot.cwd.as_str())
            .collect();
        assert_eq!(order, ["/b", "/c", "/a"]);
        assert!(!touch_workspace(&mut inventories, "/missing"));
    }

    #[test]
    fn only_a_recent_identical_report_of_the_same_session_keeps_its_stamp() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-18T00:01:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let producer = UsageProducer::new("thread".into(), 1);
        let recent = report("2026-12-18T00:00:30Z", vec![command("review")]);
        assert!(repeats_recent_report(
            &recent,
            &producer,
            "session",
            &[command("review")],
            &[],
            now
        ));
        // A changed list, another session or process, or a stamp a minute old is recorded and published.
        assert!(!repeats_recent_report(
            &recent,
            &producer,
            "session",
            &[command("other")],
            &[],
            now
        ));
        assert!(!repeats_recent_report(
            &recent,
            &producer,
            "session-2",
            &[command("review")],
            &[],
            now
        ));
        let restarted = UsageProducer::new("thread".into(), 2);
        assert!(!repeats_recent_report(
            &recent,
            &restarted,
            "session",
            &[command("review")],
            &[],
            now
        ));
        let old = report("2026-12-18T00:00:00Z", vec![command("review")]);
        assert!(!repeats_recent_report(
            &old,
            &producer,
            "session",
            &[command("review")],
            &[],
            now
        ));
        let future = report("2026-12-18T00:02:00Z", vec![command("review")]);
        assert!(!repeats_recent_report(
            &future,
            &producer,
            "session",
            &[command("review")],
            &[],
            now
        ));
    }
}
