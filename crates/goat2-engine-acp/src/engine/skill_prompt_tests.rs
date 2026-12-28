//! A picked skill is written `$name`; the prompt carries what this agent runs it as.

use super::test_support::{registry_shared, test_shared};
use super::*;

fn input(text: &str) -> EngineInput {
    EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: text.into(),
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments: Vec::new(),
    }
}

fn first_text(shared: &Shared, input: EngineInput) -> String {
    let (blocks, _) = shared.prompt_blocks(&[input], None).expect("prompt");
    match &blocks[0] {
        ContentBlock::Text(text) => text.text.clone(),
        other => panic!("text expected: {other:?}"),
    }
}

fn sent(shared: &Shared, text: &str) -> String {
    first_text(shared, input(text))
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

/// Where commands of untrusted text are defused, the whole name has to be the author's.
#[test]
fn text_after_the_authors_words_never_completes_a_skill() {
    let (mut shared, _events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor =
        Arc::new(crate::agents::antigravity::Antigravity::default());
    shared.state().available_commands = Some(vec![
        json!({"name": "skill:docs", "description": "Write docs"}),
    ]);
    let sent = |authored: &str, text: &str| {
        let mut input = input(text);
        input.authored_text = Some(authored.into());
        input.authored_range = Some(0..authored.len());
        first_text(&shared, input)
    };
    assert_eq!(sent("$docs", "$docs now"), "/skill:docs now");
    assert_eq!(sent("$docs now", "$docs now"), "/skill:docs now");
    assert_eq!(sent("$", "$docs now"), "$docs now");
    assert_eq!(sent("$do", "$docs now"), "$docs now");
}

#[tokio::test]
async fn aside_native_skill_snapshot_returns_advertised_skills_and_skips_non_aside_and_goat_prefix()
{
    let (mut shared, _events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor = Arc::new(crate::agents::aside::Aside::default());
    shared.state().available_commands = Some(vec![
        json!({"name": "proactive", "description": "Toggle Ultrabrowse"}),
        json!({"name": "$Deep-Research", "description": "Research a topic", "_meta": {"scope": "builtin"}}),
        json!({"name": "$writer:draft", "description": "Draft prose", "_meta": {"scope": "agent"}}),
        json!({"name": "$goat:internal", "description": "Must never shadow GOAT prefix"}),
        json!({"name": "$GOAT:upper", "description": "Case-insensitive GOAT prefix guard"}),
    ]);
    let session = AcpSession { shared };
    let snapshot = EngineSession::native_skill_snapshot(&session)
        .await
        .expect("snapshot ok")
        .expect("aside returns snapshot");
    let names: Vec<&str> = snapshot.0.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Deep-Research", "deep-research", "writer:draft"]);

    // Non-Aside ACP drivers retain Ok(None) so host skill injection is unchanged.
    let (other_shared, _events) = test_shared();
    other_shared.state().available_commands = Some(vec![
        json!({"name": "$deep-research", "description": "Research"}),
    ]);
    let other = AcpSession {
        shared: other_shared,
    };
    assert!(
        EngineSession::native_skill_snapshot(&other)
            .await
            .expect("ok")
            .is_none()
    );
}
