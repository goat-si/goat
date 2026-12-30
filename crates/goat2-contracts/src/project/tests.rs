use super::*;
use serde_json::{Value, json};

#[test]
fn goat_project_file_parses_symlink_directories_and_build_outputs() {
    let raw = json!({
        "symlinkDirectories": [" .cache/assets ", "vendor/bundle"],
        "buildOutputs": ["out", "packages/app/.next"]
    });
    let parsed: GoatProjectFile = serde_json::from_value(raw).expect("valid goat.json");
    let symlinks: Vec<&str> = parsed
        .symlink_directories
        .as_ref()
        .expect("symlinkDirectories")
        .iter()
        .map(GoatProjectFilePath::as_str)
        .collect();
    let outputs: Vec<&str> = parsed
        .build_outputs
        .as_ref()
        .expect("buildOutputs")
        .iter()
        .map(GoatProjectFilePath::as_str)
        .collect();
    assert_eq!(symlinks, vec![".cache/assets", "vendor/bundle"]);
    assert_eq!(outputs, vec!["out", "packages/app/.next"]);

    let roundtripped = serde_json::to_value(&parsed).expect("serialize");
    assert_eq!(
        roundtripped,
        json!({
            "symlinkDirectories": [".cache/assets", "vendor/bundle"],
            "buildOutputs": ["out", "packages/app/.next"]
        })
    );
}

#[test]
fn goat_project_file_rejects_invalid_and_over_cap_symlink_directories_and_build_outputs() {
    assert!(
        serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": null })).is_err()
    );
    assert!(serde_json::from_value::<GoatProjectFile>(json!({ "buildOutputs": null })).is_err());

    assert!(
        serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": ["   "] }))
            .is_err()
    );
    assert!(serde_json::from_value::<GoatProjectFile>(json!({ "buildOutputs": [""] })).is_err());

    let too_many_symlinks: Vec<String> = (0..=GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES)
        .map(|i| format!("dir-{i}"))
        .collect();
    assert!(
        serde_json::from_value::<GoatProjectFile>(json!({
            "symlinkDirectories": too_many_symlinks
        }))
        .is_err()
    );

    let too_many_outputs: Vec<String> = (0..=GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS)
        .map(|i| format!("out-{i}"))
        .collect();
    assert!(
        serde_json::from_value::<GoatProjectFile>(json!({
            "buildOutputs": too_many_outputs
        }))
        .is_err()
    );

    let too_long = "a".repeat(GOAT_PROJECT_FILE_PATH_MAX_UTF16 + 1);
    assert!(
        serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": [too_long] }))
            .is_err()
    );
}

fn agent_rules_of(raw: Value) -> Option<Vec<String>> {
    serde_json::from_value::<GoatProjectFile>(raw)
        .expect("valid goat.json")
        .worktree
        .and_then(|w| w.agent_rules)
}

#[test]
fn goat_project_file_reads_worktree_agent_rules_as_string_or_list() {
    assert_eq!(agent_rules_of(json!({})), None);
    assert_eq!(agent_rules_of(json!({ "worktree": {} })), None);
    assert_eq!(
        agent_rules_of(json!({ "worktree": { "agentRules": "  Run cargo test -p one crate.\n" } })),
        Some(vec!["Run cargo test -p one crate.".to_owned()])
    );
    assert_eq!(
        agent_rules_of(json!({ "worktree": { "agentRules": [
            "Use pnpm,\n\tnever npm.", "   ", "Keep\u{0007}target/ small", "", "Ask first"
        ], "unknown": 1 } })),
        Some(vec![
            "Use pnpm, never npm.".to_owned(),
            "Keep target/ small".to_owned(),
            "Ask first".to_owned()
        ])
    );
    let parsed: GoatProjectFile =
        serde_json::from_value(json!({ "worktree": { "agentRules": "One" } })).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!({ "worktree": { "agentRules": ["One"] } })
    );
}

#[test]
fn goat_project_file_clamps_oversized_worktree_agent_rules() {
    let long = "é".repeat(GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS + 50);
    let rules = agent_rules_of(json!({ "worktree": { "agentRules": long } })).unwrap();
    assert_eq!(
        rules[0].chars().count(),
        GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
    );

    let many: Vec<String> = (0..40).map(|i| format!("rule {i}")).collect();
    let rules = agent_rules_of(json!({ "worktree": { "agentRules": many } })).unwrap();
    assert_eq!(rules.len(), GOAT_PROJECT_FILE_MAX_AGENT_RULES);
    assert_eq!(rules[0], "rule 0");

    let big: Vec<String> = (0..8)
        .map(|_| "x".repeat(GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS))
        .collect();
    let rules = agent_rules_of(json!({ "worktree": { "agentRules": big } })).unwrap();
    let total: usize = rules.iter().map(|r| r.chars().count()).sum();
    assert_eq!(total, GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS);
    assert_eq!(
        rules.len(),
        GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS / GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
    );

    let parsed: GoatProjectFile = serde_json::from_value(json!({
        "worktreeSubmodules": "none",
        "worktree": { "agentRules": vec!["y".repeat(10_000); 100] }
    }))
    .unwrap();
    assert!(parsed.worktree_submodules.is_some());
}

#[test]
fn goat_project_file_refuses_mistyped_worktree_agent_rules() {
    for raw in [
        json!({ "worktree": null }),
        json!({ "worktree": "rules" }),
        json!({ "worktree": { "agentRules": null } }),
        json!({ "worktree": { "agentRules": 3 } }),
        json!({ "worktree": { "agentRules": ["ok", 3] } }),
    ] {
        assert!(
            serde_json::from_value::<GoatProjectFile>(raw.clone()).is_err(),
            "{raw}"
        );
    }
}
