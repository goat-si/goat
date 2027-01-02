//! What the host reads from files for the provider rows: the skills a thread can name, and the Markdown
//! commands its harness runs. Read again without checking any provider when a skill file changed: no
//! provider process has to start to know that.

use std::collections::HashSet;
use std::path::PathBuf;

use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand, SkillSource};
use goat2_engine_api::WorkspaceProbeResult;
use goat2_engine_api::process::env_name_matches;

use super::{PROBE_DEADLINE, ProviderInstance, Providers, ProvidersHost, live_skills, settings};
use crate::engine::{EngineError, EngineFactory, ProviderTarget};
use crate::skills::provider::merge_provider_skills;
use crate::skills::{commands::list_static_commands, moves_home};

/// The host's lists for one instance, in one folder or outside any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostLists {
    pub skills: Vec<ServerProviderSkill>,
    pub commands: Vec<ServerProviderSlashCommand>,
}

impl HostLists {
    pub(super) async fn read(
        host: &dyn ProvidersHost,
        instance: &ProviderInstance,
        cwd: Option<&str>,
    ) -> Self {
        let driver = instance.harness_driver();
        let (skills, commands) = tokio::join!(
            host.host_skills(&driver, cwd),
            file_commands(host, instance, cwd)
        );
        Self { skills, commands }
    }
}

/// Checks one folder: what the driver finds there, without the commands of a project the person does not
/// trust, and the host's lists. None when reading those took too long.
pub(super) async fn check_folder(
    host: &dyn ProvidersHost,
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
    instance: &ProviderInstance,
    cwd: &str,
) -> (
    Result<Result<WorkspaceProbeResult, EngineError>, tokio::time::error::Elapsed>,
    Option<HostLists>,
) {
    let look = async {
        if super::refresh::held_program(factory, target)
            .await
            .is_some()
        {
            return Err(EngineError::Unsupported("probe_workspace".into()));
        }
        factory.probe_workspace(target, cwd).await
    };
    let mut found = tokio::time::timeout(PROBE_DEADLINE, look).await;
    let listing = HostLists::read(host, instance, Some(cwd));
    let lists = tokio::time::timeout(PROBE_DEADLINE, listing).await;
    if lists.is_err() {
        tracing::warn!(instance = %instance.instance_id, "host skills scan of a folder timed out");
    }
    if let Ok(Ok(found)) = &mut found
        && let Some(commands) = &mut found.slash_commands
    {
        let outside = {
            let state = host.providers().state.lock();
            let state = state.unwrap_or_else(|p| p.into_inner());
            live_skills::names_outside(state.probes.get(&instance.instance_id))
        };
        let driver = instance.harness_driver();
        live_skills::drop_distrusted_commands(commands, Some(&driver), cwd, &outside);
    }
    (found, lists.ok())
}

/// The commands of [list_static_commands] that this account's harness reads.
async fn file_commands(
    host: &dyn ProvidersHost,
    instance: &ProviderInstance,
    cwd: Option<&str>,
) -> Vec<ServerProviderSlashCommand> {
    let (driver, cwd) = (instance.harness_driver(), cwd.map(PathBuf::from));
    let (home, shared) = (host.skills_home_dir(), reads_shared_home(instance));
    if home.is_none() && cwd.is_none() {
        return Vec::new();
    }
    let listing = tokio::task::spawn_blocking(move || {
        list_static_commands(&driver, cwd.as_deref(), home.as_deref())
    });
    let listed = listing.await.unwrap_or_else(|error| {
        tracing::warn!(%error, "provider command listing stopped");
        Vec::new()
    });
    let offered = listed.into_iter().filter(|command| {
        // Clients read this name as the driver's own way to compact a chat.
        !command.name.eq_ignore_ascii_case("compact")
            && (shared || command.source == SkillSource::Workspace)
    });
    offered.map(Into::into).collect()
}

/// Whether the account's harness reads the person's own folders. An account beside the default one, or
/// one with another home, has a home of its own, and a command that is not there would not run.
fn reads_shared_home(instance: &ProviderInstance) -> bool {
    let moved = |name: &String| {
        moves_home(name)
            || ["HOME", "USERPROFILE"]
                .iter()
                .any(|h| env_name_matches(name, h))
    };
    instance.instance_id == instance.driver
        && !instance.config.contains_key(settings::HOME_PATH)
        && !instance.environment.iter().any(moved)
}

