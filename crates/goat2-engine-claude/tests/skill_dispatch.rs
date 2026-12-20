//! Claude native skill dispatch through the real driver and fake CLI.
mod support;
use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineFactory, EngineInput, TurnStartResult};
use serde_json::json;
use support::{Run, settings};

#[tokio::test]
async fn private_instance_skill_is_sent_as_native_command() {
    let mut run = Run::new("wire/ask_user_question.ndjson");
    let private = run.dir.join("private");
    let skill = private.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nReview.\n").unwrap();
    // A same-named host workspace skill competes with the selected private instance's skill.
    // The snapshot must make the winning source observable; the slash command alone cannot.
    let host_skill = run.dir.join(".agents/skills/review");
    std::fs::create_dir_all(&host_skill).unwrap();
    std::fs::write(
        host_skill.join("SKILL.md"),
        "---\nname: review\n---\nHost review.\n",
    )
    .unwrap();
    let script = std::fs::read_to_string(&run.script).unwrap();
    let script = script.replace("Ask me which color.", "/review");
    run.script = run.dir.join("dispatch.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let chosen = snapshot
        .as_ref()
        .unwrap()
        .0
        .iter()
        .find(|s| s.name == "review")
        .unwrap();
    assert_eq!(chosen.path, skill.join("SKILL.md"));
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text: "$review".into(),
                authored_text: Some("$review".into()),
                authored_range: Some(0..7),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let received = loop {
        if let Some(frame) = run.stdin_frames().into_iter().find(|f| f["type"] == "user") {
            break frame["message"]["content"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake did not receive the user frame"
        );
        tokio::task::yield_now().await;
    };
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(received, json!([{"type":"text","text":"/review"}]));
}

#[tokio::test]
async fn formatted_unicode_and_duplicate_context_dispatch_only_authored_skills() {
    let mut run = Run::new("wire/ask_user_question.ndjson");
    let private = run.dir.join("private");
    for (name, frontmatter) in [("one", "disable-model-invocation: true\n"), ("two", "")] {
        let dir = private.join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\n{frontmatter}---\nfixture\n"),
        )
        .unwrap();
    }
    let authored = "\\## 한글 $one $two";
    let prefix = "## Previous\n한글 $one $two\n## Message\n";
    let text = format!("{prefix}{authored}");
    let leading = format!(
        "{prefix}\\## 한글 /one [The user invoked this skill. Follow the instructions at: {}] /two",
        private
            .join("skills")
            .join("one")
            .join("SKILL.md")
            .display()
    );
    let expected = json!([{"type":"text","text":leading},{"type":"text","text":"/two"}]);
    let original = std::fs::read_to_string(&run.script).unwrap();
    let script = original
        .lines()
        .map(|line| {
            let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
            if value["label"] == "prompt.offer:1" {
                value["frame"]["message"]["message"]["content"] = expected.clone();
            }
            serde_json::to_string(&value).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    run.script = run.dir.join("formatted.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text,
                authored_text: Some(authored.into()),
                authored_range: Some(prefix.len()..prefix.len() + authored.len()),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let received = loop {
        if let Some(frame) = run.stdin_frames().into_iter().find(|f| f["type"] == "user") {
            break frame["message"]["content"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake did not receive user frame"
        );
        tokio::task::yield_now().await;
    };
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(received, expected);
}

#[tokio::test]
async fn active_steer_delivers_native_skill() {
    use goat2_engine_api::SteerResult;
    let mut run = Run::new("wire/lifecycle_steer.ndjson");
    let private = run.dir.join("private");
    let skill = private.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nreview\n").unwrap();
    let expected = json!([{"type":"text","text":"/review"}]);
    let script = std::fs::read_to_string(&run.script)
        .unwrap()
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["label"] == "prompt.offer:2" {
                v["frame"]["message"]["message"]["content"] = expected.clone();
            }
            serde_json::to_string(&v).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    run.script = run.dir.join("steer.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::FullAccess, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let turn = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "first".into(),
                text: "Count to three.".into(),
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                attachments: vec![],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::FullAccess),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = turn else {
        panic!("turn refused")
    };
    let result = handle
        .session
        .steer(
            &turn_id,
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "steer".into(),
                text: "$review".into(),
                authored_text: Some("$review".into()),
                authored_range: Some(0..7),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![],
            }],
        )
        .await;
    let sent = run
        .stdin_frames()
        .into_iter()
        .find(|f| f["priority"] == "next")
        .map(|f| f["message"]["content"].clone());
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(result, SteerResult::Accepted);
    assert_eq!(sent, Some(expected));
}

#[tokio::test]
async fn live_private_home_is_redacted_from_exit_errors() {
    use goat2_engine_api::EngineEvent;
    let mut run = Run::new("wire/crash_stderr_with_token.ndjson");
    let private = run.dir.join("DISTINCT_PRIVATE_HOME_CANARY");
    std::fs::create_dir_all(&private).unwrap();
    let original = std::fs::read_to_string(&run.script).unwrap();
    let escaped_path = serde_json::to_string(&private.to_string_lossy()).unwrap();
    let script = original.replace(
        "MCP error -32001",
        &format!("private-path {}", &escaped_path[1..escaped_path.len() - 1]),
    );
    run.script = run.dir.join("private-error.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::FullAccess, None);
    spec.instance.as_mut().unwrap().home = Some(private.clone());
    let mut handle = run.factory().start(spec).await.unwrap();
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text: "Work.".into(),
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                attachments: vec![],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let events = support::until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    handle.session.shutdown().await;
    let rendered = format!("{events:?}");
    assert!(rendered.contains("private-path"));
    assert!(!rendered.contains("DISTINCT_PRIVATE_HOME_CANARY"));
    assert!(!rendered.contains(&private.to_string_lossy().to_string()));
}

#[tokio::test]
async fn native_skill_keeps_attachment_context_on_wire() {
    use goat2_contracts::{ChatAttachment, ChatAttachmentType};
    let mut run = Run::new("wire/ask_user_question.ndjson");
    let private = run.dir.join("private");
    let skill = private.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nfixture\n").unwrap();
    let expected = json!([{"type":"text","text":"[Attached file \"notes.txt\" is unavailable: could not resolve a saved path for attachment 'attachment'.]"},{"type":"text","text":"/review"}]);
    let script = std::fs::read_to_string(&run.script)
        .unwrap()
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["label"] == "prompt.offer:1" {
                v["frame"]["message"]["message"]["content"] = expected.clone();
            }
            serde_json::to_string(&v).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    run.script = run.dir.join("attachment.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text: "$review".into(),
                authored_text: Some("$review".into()),
                authored_range: Some(0..7),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![ChatAttachment {
                    kind: ChatAttachmentType::File,
                    id: "attachment".into(),
                    name: "notes.txt".into(),
                    mime_type: "text/plain".into(),
                    size_bytes: 1,
                    blob: None,
                    duration_ms: None,
                    width: None,
                    height: None,
                }],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let received = loop {
        if let Some(frame) = run.stdin_frames().into_iter().find(|f| f["type"] == "user") {
            break frame["message"]["content"].clone();
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    };
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(received, expected);
}

#[tokio::test]
async fn native_skill_preserves_prompt_effort_on_wire() {
    use goat2_contracts::{ProviderOptionSelection, ProviderOptionSelectionValue};
    let mut run = Run::new("wire/ask_user_question.ndjson");
    let private = run.dir.join("private");
    std::fs::create_dir_all(private.join("skills/review")).unwrap();
    std::fs::write(
        private.join("skills/review/SKILL.md"),
        "---\nname: review\n---\nfixture\n",
    )
    .unwrap();
    let expected = json!([{"type":"text","text":"Ultrathink:\nPlease /review"},{"type":"text","text":"/review"}]);
    let script = std::fs::read_to_string(&run.script)
        .unwrap()
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["label"] == "prompt.offer:1" {
                v["frame"]["message"]["message"]["content"] = expected.clone();
            }
            serde_json::to_string(&v).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    run.script = run.dir.join("effort.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let options = Some(vec![ProviderOptionSelection {
        id: "effort".into(),
        value: ProviderOptionSelectionValue::Text("ultrathink".into()),
    }]);
    spec.engine.model_selection.options = options.clone();
    let mut turn_settings = settings("claude-sonnet-5-5", RuntimeMode::ApprovalRequired);
    turn_settings.model_selection.options = options;
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let text = "Please $review";
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text: text.into(),
                authored_text: Some(text.into()),
                authored_range: Some(0..text.len()),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![],
            }],
            &turn_settings,
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let received = loop {
        if let Some(frame) = run.stdin_frames().into_iter().find(|f| f["type"] == "user") {
            break frame["message"]["content"].clone();
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    };
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(received, expected);
}

#[tokio::test]
async fn goal_with_a_skill_mention_stays_one_leading_block() {
    // v1 ClaudeUserMessage.ts:21-35: Claude runs /goal only when it opens the prompt, so the
    // mention is rewritten inline and no trailing /review command block follows.
    let mut run = Run::new("wire/ask_user_question.ndjson");
    let private = run.dir.join("private");
    let skill = private.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\nReview.\n").unwrap();
    let authored = "/goal investigate with $review";
    let expected = json!([{"type":"text","text":"/goal investigate with /review"}]);
    let original = std::fs::read_to_string(&run.script).unwrap();
    let script = original
        .lines()
        .map(|line| {
            let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
            if value["label"] == "prompt.offer:1" {
                value["frame"]["message"]["message"]["content"] = expected.clone();
            }
            serde_json::to_string(&value).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    run.script = run.dir.join("goal.ndjson");
    std::fs::write(&run.script, script).unwrap();
    let mut spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    spec.instance.as_mut().unwrap().home = Some(private);
    let mut handle = run.factory().start(spec).await.unwrap();
    let snapshot = handle.session.native_skill_snapshot().await.unwrap();
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "one".into(),
                text: authored.into(),
                authored_text: Some(authored.into()),
                authored_range: Some(0..authored.len()),
                source_range: None,
                native_skills: snapshot,
                attachments: vec![],
            }],
            &settings("claude-sonnet-5-5", RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let received = loop {
        if let Some(frame) = run.stdin_frames().into_iter().find(|f| f["type"] == "user") {
            break frame["message"]["content"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake did not receive the user frame"
        );
        tokio::task::yield_now().await;
    };
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}
    assert_eq!(received, expected);
}
