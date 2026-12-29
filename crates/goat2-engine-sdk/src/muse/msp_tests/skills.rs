//! Muse's skills: the CLI's list in the probes, and the session's own list after it changed.

use std::path::Path;

use goat2_contracts::{ServerProviderSkill, ServerProviderState, SkillSource};
use goat2_engine_api::WorkspaceTrust;

use super::*;

fn row(id: &str, scope: &str, activation: &str) -> Value {
    json!({ "id": id, "name": id, "scope": scope, "activation": activation,
        "description": format!("about {id}"), "path": format!("/skills/{id}/SKILL.md"), "context_cost": 12 })
}

fn listing() -> Value {
    json!({ "models": { "providerId": "meta", "models": [{ "providerId": "meta", "modelId": "muse-a" }] },
        "skills": { "diagnostics": [], "skills": [
            row("plan", "built-in", "on"), row("mine", "user", "off"), row("asked", "user", "userInvocableOnly"),
            row("ours", "project", "on"), row("acme:ship", "plugin", "on"),
            { "scope": "user" }, 7, row("plan", "user", "on"),
        ] } })
}

fn trust(answer: bool) -> WorkspaceTrust {
    WorkspaceTrust::new(move |_: &Path| answer)
}

fn names(skills: &[ServerProviderSkill]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

fn command_names(commands: Option<&[goat2_contracts::ServerProviderSlashCommand]>) -> Vec<&str> {
    let commands = commands.into_iter().flatten();
    commands.map(|command| command.name.as_str()).collect()
}

/// The arguments of every `muse skills` run, and the folder it ran in.
fn runs(fixture: &Fixture) -> Vec<(Vec<String>, PathBuf)> {
    let runs = fixture.frames("cli/skills").into_iter();
    runs.map(|run| {
        let args = serde_json::from_value(run["args"].clone()).unwrap();
        (args, PathBuf::from(run["cwd"].as_str().unwrap()))
    })
    .collect()
}

#[tokio::test]
async fn the_probe_lists_skills_and_commands_and_no_projects_skill() {
    let fixture = Fixture::new(listing());
    let factory = MuseFactory::new().with_workspace_trust(trust(true));
    let probe = factory.probe_instance(&fixture.target()).await.unwrap();
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(
        command_names(probe.slash_commands.as_deref()),
        ["compact", "goal"]
    );
    let skills = probe.skills.expect("the probe lists skills");
    assert_eq!(names(&skills), ["plan", "mine", "asked", "acme:ship"]);
    assert!(skills.iter().all(|skill| {
        skill.harness_id.as_deref() == Some("muse") && skill.source == Some(SkillSource::Agents)
    }));
    assert_eq!(skills[0].path, "/skills/plan/SKILL.md");
    assert_eq!(skills[0].description.as_deref(), Some("about plan"));
    assert!(skills[0].enabled && !skills[1].enabled && skills[2].enabled);
    assert_eq!(skills[2].user_invocation_only, Some(true));
    assert_eq!(skills[3].plugin_name.as_deref(), Some("acme"));
    let runs = runs(&fixture);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, ["skills", "list", "--source", "all", "--json"]);
}

#[tokio::test]
async fn a_muse_that_cannot_list_its_skills_is_still_ready() {
    for broken in [
        json!({ "skillsFailure": true }),
        json!({ "skills": "not a list" }),
        json!({ "skillsDelayMs": 60_000 }),
    ] {
        let mut scenario = listing();
        scenario
            .as_object_mut()
            .unwrap()
            .extend(broken.as_object().unwrap().clone());
        let fixture = Fixture::new(scenario);
        let (factory, target) = (MuseFactory::new(), fixture.target());
        let probe = factory.probe_instance(&target);
        let probe = tokio::time::timeout(Duration::from_secs(30), probe)
            .await
            .expect("the probe is bounded")
            .unwrap();
        assert_eq!(probe.status, ServerProviderState::Ready, "{broken}");
        assert_eq!(probe.skills, None, "{broken}");
        assert_eq!(
            command_names(probe.slash_commands.as_deref()),
            ["compact", "goal"]
        );
    }
}

