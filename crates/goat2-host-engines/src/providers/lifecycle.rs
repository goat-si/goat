//! Provider CLI lifecycle beyond install: update (v1 `server.updateProvider`), removal of a CLI this
//! host installed itself (v1 `provider.install.remove`), finishing a browser sign-in with the address the
//! browser came back to (v1 `provider.auth.complete`), and every setup command as one entry
//! ([Providers::run_setup_command]) for the host's command dispatch.
//!
//! Removal follows GOAT 1 (`providerInstallation.ts` `remove` at 916b5ccc1b): only an install GOAT itself
//! made, never a program a person chose (`binaryPath`). GOAT 2 installs with each vendor's installer, so
//! "made by GOAT" is recorded when an npm install this host ran succeeds: the npm prefix the CLI landed
//! in, per driver ([MANAGED_FILE]). A removal runs `npm uninstall -g` in that prefix, and only while the
//! CLI the check finds is still in it. A vendor-script install (Claude Code, Cursor, OpenCode) has no
//! uninstaller to run and is never removed here.

use super::auth::{auth_running, bounded, clean_auth, install_running};
use super::*;
use goat2_contracts::{ClientFrame, CommandValue, ProviderInstallSource};

/// Beside the instances file: driver -> npm prefix of a CLI this host installed with its recipe.
pub(super) const MANAGED_FILE: &str = "provider-managed-installs.json";
/// GOAT 1 `providerMaintenanceRunner.ts:420`.
const NO_UPDATE: &str = "This provider does not support one-click updates.";

/// A setup command's refusal: `Passing` is given before the command did anything (the sign-in
/// commands' `not_available`, see host-core `provider_refusal_passing`).
#[derive(Debug)]
pub enum SetupRefusal {
    Plain(ProviderRefusal),
    Passing(ProviderRefusal),
}

pub(super) fn load_managed(path: &Path) -> BTreeMap<String, PathBuf> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

impl Providers {
    /// The npm prefix of `driver`'s CLI when this host installed it and the check (`probe`) still finds
    /// it there.
    fn managed_prefix(&self, driver: &str, probe: &ProviderProbeResult) -> Option<PathBuf> {
        let recipe = install_recipes::recipe_for(driver)?;
        let found = install_recipes::repair_prefix(recipe, probe.binary_path.as_deref())?;
        let recorded = self
            .managed
            .lock()
            .expect("managed installs")
            .get(driver)
            .cloned()?;
        (recorded == found).then_some(found)
    }

    /// The idle install state of an instance whose CLI this host installed (for the providers list,
    /// so Remove is offered after a restart too).
    pub(super) fn managed_install_state(
        &self,
        instance: &ProviderInstance,
        probe: &ProviderProbeResult,
    ) -> Option<ProviderInstallState> {
        if instance.config.contains_key(settings::BINARY_PATH) {
            return None;
        }
        self.managed_prefix(&instance.driver, probe)?;
        Some(ProviderInstallState {
            driver: instance.driver.clone(),
            operation_id: None,
            phase: ProviderInstallPhase::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            version: None,
            installed_version: probe.version.clone(),
            executable_path: Some(probe.binary_path.clone()),
            source: Some(Some(ProviderInstallSource::Managed)),
            can_remove: true,
            message: None,
        })
    }

    /// Record (or drop) the npm prefix of a CLI an install of this host put there.
    pub(super) fn note_install(&self, driver: &str, state: &ProviderInstallState) {
        if state.phase != ProviderInstallPhase::Succeeded {
            return;
        }
        let prefix = (state.source == Some(Some(ProviderInstallSource::Managed)))
            .then(|| {
                let recipe = install_recipes::recipe_for(driver)?;
                install_recipes::repair_prefix(
                    recipe,
                    state.executable_path.clone().flatten().as_deref(),
                )
            })
            .flatten();
        let mut managed = self.managed.lock().expect("managed installs");
        let changed = match prefix {
            Some(prefix) => managed.insert(driver.to_owned(), prefix.clone()) != Some(prefix),
            None => managed.remove(driver).is_some(),
        };
        if changed && settings::save_private(&self.managed_path, &*managed).is_err() {
            tracing::warn!(%driver, "the provider install record could not be saved");
        }
    }

    /// `update_provider`: the vendor installer of an installed CLI, which always takes the latest
    /// release (install_recipes.rs), with the install's states and progress.
    pub async fn update_provider(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let Some(recipe) = self.install_recipe(&instance, factory.as_ref()) else {
            return Err(ProviderRefusal::NotAvailable(NO_UPDATE.into()));
        };
        let installed = (self.state.lock().expect("providers").probes)
            .get(instance_id)
            .is_some_and(|p| p.installed);
        if !installed {
            return Err(ProviderRefusal::Invalid(format!(
                "{} is not installed on this machine. Install it first.",
                recipe.display_name
            )));
        }
        self.install_start(host, instance_id).await
    }

