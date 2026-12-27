//! Provider CLI lifecycle beyond install: update (v1 `server.updateProvider`), removal of a CLI this
//! host installed itself (v1 `provider.install.remove`), finishing a browser sign-in with the address the
//! browser came back to (v1 `provider.auth.complete`), and every setup command as one entry
//! ([Providers::run_setup_command]) for the host's command dispatch.
//!
//! Removal follows GOAT 1 (`providerInstallation.ts` `remove` at 916b5ccc1b): only an install GOAT itself
//! made, never a program a person chose (`binaryPath`). GOAT 2 installs with each vendor's installer, so
//! "made by GOAT" is recorded when an npm install this host ran succeeds: the npm prefix the CLI landed
//! in, per driver ([MANAGED_FILE]), and only for a fresh install on a machine that had no copy of the CLI
//! (a repair or update of an existing install never becomes GOAT's). A removal runs `npm uninstall -g` in
//! that prefix, only while the CLI the check finds is still in it and no instance's program (`binaryPath`,
//! GOAT 1's protected paths) points into the package. A vendor-script install (Claude Code, Cursor,
//! OpenCode) has no uninstaller to run and is never removed here. An install and a removal of one
//! driver's CLI are admitted one at a time, and an install is refused while a removal runs.

use super::auth::{
    auth_running, auth_terminal, bounded, clean_auth, install_running,
    recycles_sessions_on_auth_change,
};
use super::*;
use goat2_contracts::{ClientFrame, CommandValue, ProviderInstallSource};

/// Beside the instances file: driver -> npm prefix of a CLI this host installed with its recipe.
pub(super) const MANAGED_FILE: &str = "provider-managed-installs.json";
/// How long a first install waits for the provider's own check when its CLI seems to be here already.
const RECHECK_WITHIN: std::time::Duration = std::time::Duration::from_secs(15);
/// GOAT 1 `providerMaintenanceRunner.ts:420`.
const NO_UPDATE: &str = "This provider does not support one-click updates.";

/// A setup command's refusal: `Passing` is given before the command did anything (the sign-in
/// commands' `not_available`, see host-core `provider_refusal_passing`).
#[derive(Debug)]
pub enum SetupRefusal {
    Plain(ProviderRefusal),
    Passing(ProviderRefusal),
}

/// Drops the driver from [Providers::removing] when its removal ends, however it ends.
struct Removing<'a> {
    set: &'a Mutex<std::collections::HashSet<String>>,
    driver: String,
}

impl Drop for Removing<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.driver);
    }
}

pub(super) fn load_managed(path: &Path) -> BTreeMap<String, PathBuf> {
    let recorded: BTreeMap<String, PathBuf> = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    // Records written before #7237 hold Windows' verbatim spelling of the prefix.
    let plain = |prefix: PathBuf| goat2_engine_api::verbatim::plain_path(&prefix).into_owned();
    recorded
        .into_iter()
        .map(|(driver, prefix)| (driver, plain(prefix)))
        .collect()
}

