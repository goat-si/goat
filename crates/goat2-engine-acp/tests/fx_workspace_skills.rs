//! fx `$` skills reach the composer picker through `EngineFactory::probe_workspace` (v1
//! `packages/provider-fx/src/server/skills.ts` `discoverFxSkills`, which v1's fx driver runs per
//! workspace). Without it the host's workspace refresh gets `Unsupported` and fx shows no skills.
use goat2_contracts::{ProviderInstanceId, ServerProviderSkill};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::aside::Aside;
use goat2_engine_acp::agents::fx::Fx;
use goat2_engine_acp::agents::skill_access::WorkspaceTrust;
use goat2_engine_api::{EngineError, EngineFactory, LaunchSpec, ProviderTarget};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

fn target(id: &str, home: Option<&str>) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new(id),
        launch: home.map(|home| LaunchSpec {
            env: BTreeMap::from([("HOME".to_owned(), home.to_owned())]),
            ..LaunchSpec::default()
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn write_skill(dir: &Path, body: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), body).unwrap();
}

#[tokio::test]
async fn fx_workspace_probe_lists_fx_skills_for_the_cwd() {
    let home = tempfile::tempdir().unwrap();
    let home_path = std::fs::canonicalize(home.path()).unwrap();
    let work = home_path.join("code/app");
    write_skill(&home_path.join(".fx/skills/managed"), "plain body");
    write_skill(
        &work.join(".fx/skills/alpha"),
        "---\nname: alpha\ndescription: Alpha skill\n---\n",
    );
    let factory = fx(WorkspaceTrust::new(|_| true));
    let result = factory
        .probe_workspace(
            &target("fx", Some(&home_path.to_string_lossy())),
            &work.to_string_lossy(),
        )
        .await
        .expect("fx answers a workspace probe");
    let skills = result.skills.expect("fx reports its skills");
    let names: Vec<(&str, Option<&str>)> = skills
        .iter()
        .map(|s| (s.name.as_str(), s.scope.as_deref()))
        .collect();
    assert_eq!(
        names,
        [("managed", Some("user")), ("alpha", Some("project"))]
    );
    let alpha: &ServerProviderSkill = &skills[1];
    assert!(alpha.enabled);
    assert_eq!(alpha.description.as_deref(), Some("Alpha skill"));
    assert!(Path::new(&alpha.path).ends_with(".fx/skills/alpha/SKILL.md"));
    assert_eq!(alpha.harness_id.as_deref(), Some("fx"));
    assert_eq!(alpha.source, Some(goat2_contracts::SkillSource::Agents));
    // Slash commands stay the machine's: fx has no cwd-specific commands.
    assert!(result.slash_commands.is_none());
    assert!(!result.slash_commands_pending);
    assert!(!result.checked_at.is_empty());

    // Only the person's own skills where the workspace is not trusted.
    let theirs = work.clone();
    let factory = fx(WorkspaceTrust::new(move |path| !path.starts_with(&theirs)));
    let result = factory
        .probe_workspace(
            &target("fx", Some(&home_path.to_string_lossy())),
            &work.to_string_lossy(),
        )
        .await
        .expect("fx answers a workspace probe");
    let names: Vec<String> = (result.skills.into_iter().flatten())
        .map(|skill| skill.name)
        .collect();
    assert_eq!(names, ["managed"]);
}

fn fx(trust: WorkspaceTrust) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Fx {
        workspace_trust: trust,
        ..Fx::default()
    }))
}

#[tokio::test]
async fn fx_workspace_probe_without_skills_is_an_empty_list() {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("empty");
    std::fs::create_dir_all(&work).unwrap();
    let factory = fx(WorkspaceTrust::new(|_| true));
    let result = factory
        .probe_workspace(
            &target("fx", Some(&home.path().to_string_lossy())),
            &work.to_string_lossy(),
        )
        .await
        .expect("fx answers a workspace probe");
    assert_eq!(result.skills, Some(Vec::new()));
}

/// fx reads skills only under a set HOME: an instance that launches fx with a blank HOME gets
/// no skills, never the host's.
#[tokio::test]
async fn fx_workspace_probe_with_a_blank_instance_home_finds_nothing() {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("code/app");
    write_skill(&work.join(".fx/skills/alpha"), "---\nname: alpha\n---\n");
    let factory = fx(WorkspaceTrust::new(|_| true));
    let result = factory
        .probe_workspace(&target("fx", Some("  ")), &work.to_string_lossy())
        .await
        .expect("fx answers a workspace probe");
    assert_eq!(result.skills, Some(Vec::new()));
}

#[tokio::test]
async fn flavors_without_workspace_discovery_stay_unsupported() {
    let home = tempfile::tempdir().unwrap();
    let factory = AcpEngineFactory::new(Arc::new(Aside::default()));
    let result = factory
        .probe_workspace(
            &target("aside", Some(&home.path().to_string_lossy())),
            &home.path().to_string_lossy(),
        )
        .await;
    assert!(matches!(result, Err(EngineError::Unsupported(_))));
}
