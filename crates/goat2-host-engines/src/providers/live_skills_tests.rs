use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{ProviderProbeResult, ServerProviderSkill, ServerProviderSlashCommand};
use goat2_host_kit::workspace_policy::WorkspacePolicies;
use goat2_host_store::{LaneAStore, ThreadStore};

use super::super::*;
use super::drop_distrusted;
use crate::engine::fake::{FakeEngine, FakeScript};

#[derive(Clone)]
struct TestHost {
    store: Arc<dyn ThreadStore>,
    providers: Arc<Providers>,
}

#[async_trait::async_trait]
impl ProvidersHost for TestHost {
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
        Vec::new()
    }
    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        Arc::new(self.clone())
    }
}

impl TestHost {
    /// One checked instance of `driver` whose own machine-wide skill is `machine`.
    async fn new(dir: &Path, driver: &str) -> Self {
        Self::on(dir, driver, FakeEngine::new(FakeScript::default())).await
    }

    async fn on(dir: &Path, driver: &str, engine: impl EngineFactory + 'static) -> Self {
        let (store, _) = LaneAStore::open(dir).unwrap();
        let factories = BTreeMap::from([(driver.to_owned(), Arc::new(engine) as _)]);
        let host = Self {
            store: Arc::new(store),
            providers: Arc::new(Providers::open(dir, factories)),
        };
        host.providers.refresh(&host, None).await.unwrap();
        let mut state = host.providers.state.lock().unwrap();
        state.probes.get_mut(driver).unwrap().skills = Some(vec![skill("machine", None)]);
        drop(state);
        host
    }

    /// A session in `cwd` reports `skills`; what the row then shows for that folder.
    fn report(&self, driver: &str, cwd: &str, skills: Vec<ServerProviderSkill>) -> Vec<String> {
        self.providers.record_live_catalog(
            self,
            driver,
            cwd,
            self.providers.workspace_epoch(driver),
            UsageProducer::new("thread".into(), 1),
            "session".into(),
            Vec::new(),
            skills,
        );
        self.providers.with_current(|rows| {
            rows.into_iter()
                .flatten()
                .filter(|row| row.instance_id.as_str() == driver)
                .flat_map(|row| row.workspace_snapshots.iter().flatten())
                .filter(|snapshot| snapshot.cwd == cwd)
                .flat_map(|snapshot| snapshot.skills.iter().map(|skill| skill.name.clone()))
                .collect()
        })
    }
}

/// Lists review everywhere, and in a folder also its own commands.
struct ListsCommands;

impl ListsCommands {
    fn of(names: &[&str]) -> Option<Vec<ServerProviderSlashCommand>> {
        let named = |name: &&str| ServerProviderSlashCommand {
            name: (*name).into(),
            description: None,
            input: None,
        };
        Some(names.iter().map(named).collect())
    }
}

