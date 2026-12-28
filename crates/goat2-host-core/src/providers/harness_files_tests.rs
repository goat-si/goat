//! What people keep in files for one harness, through a whole host: the Markdown commands of a row,
//! and the folder an ACP registry agent's skill comes from.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ProviderConfigPatch, ServerProviderEntry, ServerProviderSlashCommand,
    ServerProviderState,
};

use super::*;
use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};

struct Machine {
    dir: tempfile::TempDir,
    host: Host,
    engine: FakeEngine,
}

/// Every registry agent runs on the one fake engine.
struct Agents(FakeEngine);

impl RegistryAgents for Agents {
    fn factory(&self, _: &str) -> Arc<dyn crate::engine::EngineFactory> {
        Arc::new(self.0.clone())
    }
    fn valid_agent_id(&self, _: &str) -> bool {
        true
    }
    fn url_auth_action(&self, _: &str) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        None
    }
    fn setup(&self, _: &str, _: &str) -> goat2_contracts::ProviderSetup {
        goat2_contracts::ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }
    fn clear_setup(&self, _: &str, _: &str) {}
}

fn command(name: &str) -> ServerProviderSlashCommand {
    ServerProviderSlashCommand {
        name: name.into(),
        description: Some("the driver's".into()),
        input: None,
    }
}