    /// `provider_install_remove`: `npm uninstall -g` of a CLI this host installed (see the module doc).
    pub async fn install_remove(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let Some((recipe, script)) = self
            .install_recipe(&instance, factory.as_ref())
            .and_then(|r| Some((r, install_recipes::remove_script(r)?)))
        else {
            return Err(ProviderRefusal::NotAvailable(
                "GOAT cannot remove this provider's CLI. Remove it the way it was installed."
                    .into(),
            ));
        };
        let name = recipe.display_name;
        if instance.config.contains_key(settings::BINARY_PATH) {
            return Err(ProviderRefusal::Invalid(format!(
                "{name} runs a program set in its details here. GOAT does not remove a program you chose."
            )));
        }
        let (running, probe) = {
            let state = self.state.lock().expect("providers");
            let running =
                (state.installs.get(&instance.driver)).is_some_and(|s| install_running(&s.phase));
            (running, state.probes.get(instance_id).cloned())
        };
        if running {
            return Err(ProviderRefusal::Invalid(format!(
                "{name} is being installed. Remove it when that ends."
            )));
        }
        let Some(prefix) = probe.and_then(|p| self.managed_prefix(&instance.driver, &p)) else {
            return Err(ProviderRefusal::Invalid(format!(
                "GOAT did not install this {name} CLI, so it does not remove it. Remove it the way it was installed."
            )));
        };
        self.recipe_installs
            .remove_npm(
                recipe,
                Path::new("/bin/sh"),
                &["-c".into(), script],
                &prefix,
                install_recipes::REMOVE_TIMEOUT,
            )
            .await
            .map_err(ProviderRefusal::Internal)?;
        {
            let mut managed = self.managed.lock().expect("managed installs");
            if managed.remove(&instance.driver).is_some()
                && settings::save_private(&self.managed_path, &*managed).is_err()
            {
                tracing::warn!(driver = %instance.driver, "the provider install record could not be saved");
            }
        }
        let state = ProviderInstallState {
            driver: instance.driver.clone(),
            operation_id: None,
            phase: ProviderInstallPhase::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            version: None,
            installed_version: None,
            executable_path: None,
            source: None,
            can_remove: false,
            message: Some(format!("Removed {name} from this machine.")),
        };
        self.record_install(host, &instance.driver, state.clone())?;
        // Every instance of the driver is checked again (GOAT 1 refreshes them all), in a task.
        let probing = host.clone_host();
        let task = tokio::spawn(async move {
            let _ = probing.providers().refresh(&*probing, None).await;
        });
        host.track(&task);
        Ok(state)
    }

