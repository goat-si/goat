//! The provider rows list the skills a thread on that provider can name with "$" (phone
//! composer report 2026-12-03): GOAT 2 engines do not list skills themselves, so the host adds
//! the roots its send path resolves "$name" from (GOAT 1 merged GOAT's global skills into every
//! provider row, apps/server/src/skills/GlobalSkillsRegistry.ts mergeGlobalSkills). Each row lists
//! the workspace, GOAT, its own harness, .agents and then the other harnesses' skills, in the
//! order the send path searches them for that provider.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ServerProviderEntry};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

fn write_skill(root: &Path, folder: &str, name: &str, description: &str) {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n# {name}\n"),
    )
    .unwrap();
}

fn names(skills: &[goat2_contracts::ServerProviderSkill]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

async fn row(host: &Host, instance: &str) -> ServerProviderEntry {
    let start = Instant::now();
    loop {
        if let Some(entry) = host.current_providers().and_then(|list| {
            list.into_iter()
                .find(|e| e.instance_id.as_str() == instance)
        }) {
            return entry;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no row for {instance}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Fixture {
    host: Host,
    home: std::path::PathBuf,
    workspace: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let home = dir.path().join("home");
    let workspace = dir.path().join("checkout");
    write_skill(
        &home.join(".codex/skills"),
        "loop",
        "cxc-loop",
        "Codex completion loop",
    );
    write_skill(
        &home.join(".claude/skills"),
        "claude-only",
        "claude-only",
        "Claude helper",
    );
    write_skill(
        &home.join(".agents/skills"),
        "common",
        "common",
        "Shared skill",
    );
    write_skill(
        &data.join("skills"),
        "team-notes",
        "Team notes",
        "GOAT global skill",
    );
    write_skill(
        &workspace.join(".agents/skills"),
        "ws-only",
        "ws-only",
        "Repo skill",
    );
    std::fs::create_dir_all(&data).unwrap();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        skills_home_dir: Some(home.clone()),
        ..HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&data).unwrap();
    let stall = StallRecorder::open(&data).unwrap();
    let factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>> =
        ["codex", "claudeAgent", "opencode"]
            .into_iter()
            .map(|driver| {
                let engine = FakeEngine::new(FakeScript::default());
                (
                    driver.to_owned(),
                    Arc::new(engine) as Arc<dyn EngineFactory>,
                )
            })
            .collect();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let _providers = host.watch_providers();
    Fixture {
        host,
        home,
        workspace,
        _dir: dir,
    }
}

/// The composer's workspace refresh of the codex row for the checkout, and that cwd's snapshot.
async fn workspace_skills(f: &Fixture) -> Vec<goat2_contracts::ServerProviderSkill> {
    let cwd = f.workspace.to_string_lossy().into_owned();
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "refresh_providers",
        "reqId": "r",
        "clientRequestId": format!("ws-skills-{}", NEXT_REQUEST.fetch_add(1, Ordering::SeqCst)),
        "instanceId": "codex",
        "cwd": cwd,
    }))
    .unwrap();
    f.host.command(frame).await.unwrap();
    row(&f.host, "codex")
        .await
        .workspace_snapshots
        .unwrap_or_default()
        .into_iter()
        .find(|snapshot| snapshot.cwd == cwd)
        .expect("a workspace snapshot for the checkout")
        .skills
}

static NEXT_REQUEST: AtomicUsize = AtomicUsize::new(0);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_rows_list_their_own_harness_first_then_shared_and_other_skills() {
    let f = fixture().await;
    let host = &f.host;

    let codex = row(host, "codex").await;
    let codex_skills = codex.probe.skills.clone().unwrap_or_default();
    assert_eq!(
        names(&codex_skills),
        ["goat:team-notes", "cxc-loop", "common", "claude-only"],
        "codex: GOAT, its own harness, .agents, then the other harnesses"
    );
    let loop_skill = &codex_skills[1];
    assert_eq!(loop_skill.scope.as_deref(), Some("codex"));
    assert_eq!(
        loop_skill.description.as_deref(),
        Some("Codex completion loop")
    );
    assert!(loop_skill.enabled && loop_skill.path.ends_with("loop"));

    assert_eq!(codex_skills[3].scope.as_deref(), Some("claude"));

    let claude = row(host, "claudeAgent").await;
    assert_eq!(
        names(&claude.probe.skills.clone().unwrap_or_default()),
        ["goat:team-notes", "claude-only", "common", "cxc-loop"]
    );
    let opencode = row(host, "opencode").await;
    assert_eq!(
        names(&opencode.probe.skills.clone().unwrap_or_default()),
        ["goat:team-notes", "common", "cxc-loop", "claude-only"]
    );

    // The composer's workspace refresh: the fake driver has no workspace discovery of its own,
    // and the snapshot still lists the checkout's skills ahead of the machine ones.
    let skills = workspace_skills(&f).await;
    assert_eq!(
        names(&skills),
        [
            "ws-only",
            "goat:team-notes",
            "cxc-loop",
            "common",
            "claude-only"
        ]
    );
    assert_eq!(skills[0].scope.as_deref(), Some("workspace"));
}

/// A cwd snapshot follows a fresh scan: a skill deleted since the machine probe stays gone
/// (review P2: the machine row's older scan must not come back through the inherited list).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_refresh_drops_a_skill_deleted_since_the_machine_probe() {
    let f = fixture().await;
    let codex = row(&f.host, "codex").await;
    assert!(names(&codex.probe.skills.unwrap_or_default()).contains(&"common"));
    std::fs::remove_dir_all(f.home.join(".agents/skills/common")).unwrap();
    assert_eq!(
        names(&workspace_skills(&f).await),
        ["ws-only", "goat:team-notes", "cxc-loop", "claude-only"]
    );
}