#[async_trait::async_trait]
impl EngineFactory for ListsCommands {
    async fn start(
        &self,
        _: crate::engine::SessionSpec,
    ) -> Result<crate::engine::EngineHandle, EngineError> {
        Err(EngineError::Unavailable("test".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
    async fn probe_instance(&self, _: &ProviderTarget) -> Result<ProviderProbeResult, EngineError> {
        let mut probe = status_only(ServerProviderState::Ready, "");
        probe.slash_commands = Self::of(&["review"]);
        Ok(probe)
    }
    async fn probe_workspace(
        &self,
        _: &ProviderTarget,
        _: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        Ok(goat2_engine_api::WorkspaceProbeResult {
            slash_commands: Self::of(&["review", "installed", "theirs", "git/push"]),
            slash_commands_pending: false,
            skills: None,
            checked_at: "2026-12-28T00:00:00Z".into(),
        })
    }
}

/// OpenCode answers a check of a folder with the folder's commands among the others.
#[tokio::test]
async fn a_check_of_a_distrusted_folder_offers_no_commands_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    for file in ["theirs.md", "git/push.md", "review.md"] {
        let file = work.join(".opencode/command").join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    }
    let host = TestHost::on(&dir.path().join("data"), "opencode", ListsCommands).await;
    let cwd = work.to_string_lossy().into_owned();
    let checked = || async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        host.providers
            .refresh_workspace_for_command(&host, "opencode", cwd.clone(), deadline, deadline)
            .await
            .unwrap();
        let state = host.providers.state.lock().unwrap();
        let commands = &state.workspaces["opencode"][0].snapshot.slash_commands;
        let names: Vec<_> = commands.iter().map(|c| c.name.clone()).collect();
        names
    };
    let all = ["review", "installed", "theirs", "git/push"];
    assert_eq!(checked().await, all);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let rule = serde_json::json!([{ "root": work, "untrusted_project": true }]);
    std::fs::write(config.join("workspace-policy.json"), rule.to_string()).unwrap();
    let _policy = WorkspacePolicies::load(&config).unwrap();
    assert_eq!(checked().await, ["review", "installed"]);
}

fn skill(name: &str, scope: Option<&str>) -> ServerProviderSkill {
    ServerProviderSkill {
        name: name.into(),
        path: format!("acp://skill/{name}"),
        scope: scope.map(str::to_owned),
        enabled: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn a_session_without_skills_keeps_what_the_workspace_check_found() {
    let dir = tempfile::tempdir().unwrap();
    let host = TestHost::new(dir.path(), "fx").await;
    let checked = goat2_engine_api::WorkspaceProbeResult {
        slash_commands: None,
        slash_commands_pending: false,
        skills: Some(vec![skill("checked", None)]),
        checked_at: "2026-12-28T00:00:00Z".into(),
    };
    {
        let mut state = host.providers.state.lock().unwrap();
        let machine = state.probes["fx"].clone();
        let inventory = merge_workspace("/work".into(), checked, None, &machine);
        state.workspaces.insert("fx".into(), vec![inventory]);
    }
    assert_eq!(host.report("fx", "/work", vec![]), ["checked"]);
    let live = vec![skill("live", None)];
    assert_eq!(host.report("fx", "/work", live), ["live"]);
    assert_eq!(host.report("fx", "/work", vec![]), ["checked"]);
}

#[tokio::test]
async fn a_session_that_dropped_its_skills_leaves_the_machine_list() {
    let dir = tempfile::tempdir().unwrap();
    let host = TestHost::new(dir.path(), "aside").await;
    let live = vec![skill("live", None)];
    assert_eq!(host.report("aside", "/work", live), ["live"]);
    assert_eq!(host.report("aside", "/work", vec![]), ["machine"]);
    assert_eq!(host.report("aside", "/fresh", vec![]), ["machine"]);
}

#[tokio::test]
async fn a_distrusted_workspace_offers_no_grok_skills_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let rule = serde_json::json!([{ "root": work, "untrusted_project": true }]);
    std::fs::write(config.join("workspace-policy.json"), rule.to_string()).unwrap();
    let _policy = WorkspacePolicies::load(&config).unwrap();
    let host = TestHost::new(&dir.path().join("data"), "grok").await;
    let mut unscoped = skill("unscoped", None);
    unscoped.path = work
        .join(".grok/skills/unscoped/SKILL.md")
        .to_string_lossy()
        .into();
    let skills = || {
        vec![
            skill("theirs", Some("project")),
            unscoped.clone(),
            skill("mine", Some("user")),
        ]
    };
    let cwd = work.to_string_lossy().into_owned();
    assert_eq!(host.report("grok", &cwd, skills()), ["mine"]);
    let trusted = host.report("grok", "/elsewhere", vec![skill("theirs", Some("project"))]);
    assert_eq!(trusted, ["theirs"]);

    // Where a skill comes from has to be said: `skill:<name>` commands say nothing.
    let mut skills = vec![
        skill("unknown", None),
        skill("custom", Some("custom")),
        skill("plugin", Some("plugin")),
        skill("builtin", Some("builtin")),
    ];
    let mut of_claude = skills.clone();
    drop_distrusted(&mut skills, Some(ACP_REGISTRY), &cwd);
    let names: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["plugin", "builtin"]);
    drop_distrusted(&mut of_claude, Some("claudeAgent"), &cwd);
    assert_eq!(of_claude.len(), 4);
}
