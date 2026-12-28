//! Grok's skills for the `$` picker: the ones `grok inspect` lists for a folder and for the machine.
#![cfg(unix)]

#[path = "support/script.rs"]
mod script;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProviderInstanceId, ServerProviderSkill, SkillSource};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::skill_access::WorkspaceTrust;
use goat2_engine_api::{EngineFactory, LaunchSpec, ProviderTarget};

struct Rig {
    dir: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
    target: ProviderTarget,
}

impl Rig {
    /// A Grok that lists the person's skill, the project skill of the folder it runs in, and a disabled one.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let program = root.join("grok");
        script::write_script(
            &program,
            &format!(
                r#"#!/bin/sh
case "$1" in
  --version) echo "grok 2.1.0"; exit 0 ;;
  models) echo "You are logged in with grok.com."; exit 0 ;;
  inspect) ;;
  *) exit 1 ;;
esac
pwd >> '{}/inspected'
cat <<JSON
{{"skills":[
{{"name":"mine","description":"My skill","source":{{"path":"$HOME/.grok/skills/mine/SKILL.md","type":"user"}}}},
{{"name":"review","source":{{"path":"/p/review/SKILL.md","type":"plugin","pluginName":"tools"}},"collidesWith":"review","invocableAs":"tools:review"}},
{{"name":"off","source":{{"path":"/s/off/SKILL.md","type":"user"}},"disabled":true}},
{{"name":"theirs","source":{{"path":"$PWD/.grok/skills/theirs/SKILL.md","type":"project"}}}}
]}}
JSON
"#,
                root.display()
            ),
        );
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("grok"),
            launch: Some(LaunchSpec {
                binary: Some(program),
                args: Vec::new(),
                env: BTreeMap::from([
                    ("HOME".to_owned(), home.to_string_lossy().into_owned()),
                    ("GOAT_GROK_PROBE_TIMEOUT_MS".to_owned(), "60000".to_owned()),
                ]),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        Self {
            dir,
            home,
            work,
            target,
        }
    }

    fn factory(&self, trust: WorkspaceTrust) -> AcpEngineFactory {
        AcpEngineFactory::new(Arc::new(Grok {
            workspace_trust: trust,
            ..Grok::default()
        }))
    }

    async fn workspace(&self, trust: WorkspaceTrust) -> Vec<ServerProviderSkill> {
        let work = self.work.to_string_lossy();
        let factory = self.factory(trust);
        let answer = factory.probe_workspace(&self.target, &work).await;
        answer.expect("a list").skills.expect("skills")
    }

    /// The folders `grok inspect` ran in.
    fn inspected(&self) -> Vec<PathBuf> {
        let log = std::fs::read_to_string(self.dir.path().join("inspected")).unwrap_or_default();
        log.lines().map(PathBuf::from).collect()
    }
}

fn names(skills: &[ServerProviderSkill]) -> Vec<&str> {
    skills.iter().map(|skill| skill.name.as_str()).collect()
}

#[tokio::test]
async fn a_trusted_workspace_lists_its_skills_beside_the_persons() {
    let rig = Rig::new();
    let skills = rig.workspace(WorkspaceTrust::new(|_| true)).await;
    assert_eq!(names(&skills), ["mine", "tools:review", "theirs"]);
    assert_eq!(rig.inspected(), std::slice::from_ref(&rig.work));
    let mine = &skills[0];
    assert_eq!(mine.description.as_deref(), Some("My skill"));
    assert_eq!(mine.scope.as_deref(), Some("user"));
    assert_eq!(mine.source, Some(SkillSource::Agents));
    assert_eq!(mine.harness_id.as_deref(), Some("grok"));
    let review = &skills[1];
    assert!(review.enabled);
    assert_eq!(review.plugin_name.as_deref(), Some("tools"));
    assert_eq!(review.aliases.as_deref(), Some(&["review".to_owned()][..]));
}

#[tokio::test]
async fn grok_never_looks_into_a_workspace_that_is_not_trusted() {
    let rig = Rig::new();
    let work = rig.work.clone();
    let distrusted = WorkspaceTrust::new(move |path: &Path| !path.starts_with(&work));
    for trust in [distrusted, WorkspaceTrust::default()] {
        let skills = rig.workspace(trust).await;
        assert_eq!(names(&skills), ["mine", "tools:review"]);
    }
    assert_eq!(rig.inspected(), [rig.home.clone(), rig.home.clone()]);
}

#[tokio::test]
async fn the_machine_row_lists_the_persons_skills_without_a_projects() {
    let rig = Rig::new();
    let factory = rig.factory(WorkspaceTrust::new(|_| true));
    let row = factory.probe_instance(&rig.target).await.expect("a row");
    let skills = row.skills.expect("skills");
    assert_eq!(names(&skills), ["mine", "tools:review"]);
    assert_eq!(rig.inspected(), std::slice::from_ref(&rig.home));
}

/// A home folder kept inside a workspace that is not trusted is no way around it.
#[tokio::test]
async fn grok_does_not_run_in_a_home_that_is_not_trusted() {
    let rig = Rig::new();
    let home = rig.home.clone();
    let trust = WorkspaceTrust::new(move |path: &Path| !path.starts_with(&home));
    let factory = rig.factory(trust.clone());
    let row = factory.probe_instance(&rig.target).await.expect("a row");
    assert_eq!(row.skills, Some(Vec::new()));
    let (home, work) = (rig.home.clone(), rig.work.clone());
    let none = WorkspaceTrust::new(move |p: &Path| !p.starts_with(&home) && !p.starts_with(&work));
    assert!(rig.workspace(none).await.is_empty());
    assert!(rig.inspected().is_empty(), "{:?}", rig.inspected());
}

/// Without the host's word, a home folder inside the workspace counts as part of it.
#[tokio::test]
async fn an_unvouched_workspace_takes_the_home_folder_inside_it_along() {
    let mut rig = Rig::new();
    rig.work = rig.home.parent().unwrap().to_owned();
    assert!(rig.workspace(WorkspaceTrust::default()).await.is_empty());
    assert!(rig.inspected().is_empty(), "{:?}", rig.inspected());
}
