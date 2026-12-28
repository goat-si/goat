//! The probe of every Pi profile carries the skills and slash commands of the CLI's `get_commands`.

use goat2_contracts::SkillSource;
use goat2_engine_api::{EngineFactory, LaunchSpec, ProviderTarget};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};

const PROFILES: [(PiProfile, &str); 3] = [
    (PiProfile::Pi, "pi"),
    (PiProfile::Omo, "omo"),
    (PiProfile::Mhc, "mhc"),
];

fn target(id: &str, name: &str, value: String) -> ProviderTarget {
    ProviderTarget {
        instance_id: id.into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: [(name.to_owned(), value)].into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[tokio::test]
async fn every_profile_reports_its_skills_and_commands_with_its_own_harness() {
    let commands = serde_json::json!({"commands": [
        {"name": "review", "description": "Review"},
        {"name": "skill:docs", "source": "skill", "description": "Docs",
         "sourceInfo": {"path": "/s/docs/SKILL.md", "scope": "user"}},
        {"name": "skill:", "source": "skill"},
    ]});
    for (profile, id) in PROFILES {
        let target = target(id, "FAKE_PI_COMMANDS", commands.to_string());
        let probe = PiFactory::new(profile)
            .probe_instance(&target)
            .await
            .unwrap();
        let names: Vec<_> = probe
            .slash_commands
            .as_ref()
            .unwrap_or_else(|| panic!("{id} lists no commands"))
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        assert_eq!(names, ["compact", "review"], "{id}");
        let skills = probe
            .skills
            .unwrap_or_else(|| panic!("{id} lists no skills"));
        let [skill] = skills.as_slice() else {
            panic!("{id}: {skills:?}")
        };
        assert_eq!(skill.name, "docs", "{id}");
        assert_eq!(skill.path, "/s/docs/SKILL.md", "{id}");
        assert_eq!(skill.scope.as_deref(), Some("user"), "{id}");
        assert!(skill.enabled, "{id}");
        assert_eq!(skill.harness_id.as_deref(), Some(id));
        assert_eq!(skill.source, Some(SkillSource::Agents), "{id}");
    }
}

/// An empty list would replace the skills the host already shows.
#[tokio::test]
async fn a_failed_command_read_says_nothing_about_skills_and_keeps_compact() {
    for (profile, id) in PROFILES {
        let target = target(id, "FAKE_PI_COMMANDS_ERROR", "1".into());
        let probe = PiFactory::new(profile)
            .probe_instance(&target)
            .await
            .unwrap();
        assert_eq!(probe.skills, None, "{id}");
        let commands = probe
            .slash_commands
            .unwrap_or_else(|| panic!("{id} lists no commands"));
        assert_eq!(commands.len(), 1, "{id}");
        assert_eq!(commands[0].name, "compact", "{id}");
    }
}
#[tokio::test]
async fn an_answer_without_a_command_list_says_nothing_about_skills() {
    for (profile, id) in PROFILES {
        for answer in ["{}", r#"{"commands":"none"}"#] {
            let target = target(id, "FAKE_PI_COMMANDS", answer.into());
            let probe = PiFactory::new(profile)
                .probe_instance(&target)
                .await
                .unwrap();
            assert_eq!(probe.skills, None, "{id} {answer}");
        }
        let target = target(id, "FAKE_PI_COMMANDS", r#"{"commands":[]}"#.into());
        let probe = PiFactory::new(profile)
            .probe_instance(&target)
            .await
            .unwrap();
        assert_eq!(probe.skills, Some(vec![]), "{id}");
    }
}
