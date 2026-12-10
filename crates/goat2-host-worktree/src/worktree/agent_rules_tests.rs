use super::*;
use serde_json::json;

fn workspace(mode: &str, managed: bool, worktree_path: Option<&Path>) -> ThreadWorkspace {
    serde_json::from_value(json!({
        "mode": mode,
        "root": "/repo",
        "worktreePath": worktree_path.map(|p| p.to_string_lossy().into_owned()),
        "branch": "feature",
        "baseRef": "main",
        "managed": managed,
        "preparation": null
    }))
    .unwrap()
}

#[derive(serde::Deserialize)]
struct FixtureCase {
    #[serde(rename = "projectRules")]
    project_rules: Vec<String>,
    expected: String,
}

/// The web preview renders from the same fixture, so the two formatters cannot drift.
#[test]
fn formatter_matches_the_shared_fixture() {
    let raw =
        include_str!("../../../../packages/contracts-rs/test/worktreeAgentRules.fixture.json");
    let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
    let built_in: Vec<String> = serde_json::from_value(fixture["builtInRules"].clone()).unwrap();
    assert_eq!(built_in, BUILT_IN_WORKTREE_RULES);
    let cases: Vec<FixtureCase> = serde_json::from_value(fixture["cases"].clone()).unwrap();
    assert!(cases.len() >= 2);
    for case in cases {
        assert_eq!(
            format_pinned_worktree_instructions(&case.project_rules),
            case.expected
        );
    }
}

#[test]
fn managed_worktree_gets_built_in_and_project_rules() {
    let tree = tempfile::tempdir().unwrap();
    std::fs::write(
        tree.path().join("goat.json"),
        r#"{ // comments are allowed
            "worktree": { "agentRules": ["Use pnpm,\n never npm.", "Ask before migrations"] }, }"#,
    )
    .unwrap();
    let block = pinned_worktree_instructions(Some(&workspace("worktree", true, Some(tree.path()))))
        .expect("managed worktree");
    assert_eq!(
        block,
        format_pinned_worktree_instructions(&[
            "Use pnpm, never npm.".into(),
            "Ask before migrations".into()
        ])
    );
    assert!(block.starts_with("<worktree_rules>\n"));
    assert!(block.contains("- Use pnpm, never npm.\n- Ask before migrations\n</worktree_rules>"));
}

#[test]
fn managed_worktree_without_rules_gets_only_built_in_rules() {
    let tree = tempfile::tempdir().unwrap();
    let ws = workspace("worktree", true, Some(tree.path()));
    let built_in = format_pinned_worktree_instructions(&[]);
    assert!(!built_in.contains("Project rules"));
    assert_eq!(
        pinned_worktree_instructions(Some(&ws)).as_deref(),
        Some(built_in.as_str())
    );

    // An invalid goat.json does not drop the built-in rules.
    std::fs::write(
        tree.path().join("goat.json"),
        r#"{"worktree": {"agentRules": 3}}"#,
    )
    .unwrap();
    assert_eq!(
        pinned_worktree_instructions(Some(&ws)).as_deref(),
        Some(built_in.as_str())
    );
}

#[test]
fn other_threads_get_no_worktree_block() {
    let tree = tempfile::tempdir().unwrap();
    std::fs::write(
        tree.path().join("goat.json"),
        r#"{"worktree": {"agentRules": "x"}}"#,
    )
    .unwrap();
    assert_eq!(pinned_worktree_instructions(None), None);
    // The shared checkout.
    assert_eq!(
        pinned_worktree_instructions(Some(&workspace("local", false, None))),
        None
    );
    // An existing worktree GOAT does not manage.
    assert_eq!(
        pinned_worktree_instructions(Some(&workspace("worktree", false, Some(tree.path())))),
        None
    );
    // A managed worktree without a path yet.
    assert_eq!(
        pinned_worktree_instructions(Some(&workspace("worktree", true, None))),
        None
    );
}