    /// `provider_auth_complete`: the address the browser came back to, for the instance's running
    /// flow (the same checks as [Self::auth_respond]). It carries the sign-in code: passed straight to
    /// the driver and dropped, never logged or stored.
    pub async fn auth_complete(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let current = (self.state.lock().expect("providers").auth)
            .get(instance_id)
            .cloned();
        if !current
            .as_ref()
            .is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        {
            return Err(ProviderRefusal::NotFound(format!(
                "No running sign-in flow {flow_id} for provider instance {instance_id}."
            )));
        }
        if callback_url.trim().is_empty() || callback_url.encode_utf16().count() > 16_384 {
            return Err(ProviderRefusal::Invalid(
                "Paste the whole address the browser shows after you sign in.".into(),
            ));
        }
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_complete(&target, flow_id, callback_url)).await?,
        );
        if state.flow_id.as_deref() != Some(flow_id) {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another sign-in flow".into(),
            ));
        }
        let stored = self.record_auth_if(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        })?;
        if stored && state.phase == ProviderAuthPhase::Succeeded {
            self.reprobe_after_sign_in(host, instance_id);
        }
        Ok(state)
    }

    /// Run a provider setup command (sign-in start, answer, pasted address, cancel; install, cancel,
    /// update, removal). None for any other frame; sign-out stays with the host, which first stops the
    /// instance's sessions.
    pub async fn run_setup_command(
        &self,
        host: &dyn ProvidersHost,
        frame: ClientFrame,
    ) -> Option<Result<CommandValue, SetupRefusal>> {
        let auth = |r: Result<ProviderAuthState, ProviderRefusal>| {
            r.map(|s| CommandValue {
                auth_state: Some(s),
                ..Default::default()
            })
            .map_err(SetupRefusal::Passing)
        };
        let install = |r: Result<ProviderInstallState, ProviderRefusal>| {
            r.map(|s| CommandValue {
                install_state: Some(s),
                ..Default::default()
            })
            .map_err(SetupRefusal::Plain)
        };
        Some(match frame {
            ClientFrame::ProviderAuthStart {
                instance_id,
                method_id,
                ..
            } => auth(self.auth_start(host, instance_id.as_str(), method_id).await),
            ClientFrame::ProviderAuthCancel {
                instance_id,
                flow_id,
                ..
            } => auth(self.auth_cancel(host, instance_id.as_str(), &flow_id).await),
            ClientFrame::ProviderAuthRespond {
                instance_id,
                flow_id,
                interaction_id,
                response,
                ..
            } => auth(
                self.auth_respond(
                    host,
                    instance_id.as_str(),
                    &flow_id,
                    &interaction_id,
                    response,
                )
                .await,
            ),
            ClientFrame::ProviderAuthComplete {
                instance_id,
                flow_id,
                callback_url,
                ..
            } => auth(
                self.auth_complete(host, instance_id.as_str(), &flow_id, callback_url.as_str())
                    .await,
            ),
            ClientFrame::ProviderInstallStart { instance_id, .. } => {
                install(self.install_start(host, instance_id.as_str()).await)
            }
            ClientFrame::ProviderInstallCancel {
                instance_id,
                operation_id,
                ..
            } => install(
                self.install_cancel(host, instance_id.as_str(), &operation_id)
                    .await,
            ),
            ClientFrame::UpdateProvider { instance_id, .. } => {
                install(self.update_provider(host, instance_id.as_str()).await)
            }
            ClientFrame::ProviderInstallRemove { instance_id, .. } => {
                install(self.install_remove(host, instance_id.as_str()).await)
            }
            _ => return None,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn npm_global_install(prefix: &Path, package: &str, binary: &str) -> PathBuf {
        let pkg = prefix.join("lib/node_modules").join(package);
        std::fs::create_dir_all(pkg.join("bin")).unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(pkg.join("package.json"), "{}").unwrap();
        std::fs::write(pkg.join("bin/cli.js"), "").unwrap();
        let link = prefix.join("bin").join(binary);
        std::os::unix::fs::symlink(pkg.join("bin/cli.js"), &link).unwrap();
        link
    }

    fn succeeded(exe: Option<&Path>, managed: bool) -> ProviderInstallState {
        ProviderInstallState {
            driver: "codex".into(),
            operation_id: Some("op-1".into()),
            phase: ProviderInstallPhase::Succeeded,
            downloaded_bytes: 0,
            total_bytes: None,
            version: None,
            installed_version: None,
            executable_path: Some(exe.map(|p| p.display().to_string())),
            source: managed.then_some(Some(ProviderInstallSource::Managed)),
            can_remove: managed,
            message: None,
        }
    }

    fn probe_at(binary: Option<&Path>) -> ProviderProbeResult {
        let mut probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
            "installed": true, "version": "0.169.0", "status": "ready",
            "auth": { "status": "authenticated" }, "models": [], "checkedAt": "2026-12-09T00:00:00Z"
        }))
        .unwrap();
        probe.binary_path = binary.map(|p| p.display().to_string());
        probe
    }

    fn codex() -> ProviderInstance {
        ProviderInstance {
            instance_id: "codex".into(),
            driver: "codex".into(),
            enabled: true,
            ..ProviderInstance::default()
        }
    }

    /// GOAT 1 removes only an install it made: here, the npm prefix an install of this host put the
    /// CLI in, kept across restarts, and only while the check still finds the CLI there and no
    /// program of the person's choosing is set.
    #[test]
    fn only_a_cli_this_host_installed_is_offered_for_removal() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let prefix = dir.path().join("npm-global");
        let exe = npm_global_install(&prefix, "@openai/codex", "codex");
        let other = npm_global_install(&dir.path().join("elsewhere"), "@openai/codex", "codex");

        let providers = Providers::open(&data, BTreeMap::new());
        // Not installed by this host: nothing to remove.
        assert!(
            providers
                .managed_install_state(&codex(), &probe_at(Some(&exe)))
                .is_none()
        );
        // An install that is not proven npm's (no managed source) records nothing either.
        providers.note_install("codex", &succeeded(Some(&exe), false));
        assert!(
            providers
                .managed_install_state(&codex(), &probe_at(Some(&exe)))
                .is_none()
        );

        providers.note_install("codex", &succeeded(Some(&exe), true));
        let offered = providers
            .managed_install_state(&codex(), &probe_at(Some(&exe)))
            .expect("offered for removal");
        assert!(offered.can_remove);
        assert_eq!(offered.source, Some(Some(ProviderInstallSource::Managed)));
        assert_eq!(offered.phase, ProviderInstallPhase::Idle);
        // The check found another copy, or none: not this host's install.
        assert!(
            providers
                .managed_install_state(&codex(), &probe_at(Some(&other)))
                .is_none()
        );
        assert!(
            providers
                .managed_install_state(&codex(), &probe_at(None))
                .is_none()
        );
        // A program the person chose is never offered.
        let mut chosen = codex();
        chosen
            .config
            .insert(settings::BINARY_PATH.into(), exe.display().to_string());
        assert!(
            providers
                .managed_install_state(&chosen, &probe_at(Some(&exe)))
                .is_none()
        );

        // The record outlives the host; a later install that is not npm's drops it.
        drop(providers);
        let reopened = Providers::open(&data, BTreeMap::new());
        assert!(
            reopened
                .managed_install_state(&codex(), &probe_at(Some(&exe)))
                .is_some()
        );
        reopened.note_install("codex", &succeeded(None, false));
        assert!(
            reopened
                .managed_install_state(&codex(), &probe_at(Some(&exe)))
                .is_none()
        );
        assert_eq!(load_managed(&data.join(MANAGED_FILE)), BTreeMap::new());
    }
}
