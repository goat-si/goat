//! A picked skill is written `$name`; the prompt carries what this agent runs it as.

use super::test_support::{registry_shared, test_shared};
use super::*;

fn sent(shared: &Shared, text: &str) -> String {
    let input = EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: text.into(),
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments: Vec::new(),
    };
    let (blocks, _) = shared.prompt_blocks(&[input], None).expect("prompt");
    match &blocks[0] {
        ContentBlock::Text(text) => text.text.clone(),
        other => panic!("text expected: {other:?}"),
    }
}

#[test]
fn a_picked_skill_runs_as_the_command_the_agent_registered() {
    let (shared, _events) = registry_shared();
    shared.state().available_commands = Some(vec![
        json!({"name": "skill:docs", "description": "Write docs"}),
        json!({"name": "/skill:slides", "description": "Make slides"}),
        json!({"name": "deploy", "description": "Ship it (project skill)"}),
        json!({"name": "skill:deploy", "description": "Ship it"}),
        json!({"name": "$own", "description": "Spelled by the agent"}),
        json!({"name": "skill:own", "description": "same"}),
        json!({"name": "help", "description": "Help"}),
    ]);
    assert_eq!(
        sent(&shared, "$docs for the api"),
        "/skill:docs for the api"
    );
    assert_eq!(sent(&shared, "$slides"), "/skill:slides");
    assert_eq!(sent(&shared, "$deploy now"), "/deploy now");
    assert_eq!(sent(&shared, "$own way"), "$own way");
    assert_eq!(sent(&shared, "$help me"), "$help me");
    assert_eq!(sent(&shared, "use $docs"), "use $docs");
}

#[test]
fn a_picked_grok_skill_runs_as_its_live_command() {
    let (shared, _events) = test_shared();
    shared.state().available_commands = Some(vec![json!({
        "name": "tools:review", "description": "Review", "_meta": {
            "scope": "plugin", "path": "/p/review/SKILL.md", "bareName": "review",
            "qualifiedName": "tools:review", "pluginName": "tools"}
    })]);
    assert_eq!(sent(&shared, "$tools:review this"), "/tools:review this");
}