#[tokio::test]
async fn a_folders_skills_follow_the_hosts_trust_in_it() {
    for (policy, trusted) in [
        (Some(trust(true)), true),
        (Some(trust(false)), false),
        (None, false),
    ] {
        let mut fixture = Fixture::new(listing());
        // The person's own launch arguments cannot widen it either.
        fixture.args = vec!["--trust-workspace".into()];
        let folder = std::fs::canonicalize(&fixture.root).unwrap();
        let factory = match policy {
            Some(policy) => MuseFactory::new().with_workspace_trust(policy),
            None => MuseFactory::new(),
        };
        let answer = factory
            .probe_workspace(&fixture.target(), folder.to_str().unwrap())
            .await
            .unwrap();
        // The machine's commands stay.
        assert!(answer.slash_commands.is_none() && !answer.slash_commands_pending);
        let skills = answer.skills.unwrap();
        assert_eq!(names(&skills).contains(&"ours"), trusted);
        assert!(names(&skills).contains(&"mine"));
        let [(args, cwd)] = runs(&fixture).try_into().unwrap();
        assert_eq!(args.iter().any(|arg| arg == "--trust-workspace"), trusted);
        // Not in the host's own folder or the temporary one either: both can be in an untrusted project.
        let neutral = if cfg!(windows) {
            PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        } else {
            PathBuf::from("/")
        };
        assert_eq!(cwd, if trusted { folder } else { neutral });
    }
}

#[tokio::test]
async fn a_folder_whose_skills_cannot_be_read_reports_nothing_about_them() {
    let fixture = Fixture::new(json!({ "skillsFailure": true }));
    let factory = MuseFactory::new().with_workspace_trust(trust(true));
    let folder = fixture.root.to_str().unwrap();
    let answer = factory.probe_workspace(&fixture.target(), folder).await;
    assert_eq!(answer.unwrap().skills, None);
}

fn changed(method: &str, session: &str) -> Value {
    json!({ "method": method, "params": { "sessionId": session } })
}

fn session_rows() -> Value {
    json!({ "skills": [
        { "selector": "fix", "displayName": "Fix it", "description": SECRET, "source": "user" },
        { "selector": "ours", "displayName": "ours", "description": "", "source": "project" },
        { "selector": "acme:ship", "displayName": "Ship", "description": "ships", "source": "plugin", "pluginId": "acme" },
        { "displayName": "no selector" },
    ] })
}

fn catalog(event: &EngineEvent) -> bool {
    matches!(event, EngineEvent::ProviderCatalog { .. })
}