fn write(root: &Path, rel: &str, text: &str) {
    let file = root.join(rel);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

impl Machine {
    /// A host over files, whose drivers list /review themselves.
    async fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (rel, text) in files {
            write(dir.path(), rel, text);
        }
        for made in ["data", "home", "ws/.git"] {
            std::fs::create_dir_all(dir.path().join(made)).unwrap();
        }
        let data = dir.path().join("data");
        let mut opts = HostOptions::new(data.clone(), 1, "test".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        opts.grant_wait = Duration::ZERO;
        opts.skills_home_dir = Some(dir.path().join("home"));
        let engine = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let mut probe = status_only(ServerProviderState::Ready, "");
        probe.slash_commands = Some(vec![command("review")]);
        probe.models = vec![
            serde_json::from_value(serde_json::json!({
                "slug": "m", "name": "m", "isCustom": false, "supportsTextGeneration": true
            }))
            .unwrap(),
        ];
        engine.set_probe(Ok(probe));
        let factories = ["claudeAgent", "codex"].map(|driver| {
            let engine: Arc<dyn crate::engine::EngineFactory> = Arc::new(engine.clone());
            (driver.to_owned(), engine)
        });
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let stall = crate::stall::StallRecorder::open(&data).unwrap();
        let host =
            Host::open_with_factories(opts, Arc::new(store), factories.into(), stall).unwrap();
        host.inner
            .providers
            .set_registry(Arc::new(Agents(engine.clone())));
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("provider list");
        Self { dir, host, engine }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn cwd(&self, rel: &str) -> String {
        self.path(rel).to_string_lossy().into_owned()
    }

    async fn add(&self, id: &str, driver: &str, agent: Option<&str>) {
        let instance = ProviderInstance {
            instance_id: id.into(),
            driver: driver.into(),
            acp_agent_id: agent.map(str::to_owned),
            enabled: true,
            ..Default::default()
        };
        let providers = &self.host.inner.providers;
        providers
            .set_instance(&self.host, instance, &ProviderConfigPatch::default(), &[])
            .unwrap();
        providers.refresh(&self.host, Some(id)).await.unwrap();
    }

    async fn check(&self, instance: &str, cwd: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let providers = &self.host.inner.providers;
        providers
            .refresh_workspace_for_command(&self.host, instance, cwd.into(), deadline, deadline)
            .await
            .unwrap();
    }

    fn row(&self, instance: &str) -> ServerProviderEntry {
        let rows = self.host.current_providers().unwrap();
        rows.into_iter()
            .find(|row| row.instance_id.as_str() == instance)
            .unwrap()
    }

    /// The commands offered in a folder, or outside any.
    fn commands(&self, instance: &str, cwd: Option<&str>) -> Vec<String> {
        let row = self.row(instance);
        let commands = match cwd {
            None => row.probe.slash_commands.unwrap_or_default(),
            Some(cwd) => {
                let mut snapshots = row.workspace_snapshots.unwrap().into_iter();
                snapshots.find(|s| s.cwd == cwd).unwrap().slash_commands
            }
        };
        commands.into_iter().map(|c| c.name).collect()
    }

    fn report(&self, instance: &str, cwd: &str, names: &[&str]) {
        let providers = &self.host.inner.providers;
        providers.record_live_catalog(
            &self.host,
            instance,
            cwd,
            providers.workspace_epoch(instance),
            UsageProducer::new("thread".into(), 1),
            "session".into(),
            names.iter().map(|name| command(name)).collect(),
            vec![],
        );
    }
}

const COMMANDS: &[(&str, &str)] = &[
    ("home/.claude/commands/mine.md", "mine"),
    ("home/.claude/commands/compact.md", "mine too"),
    ("home/.codex/prompts/draft.md", "a draft"),
    (
        "ws/.claude/commands/ship.md",
        "---\ndescription: Ship it\nargument-hint: \"[tag]\"\n---\nrun it",
    ),
    ("ws/.claude/commands/git/push.md", "push"),
    (
        "ws/.claude/commands/review.md",
        "---\ndescription: the file's\n---\n",
    ),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_offers_markdown_commands_after_the_ones_its_driver_lists() {
    let m = Machine::new(COMMANDS).await;
    let ws = m.cwd("ws");
    // Clients read "compact" as the driver's own /compact, so a file never claims it.
    assert_eq!(m.commands("claudeAgent", None), ["review", "mine"]);
    m.check("claudeAgent", &ws).await;
    let offered = ["review", "ship", "git:push", "mine"];
    assert_eq!(m.commands("claudeAgent", Some(&ws)), offered);
    let snapshot = &m.row("claudeAgent").workspace_snapshots.unwrap()[0];
    let of = |name: &str| {
        let mut all = snapshot.slash_commands.iter();
        all.find(|c| c.name == name).unwrap()
    };
    assert_eq!(of("review").description.as_deref(), Some("the driver's"));
    assert_eq!(of("ship").description.as_deref(), Some("Ship it"));
    assert_eq!(of("ship").input.as_ref().unwrap().hint, "[tag]");
    // Codex sends /prompts:draft to the model as it is typed.
    m.check("codex", &ws).await;
    assert_eq!(m.commands("codex", None), ["review"]);
    assert_eq!(m.commands("codex", Some(&ws)), ["review"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_keeps_the_commands_it_reported() {
    let m = Machine::new(COMMANDS).await;
    let ws = m.cwd("ws");
    m.check("claudeAgent", &ws).await;
    m.report("claudeAgent", &ws, &["compact", "live", "ship"]);
    let offered = ["compact", "live", "ship", "review", "git:push", "mine"];
    assert_eq!(m.commands("claudeAgent", Some(&ws)), offered);
    let snapshot = &m.row("claudeAgent").workspace_snapshots.unwrap()[0];
    let ship = &snapshot.slash_commands[2];
    assert_eq!(ship.description.as_deref(), Some("the driver's"));
    m.check("claudeAgent", &ws).await;
    assert_eq!(m.commands("claudeAgent", Some(&ws)), offered);

    // A command written later is there with the next listing, and no provider starts for it.
    write(m.dir.path(), "ws/.claude/commands/later.md", "later");
    let probes = m.engine.probes();
    m.host.inner.providers.reload_host_skills(&m.host).await;
    let listed = m.commands("claudeAgent", Some(&ws));
    assert!(listed.contains(&"later".into()), "{listed:?}");
    assert_eq!(listed[..2], ["compact", "live"]);
    assert_eq!(m.engine.probes(), probes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_untrusted_workspace_offers_none_of_its_commands() {
    let m = Machine::new(COMMANDS).await;
    let ws = m.cwd("ws");
    let rule = serde_json::json!([{ "root": ws, "untrusted_project": true }]);
    write(
        m.dir.path(),
        "policy/workspace-policy.json",
        &rule.to_string(),
    );
    let _policy =
        goat2_host_kit::workspace_policy::WorkspacePolicies::load(&m.path("policy")).unwrap();
    m.check("claudeAgent", &ws).await;
    assert_eq!(m.commands("claudeAgent", Some(&ws)), ["review", "mine"]);
    // A session lists the project's commands among its own, without saying which they are.
    let reported = ["compact", "live", "review", "ship", "git:push"];
    m.report("claudeAgent", &ws, &reported);
    let offered = ["compact", "live", "review", "mine"];
    assert_eq!(m.commands("claudeAgent", Some(&ws)), offered);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_with_its_own_home_is_not_offered_the_shared_homes_commands() {
    let m = Machine::new(COMMANDS).await;
    let ws = m.cwd("ws");
    m.add("claude-work", "claudeAgent", None).await;
    assert_eq!(m.commands("claude-work", None), ["review"]);
    m.check("claude-work", &ws).await;
    let offered = ["review", "ship", "git:push"];
    assert_eq!(m.commands("claude-work", Some(&ws)), offered);

    // The default account loses them with the write that gives it another home.
    assert_eq!(m.commands("claudeAgent", None), ["review", "mine"]);
    let instance = ProviderInstance {
        instance_id: "claudeAgent".into(),
        driver: "claudeAgent".into(),
        enabled: true,
        ..Default::default()
    };
    let home = (settings::HOME_PATH.to_owned(), Some(m.cwd("other-home")));
    let patch = ProviderConfigPatch([home].into());
    let providers = &m.host.inner.providers;
    providers
        .set_instance(&m.host, instance, &patch, &[])
        .unwrap();
    assert!(!m.commands("claudeAgent", None).contains(&"mine".into()));
    providers
        .refresh(&m.host, Some("claudeAgent"))
        .await
        .unwrap();
    assert_eq!(m.commands("claudeAgent", None), ["review"]);
}

/// (agent id, harness, its folder in the home)
const AGENTS: &[(&str, &str, &str)] = &[
    ("devin", "devin", ".config/devin/skills"),
    ("github-copilot-cli", "copilot", ".copilot/skills"),
    ("omp", "omp", ".omp/agent/skills"),
    ("kimi", "kimi", ".kimi-code/skills"),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registry_agent_finds_a_skill_in_its_own_folder_first() {
    let mut files = vec![(
        "home/.claude/skills/same/SKILL.md".to_owned(),
        "---\nname: same\n---\nFOUND-IN-claude\n".to_owned(),
    )];
    for (_, harness, home) in AGENTS {
        let text = format!("---\nname: same\n---\nFOUND-IN-{harness}\n");
        files.push((format!("home/{home}/same/SKILL.md"), text));
    }
    let files: Vec<_> = (files.iter())
        .map(|(rel, text)| (rel.as_str(), text.as_str()))
        .collect();
    let m = Machine::new(&files).await;
    let mut wrong = Vec::new();
    for (at, (agent, harness, home)) in AGENTS.iter().enumerate() {
        let id = format!("acpRegistry_{harness}");
        m.add(&id, ACP_REGISTRY, Some(agent)).await;
        m.check(&id, &m.cwd("ws")).await;
        let row = m.row(&id);
        let of_folder = row.workspace_snapshots.unwrap().remove(0).skills;
        for (list, skills) in [("row", row.probe.skills.unwrap()), ("folder", of_folder)] {
            let same = skills.iter().find(|s| s.name == "same").unwrap();
            if same.harness_id.as_deref() != Some(*harness) {
                wrong.push(format!("{agent}: {list} has {}", same.path));
            }
        }

        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "start_thread", "reqId": id, "clientRequestId": id, "kind": "user",
            "modelSelection": { "instanceId": id, "model": "m" },
            "cwd": m.cwd("ws"), "text": "use $same",
        }))
        .unwrap();
        let thread = m.host.command(frame).await.unwrap().thread_id.unwrap();
        let start = Instant::now();
        while m.engine.turn_inputs(&thread).is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{agent}: no turn"
            );
            // discipline-allow: test-fixed-sleep polls for the turn, for at most 20 s
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let prompt = &m.engine.turn_inputs(&thread)[0][0].text;
        let found: Vec<_> = prompt.split("FOUND-IN-").skip(1).collect();
        assert_eq!(found.len(), 1, "{agent}: {prompt}");
        if !found[0].starts_with(harness) {
            wrong.push(format!("{agent}: a turn read the skill of {}", found[0]));
        }

        let dirs = m.engine.start_skills()[at].skill_dirs.clone();
        let place = |dir: PathBuf| dirs.iter().position(|d| *d == dir);
        let own = place(m.path("home").join(home)).expect("the agent's own folder");
        if place(m.path("home/.claude/skills")).is_some_and(|claude| claude < own) {
            wrong.push(format!("{agent}: a session got another folder first"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_of_no_known_harness_keeps_the_shared_order() {
    let m = Machine::new(&[
        (
            "home/.agents/skills/same/SKILL.md",
            "---\nname: same\n---\nshared\n",
        ),
        (
            "home/.config/devin/skills/same/SKILL.md",
            "---\nname: same\n---\ndevin\n",
        ),
    ])
    .await;
    m.add("acpRegistry_goose", ACP_REGISTRY, Some("goose"))
        .await;
    let skills = m.row("acpRegistry_goose").probe.skills.unwrap();
    let same = skills.iter().find(|s| s.name == "same").unwrap();
    assert!(same.path.contains(".agents"), "{}", same.path);
}
