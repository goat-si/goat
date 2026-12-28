//! The host's workspace policy decides whether fx and Grok offer a workspace's own skills.

use super::*;
use goat2_contracts::ProviderInstanceId;
use goat2_host_kit::workspace_policy::WorkspacePolicies;

async fn listed(factory: &AcpEngineFactory, target: &ProviderTarget, cwd: &Path) -> Vec<String> {
    let answer = factory
        .probe_workspace(target, &cwd.to_string_lossy())
        .await
        .expect("a list");
    (answer.skills.into_iter().flatten())
        .map(|skill| skill.name)
        .collect()
}

#[tokio::test]
async fn a_distrusted_workspace_offers_none_of_its_skills() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (home, data) = (root.join("home"), root.join("data"));
    std::fs::create_dir_all(&data).unwrap();
    let skill = |folder: PathBuf| {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), "body").unwrap();
    };
    skill(home.join(".fx/skills/mine"));
    for work in ["trusted", "distrusted"] {
        skill(root.join(work).join(".fx/skills/theirs"));
    }
    let grok = root.join("grok");
    write_test_script(
        &grok,
        r#"#!/bin/sh
cat <<JSON
{"skills":[{"name":"mine","source":{"path":"/s/mine","type":"user"}},
{"name":"theirs","source":{"path":"$PWD/theirs","type":"project"}}]}
JSON
"#,
    );
    let rule = serde_json::json!([{ "root": root.join("distrusted"), "untrusted_project": true }]);
    std::fs::write(data.join("workspace-policy.json"), rule.to_string()).unwrap();
    let _policy = WorkspacePolicies::load(&data).unwrap();

    for (driver, factory) in [
        (FX, fx_factory(&data, None)),
        (GROK, grok_factory(&data, Some(&grok))),
    ] {
        let env = [
            ("HOME", home.to_string_lossy().into_owned()),
            ("GOAT_GROK_PROBE_TIMEOUT_MS", "60000".to_owned()),
        ];
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new(driver),
            launch: Some(LaunchSpec {
                env: env.map(|(name, value)| (name.to_owned(), value)).into(),
                ..LaunchSpec::default()
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let trusted = listed(&factory, &target, &root.join("trusted")).await;
        assert_eq!(trusted, ["mine", "theirs"], "{driver}");
        let distrusted = listed(&factory, &target, &root.join("distrusted")).await;
        assert_eq!(distrusted, ["mine"], "{driver}");
    }
}