/// A driver's or session's own commands, then the files' under names it does not have.
pub(super) fn with_file_commands(
    own: Option<Vec<ServerProviderSlashCommand>>,
    files: &[ServerProviderSlashCommand],
) -> Option<Vec<ServerProviderSlashCommand>> {
    if files.is_empty() {
        return own;
    }
    let mut all = own.unwrap_or_default();
    let mut taken: HashSet<String> = all.iter().map(|c| c.name.to_lowercase()).collect();
    let added = files.iter().filter(|c| taken.insert(c.name.to_lowercase()));
    all.extend(added.cloned());
    Some(all)
}

/// Drivers whose engine runs a `$name` from its own list natively (Claude, v1
/// ClaudeSkillDispatch.ts:23-35 over the provider's skills; Codex, its `skills/list`; Aside, its
/// advertised `$skill` commands), so their own skills win a name on the row; for every other driver
/// the host's skills win.
const NATIVE_SKILL_DRIVERS: &[&str] = &["claudeAgent", "codex", "aside"];

/// A row's (or workspace snapshot's) skills: the host's and the driver's own, with the side that
/// owns a name on this driver's send path first.
pub(super) fn row_skills(
    driver: &str,
    host: Vec<ServerProviderSkill>,
    own: Option<Vec<ServerProviderSkill>>,
) -> Option<Vec<ServerProviderSkill>> {
    match own {
        Some(own) if NATIVE_SKILL_DRIVERS.contains(&driver) => {
            merge_provider_skills(own, Some(host))
        }
        own => merge_provider_skills(host, own),
    }
}