#[tokio::test]
async fn a_changed_skill_or_plugin_reports_the_sessions_whole_catalog() {
    for (method, policy, expected) in [
        (
            "skill/changed",
            Some(trust(true)),
            vec!["fix", "ours", "acme:ship"],
        ),
        (
            "plugin/changed",
            Some(trust(false)),
            vec!["fix", "acme:ship"],
        ),
        ("skill/changed", None, vec!["fix", "acme:ship"]),
    ] {
        let fixture = Fixture::new(json!({
            "results": { "skill/list": session_rows() },
            "after": { "turn/start": [[changed(method, "other"), changed(method, "$sessionId"), completed()]] },
        }));
        let factory = match policy {
            Some(policy) => MuseFactory::new().with_workspace_trust(policy),
            None => MuseFactory::new(),
        };
        let mut spec = fixture.spec(RuntimeMode::FullAccess);
        spec.provider_catalog_epoch = 7;
        let mut handle = factory.start(spec).await.unwrap();
        start_turn(&handle, "hello", RuntimeMode::FullAccess).await;
        let events = until(&mut handle, catalog).await;
        let Some(EngineEvent::ProviderCatalog {
            instance_id,
            session_id,
            config_epoch,
            slash_commands,
            skills,
        }) = events.last()
        else {
            unreachable!()
        };
        assert_eq!(instance_id.as_str(), "muse");
        assert_eq!(*session_id, handle.engine_ref.id);
        assert_eq!(*config_epoch, 7);
        assert_eq!(command_names(Some(slash_commands)), ["compact", "goal"]);
        assert_eq!(names(skills), expected, "{method}");
        assert_eq!(skills[0].display_name.as_deref(), Some("Fix it"));
        assert!(skills.iter().all(|skill| {
            skill.harness_id.as_deref() == Some("muse") && skill.source == Some(SkillSource::Agents)
        }));
        let shown = format!("{skills:?}");
        assert!(!shown.contains(SECRET), "{shown}");
        let plugin = skills.last().unwrap().plugin_name.as_deref();
        assert_eq!(plugin, Some("acme"));
        assert_eq!(
            fixture.frames("skill/list"),
            [json!({ "sessionId": handle.engine_ref.id })]
        );
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_burst_of_changes_is_read_a_few_times_and_ends_with_the_newest_list() {
    let list = |name: &str| json!({ "skills": [{ "selector": name, "source": "user" }] });
    let burst = vec![changed("skill/changed", "$sessionId"); 40];
    let fixture = Fixture::new(json!({
        "results": { "skill/list": [list("old"), list("new")] },
        "delayMs": { "skill/list": 300 },
        "after": { "turn/start": [burst] },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "hello", RuntimeMode::FullAccess).await;
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ProviderCatalog { skills, .. } if names(skills) == ["new"])
    })
    .await;
    assert_eq!(fixture.frames("skill/list").len(), 2);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_muse_without_a_skill_list_keeps_its_session() {
    let fixture = Fixture::new(json!({
        "errors": { "skill/list": "methodNotFound" },
        "after": { "turn/start": [[changed("skill/changed", "$sessionId")], [completed()]] },
        "results": {},
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let turn = start_turn(&handle, "hello", RuntimeMode::FullAccess).await;
    let deadline = std::time::Instant::now() + WAIT;
    while fixture.frames("skill/list").is_empty() {
        assert!(std::time::Instant::now() < deadline, "never asked");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.session.interrupt(&turn).await.unwrap();
    let events = until(&mut handle, finished).await;
    assert!(!events.iter().any(catalog));
    assert!(!handle.session.is_exited());
    handle.session.shutdown().await;
}
#[tokio::test]
async fn project_skills_need_trust_in_every_folder_of_the_thread() {
    let fixture = Fixture::new(json!({
        "results": { "skill/list": session_rows() },
        "after": { "turn/start": [[changed("skill/changed", "$sessionId")]] },
    }));
    let first = fixture.root.clone();
    let only_first = WorkspaceTrust::new(move |path: &Path| path == first);
    let mut spec = fixture.spec(RuntimeMode::FullAccess);
    spec.engine.additional_workspace_roots = Some(vec!["/somewhere/else".into()]);
    let factory = MuseFactory::new().with_workspace_trust(only_first);
    let mut handle = factory.start(spec).await.unwrap();
    start_turn(&handle, "hello", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, catalog).await;
    let Some(EngineEvent::ProviderCatalog { skills, .. }) = events.last() else {
        unreachable!()
    };
    assert_eq!(names(skills), ["fix", "acme:ship"]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_probe_shows_no_secret_and_no_private_home() {
    let home = "/data/provider-homes/muse-2";
    let mut scenario = listing();
    scenario["skills"]["skills"] = json!([
        { "id": "a", "name": "a", "scope": "user", "description": format!("uses {SECRET} in {home}"),
          "path": format!("{home}/muse/skills/a/SKILL.md") },
        { "id": "b", "name": "calls Bearer abcdefghijklmnop0123456789", "scope": "user",
          "description": "sends Authorization: Bearer abcdefghijklmnop0123456789" },
        { "id": SECRET, "scope": "user" },
    ]);
    let fixture = Fixture::new(scenario);
    let mut target = fixture.target();
    let env = &mut target.launch.as_mut().unwrap().env;
    env.insert("XDG_CONFIG_HOME".into(), home.into());
    let probe = MuseFactory::new().probe_instance(&target).await.unwrap();
    let skills = probe.skills.unwrap();
    assert_eq!(names(&skills), ["a", "b"]);
    assert_eq!(skills[0].path, "muse:skill:a");
    let shown = format!("{skills:?}");
    assert!(!shown.contains("abcdefghijklmnop"), "{shown}");
    assert!(!shown.contains(SECRET) && !shown.contains(home), "{shown}");
}