impl Providers {
    /// The admission gate of `driver`'s installs and removals.
    pub(super) fn lifecycle_gate(&self, driver: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.lifecycle_gates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(driver.to_owned())
                .or_default(),
        )
    }

    /// Whether `driver`'s CLI is being removed.
    pub(super) fn is_removing(&self, driver: &str) -> bool {
        self.removing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(driver)
    }

    /// The npm prefix of `driver`'s CLI when this host installed it and the check (`probe`) still finds
    /// it there.
    fn managed_prefix(&self, driver: &str, probe: &ProviderProbeResult) -> Option<PathBuf> {
        let recipe = install_recipes::recipe_for(driver)?;
        let found = install_recipes::repair_prefix(recipe, probe.binary_path.as_deref())?;
        let recorded = self
            .managed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    /// Record the npm prefix of a CLI a fresh install of this host put there. Any other install (an
    /// update or repair, a vendor installer) leaves the record as it is: an update of GOAT's own CLI
    /// stays GOAT's, and [Self::managed_prefix] still checks the CLI is found in the recorded prefix.
    pub(super) fn note_install(&self, driver: &str, state: &ProviderInstallState) {
        if state.phase != ProviderInstallPhase::Succeeded
            || state.source != Some(Some(ProviderInstallSource::Managed))
        {
            return;
        }
        let Some(prefix) = install_recipes::recipe_for(driver).and_then(|recipe| {
            install_recipes::repair_prefix(
                recipe,
                state.executable_path.clone().flatten().as_deref(),
            )
        }) else {
            return;
        };
        let mut managed = self
            .managed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = managed.insert(driver.to_owned(), prefix.clone()) != Some(prefix);
        if changed && settings::save_private(&self.managed_path, &*managed).is_err() {
            tracing::warn!(%driver, "the provider install record could not be saved");
        }
    }

    /// Before a first install: whether `instance_id`'s CLI is here after all, by its provider's own check made
    /// now. The last check may be from before the person installed it in a terminal. `seems_here`: PATH holds a
    /// program of that name; nothing is checked otherwise. A copy that does not answer with its version still gets
    /// the installer.
    pub(super) async fn is_installed_after_all(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        seems_here: bool,
    ) -> bool {
        if !seems_here {
            return false;
        }
        let until = tokio::time::Instant::now() + RECHECK_WITHIN;
        let options = ProbeOptions::default();
        let checked = self.refresh_for_command(host, Some(instance_id), options, until, until);
        if checked.await.is_err() {
            return false;
        }
        self.last_probe(instance_id)
            .is_some_and(|probe| install_known(&probe) == Some(true) && probe.version.is_some())
    }

    /// What the last check of `instance_id` found.
    pub(super) fn last_probe(&self, instance_id: &str) -> Option<ProviderProbeResult> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .probes
            .get(instance_id)
            .cloned()
    }

    /// The answer for [Self::is_installed_after_all]: done, with nothing installed.
    pub(super) fn already_installed(recipe: &install_recipes::Recipe) -> ProviderInstallState {
        ProviderInstallState {
            driver: recipe.driver.to_owned(),
            operation_id: Some(uuid::Uuid::new_v4().to_string()),
            phase: ProviderInstallPhase::Succeeded,
            downloaded_bytes: 0,
            total_bytes: None,
            version: None,
            installed_version: None,
            executable_path: None,
            source: None,
            can_remove: false,
            message: Some(format!(
                "{} was already installed on this machine.",
                recipe.display_name
            )),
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
        let installed = (self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .probes)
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
        let Some(recipe) = self
            .install_recipe(&instance, factory.as_ref())
            .filter(|r| {
                #[cfg(windows)]
                {
                    install_recipes::windows::windows_recipe_for(r.driver)
                        .and_then(install_recipes::windows::ps1_remove_script)
                        .is_some()
                }
                #[cfg(not(windows))]
                {
                    install_recipes::remove_script(r).is_some()
                }
            })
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
        // Admission under the driver's gate: no install runs, none starts until the removal ends.
        let gate = self.lifecycle_gate(&instance.driver);
        let (prefix, _removing, _held) = {
            let _admission = gate.lock().await;
            if self.is_removing(&instance.driver) {
                return Err(ProviderRefusal::Invalid(format!(
                    "{name} is already being removed."
                )));
            }
            let (running, probe, programs) = {
                let state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let running = (state.installs.get(&instance.driver))
                    .is_some_and(|s| install_running(&s.phase));
                let programs: Vec<String> = (state.instances.iter())
                    .filter_map(|i| i.config.get(settings::BINARY_PATH).cloned())
                    .collect();
                (running, state.probes.get(instance_id).cloned(), programs)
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
            if programs.iter().any(|p| uses_package(p, &prefix, recipe)) {
                return Err(ProviderRefusal::Invalid(format!(
                    "Another provider runs a program from this {name} install (set in its details). GOAT does not remove it."
                )));
            }
            let _open = self.admit_install().await?;
            // Nothing fenced may put another program at the place that becomes free.
            let held = fence_install::hold(name).await?;
            self.removing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(instance.driver.clone());
            let removing = Removing {
                set: &self.removing,
                driver: instance.driver.clone(),
            };
            (prefix, removing, held)
        };
        install_recipes::remove_for_host(&self.recipe_installs, recipe, &prefix)
            .await
            .map_err(ProviderRefusal::Internal)?;
        {
            let mut managed = self
                .managed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        // Every instance of the removed driver is checked again, without forcing unrelated
        // providers (such as Antigravity's bundle) to spawn a catalog reload.
        let probing = host.clone_host();
        let removed_driver = instance.driver.clone();
        let task = tokio::spawn(async move {
            probing
                .providers()
                .refresh_driver_with_options(
                    &*probing,
                    &removed_driver,
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        });
        host.track(&task);
        Ok(state)
    }

    /// `provider_auth_complete`: the address the browser came back to, for the instance's running
    /// flow (the same checks and session admission barrier as [Self::auth_respond], plus
    /// single-completion admission so manual paste and automatic loopback relay cannot race).
    /// It carries the sign-in code: passed straight to the driver and dropped, never logged or
    /// stored.
    pub async fn auth_complete(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        self.refuse_answer_during_check(instance_id, flow_id)?;
        // One credential change of the instance at a time ([Self::auth_gate]).
        let _change = self.auth_gate(instance_id).lock_owned().await;
        let completion_key = (instance_id.to_owned(), flow_id.to_owned());
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = state.auth.get(instance_id);
            let waiting = current.is_some_and(|c| {
                c.flow_id.as_deref() == Some(flow_id) && c.phase == ProviderAuthPhase::Waiting
            });
            if !waiting {
                if current.is_some_and(|c| {
                    c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase)
                }) {
                    return Err(ProviderRefusal::Invalid(
                        "This sign-in flow is already verifying.".into(),
                    ));
                }
                return Err(ProviderRefusal::NotFound(format!(
                    "No running sign-in flow {flow_id} for provider instance {instance_id}."
                )));
            }
            if !state.auth_completing.insert(completion_key.clone()) {
                return Err(ProviderRefusal::Invalid(
                    "A sign-in completion is already in progress for this flow.".into(),
                ));
            }
        }
        struct CompletingGuard<'a> {
            state: &'a Mutex<State>,
            key: (String, String),
        }
        impl Drop for CompletingGuard<'_> {
            fn drop(&mut self) {
                self.state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .auth_completing
                    .remove(&self.key);
            }
        }
        let _completing = CompletingGuard {
            state: &self.state,
            key: completion_key,
        };
        if callback_url.trim().is_empty() || callback_url.encode_utf16().count() > 16_384 {
            return Err(ProviderRefusal::Invalid(
                "Paste the whole address the browser shows after you sign in.".into(),
            ));
        }
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // Mirror `auth_respond` (P1-5): acquire the flow-owned session admission barrier before
        // handing credentials to a driver that recycles sessions on auth change.
        let recycles = recycles_sessions_on_auth_change(&instance.driver);
        let acquired_here = if recycles {
            self.acquire_flow_auth_barrier(host, instance_id, flow_id)
                .await?
        } else {
            false
        };
        let state = match bounded(factory.auth_complete(&target, flow_id, callback_url)).await {
            Ok(state) => clean_auth(instance_id, state),
            Err(err) => {
                if acquired_here {
                    let _ = self
                        .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                        .await;
                }
                return Err(err);
            }
        };
        if state.flow_id.as_deref() != Some(flow_id) {
            if acquired_here {
                let _ = self
                    .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                    .await;
            }
            return Err(ProviderRefusal::Internal(
                "the driver answered for another sign-in flow".into(),
            ));
        }
        let recorded = self.settle_sign_in(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        })?;
        // A check owns the flow's barrier and its re-probe from here.
        if let Some(checking) = recorded.checking {
            return Ok(checking);
        }
        let stored = recorded.stored;
        if recycles && (auth_terminal(&state.phase) || (!stored && acquired_here)) {
            let _ = self
                .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                .await;
        }
        if stored && state.phase == ProviderAuthPhase::Succeeded {
            invalidate_probes(
                &mut self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                instance_id,
            );
            self.reprobe_after_sign_in(host, instance_id);
        }
        Ok(if stored {
            state
        } else {
            self.end_shown(instance_id, state)
        })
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
                auth_state: Some(Box::new(s)),
                ..Default::default()
            })
            .map_err(SetupRefusal::Passing)
        };
        let install = |r: Result<ProviderInstallState, ProviderRefusal>| {
            r.map(|s| CommandValue {
                install_state: Some(Box::new(s)),
                ..Default::default()
            })
            .map_err(SetupRefusal::Plain)
        };
        Some(match frame {
            ClientFrame::ProviderAuthStart {
                instance_id,
                method_id,
                ..
            } => self
                .auth_start(host, instance_id.as_str(), method_id)
                .await
                .map(|(s, created)| CommandValue {
                    auth_state: Some(Box::new(s)),
                    auth_flow_created: Some(created),
                    ..Default::default()
                })
                .map_err(SetupRefusal::Passing),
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

/// Whether program `path` (an instance's `binaryPath`) is part of `recipe`'s npm package in `prefix`: its
/// own path or the file it resolves to is in the package folder, or it is one of the package's links in
/// `prefix/bin`.
fn uses_package(path: &str, prefix: &Path, recipe: &install_recipes::Recipe) -> bool {
    let Some(package) = install_recipes::known_npm_package(recipe) else {
        return false;
    };
    let path = Path::new(path.trim());
    // On Windows npm keeps its packages and links in the prefix itself.
    let (modules, bin) = if cfg!(windows) {
        ("node_modules", "")
    } else {
        ("lib/node_modules", "bin")
    };
    let package_root = prefix.join(modules).join(package);
    let links: Vec<PathBuf> = std::iter::once(recipe.binary)
        .chain(recipe.aliases.iter().copied())
        .map(|name| prefix.join(bin).join(name))
        .collect();
    let link = |p: &Path| {
        links
            .iter()
            .any(|l| l == p || (cfg!(windows) && *l == p.with_extension("")))
    };
    let inside = |p: &Path| p.starts_with(&package_root) || link(p);
    let real = std::fs::canonicalize(path);
    inside(path) || real.is_ok_and(|real| inside(&goat2_engine_api::verbatim::plain_path(&real)))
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

        // The record outlives the host, and a later update that is not a fresh install keeps it.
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
                .is_some()
        );
        assert_eq!(load_managed(&data.join(MANAGED_FILE)).len(), 1);
    }

    /// GOAT 1 protects every configured program (providerInstallation.ts:234-252): one that points into
    /// the package, by its path or the file it resolves to, blocks the removal; others do not.
    #[test]
    fn a_program_any_instance_runs_from_the_package_protects_it() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("npm-global");
        let exe = npm_global_install(&prefix, "@openai/codex", "codex");
        let codex = install_recipes::recipe_for("codex").unwrap();
        let script = prefix.join("lib/node_modules/@openai/codex/bin/cli.js");
        assert!(uses_package(&exe.display().to_string(), &prefix, codex));
        assert!(uses_package(&script.display().to_string(), &prefix, codex));
        let elsewhere = dir.path().join("my-codex");
        std::fs::write(&elsewhere, "").unwrap();
        assert!(!uses_package(
            &elsewhere.display().to_string(),
            &prefix,
            codex
        ));
        // A link elsewhere that resolves into the package counts too.
        let link = dir.path().join("codex-link");
        std::os::unix::fs::symlink(&script, &link).unwrap();
        assert!(uses_package(&link.display().to_string(), &prefix, codex));
    }
}