impl Providers {
    /// Lists the host's skills and commands again for every row that has them, the machine's and
    /// those of each folder a client looked at, and publishes the rows when one changed.
    pub async fn reload_host_skills(&self, host: &dyn ProvidersHost) {
        let _one = self.host_skills_reload.lock().await;
        // (instance, its settings' epoch, folder); no folder for the machine's own list.
        let wanted: Vec<(ProviderInstance, u64, Option<String>)> = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .instances
                .iter()
                .filter(|i| state.host_lists.contains_key(&i.instance_id))
                .flat_map(|i| {
                    let folders = state.workspaces.get(&i.instance_id).into_iter().flatten();
                    let epoch = state.workspace_epochs.get(&i.instance_id).copied();
                    std::iter::once(None)
                        .chain(folders.map(|w| Some(w.snapshot.cwd.clone())))
                        .map(move |cwd| (i.clone(), epoch.unwrap_or(0), cwd))
                })
                .collect()
        };
        for (instance, epoch, cwd) in wanted {
            let id = &instance.instance_id;
            let listing = HostLists::read(host, &instance, cwd.as_deref());
            let Ok(lists) = tokio::time::timeout(PROBE_DEADLINE, listing).await else {
                tracing::warn!(instance = %id, "host skills scan timed out after a skill changed");
                continue;
            };
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            // Read under earlier settings: the check after the change reads it again.
            if state.workspace_epochs.get(id).copied().unwrap_or(0) != epoch {
                continue;
            }
            // Only what is still listed: the instance or folder may have gone meanwhile.
            let held = match &cwd {
                None => state.host_lists.get_mut(id),
                Some(cwd) => state
                    .workspaces
                    .get_mut(id)
                    .and_then(|all| all.iter_mut().find(|w| w.snapshot.cwd == *cwd))
                    .map(|w| &mut w.host_lists),
            };
            if let Some(held) = held
                && *held != lists
            {
                *held = lists;
                self.publish_locked(host, &state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use goat2_host_store::{LaneAStore, ThreadStore};

    use super::*;
    use crate::engine::fake::{FakeEngine, FakeScript};

    #[derive(Clone)]
    struct SkillHost {
        store: Arc<dyn ThreadStore>,
        providers: Arc<Providers>,
        description: Arc<Mutex<String>>,
        /// Holds the next listing after it is read, when set: told when it began, then let go.
        hold: Arc<Mutex<Option<Hold>>>,
    }

    type Hold = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

    #[async_trait::async_trait]
    impl ProvidersHost for SkillHost {
        fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
        fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
            false
        }
        fn signin_links(&self) -> Vec<crate::SigninLink> {
            Vec::new()
        }
        fn store(&self) -> &Arc<dyn ThreadStore> {
            &self.store
        }
        fn providers(&self) -> &Providers {
            &self.providers
        }
        fn sandbox_gate_reason(&self) -> Option<String> {
            None
        }
        fn plan_mode_enabled(&self) -> bool {
            false
        }
        async fn host_skills(&self, _driver: &str, _cwd: Option<&str>) -> Vec<ServerProviderSkill> {
            let description = self.description.lock().unwrap().clone();
            let hold = self.hold.lock().unwrap().take();
            if let Some((began, go)) = hold {
                began.notify_one();
                go.notified().await;
            }
            vec![ServerProviderSkill {
                name: "deploy".into(),
                description: Some(description),
                path: "/skills/deploy".into(),
                scope: None,
                enabled: true,
                display_name: None,
                short_description: None,
                user_invocation_only: None,
                user_invocable: None,
                ..Default::default()
            }]
        }
        fn clone_host(&self) -> Arc<dyn ProvidersHost> {
            Arc::new(self.clone())
        }
    }

    fn shown(host: &SkillHost) -> Vec<String> {
        host.providers.with_current(|rows| {
            rows.into_iter()
                .flatten()
                .filter_map(|row| row.probe.skills.as_ref())
                .flatten()
                .filter(|skill| skill.name == "deploy")
                .filter_map(|skill| skill.description.clone())
                .collect()
        })
    }

    #[test]
    fn only_an_account_without_a_home_of_its_own_reads_the_persons_commands() {
        let account = |id: &str, path: Option<&str>, variable: Option<&str>| ProviderInstance {
            instance_id: id.into(),
            driver: "pi".into(),
            config: (path.into_iter())
                .map(|path| (settings::HOME_PATH.to_owned(), path.to_owned()))
                .collect(),
            environment: variable.into_iter().map(str::to_owned).collect(),
            ..Default::default()
        };
        assert!(reads_shared_home(&account("pi", None, None)));
        assert!(reads_shared_home(&account("pi", None, Some("API_KEY"))));
        assert!(!reads_shared_home(&account("pi-work", None, None)));
        assert!(!reads_shared_home(&account("pi", Some("/other"), None)));
        for variable in ["HOME", "PI_CODING_AGENT_DIR", "XDG_CONFIG_HOME"] {
            let moved = account("pi", None, Some(variable));
            assert!(!reads_shared_home(&moved), "{variable}");
        }
    }

    #[tokio::test]
    async fn an_edited_skill_reaches_the_rows_without_a_provider_check() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let factories = BTreeMap::from([("codex".to_owned(), Arc::new(fake.clone()) as _)]);
        let host = SkillHost {
            store: Arc::new(store),
            providers: Arc::new(Providers::open(dir.path(), factories)),
            description: Arc::new(Mutex::new("old".into())),
            hold: Arc::default(),
        };
        host.providers.refresh(&host, None).await.unwrap();
        assert_eq!(shown(&host), ["old"]);
        let probes = fake.probes();
        assert!(probes > 0);

        *host.description.lock().unwrap() = "edited".into();
        assert_eq!(shown(&host), ["old"]);
        host.providers.reload_host_skills(&host).await;
        assert_eq!(shown(&host), ["edited"]);
        assert_eq!(fake.probes(), probes, "no provider was started");

        // Nothing changed: nothing is sent.
        let mut list = host.providers.list.subscribe();
        list.mark_unchanged();
        host.providers.reload_host_skills(&host).await;
        assert!(!list.has_changed().unwrap());

        // The settings change while a listing runs: what it read is not shown any more.
        let (began, go) = Hold::default();
        *host.description.lock().unwrap() = "of the old settings".into();
        *host.hold.lock().unwrap() = Some((began.clone(), go.clone()));
        let reloading = host.clone();
        let reload =
            tokio::spawn(async move { reloading.providers.reload_host_skills(&reloading).await });
        began.notified().await;
        super::super::refresh::invalidate_row(&mut host.providers.state.lock().unwrap(), "codex");
        go.notify_one();
        reload.await.unwrap();
        host.providers.publish(&host);
        assert_eq!(shown(&host), ["edited"]);
    }
}
