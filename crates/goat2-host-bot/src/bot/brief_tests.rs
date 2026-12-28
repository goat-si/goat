use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use super::*;

#[test]
fn message_mapping_tracks_escaped_headings_repetition_and_utf8() {
    let message = "## ignored $review\n한글 $review";
    let parts = Parts {
        notes: "한글 $review".into(),
        message: message.into(),
        ..Default::default()
    };
    let (rendered, section_range) = frozen_prefix_with_message_range(&parts);
    let start = "## ignored $review\n".len();
    let authored = start..message.len();
    let mapped = map_message_range(message, section_range.clone(), authored).unwrap();
    assert_eq!(&rendered[mapped], "한글 $review");
    let mapped = map_message_range(message, section_range, 0..message.len()).unwrap();
    assert_eq!(&rendered[mapped], "\\## ignored $review\n한글 $review");
}

#[test]
fn message_mapping_preserves_trimmed_and_empty_authored_text() {
    for (message, expected) in [("  한글 $review\n", "한글 $review"), ("  \n", ""), ("", "")] {
        let parts = Parts {
            message: message.into(),
            ..Default::default()
        };
        let (rendered, section) = frozen_prefix_with_message_range(&parts);
        let range = map_message_range(message, section, 0..message.len()).unwrap();
        assert_eq!(&rendered[range], expected);
    }
}

#[test]
fn budgets_count_utf16_units_like_v1() {
    assert_eq!(units("a😀"), 3);
    let clipped = cut(&"😀".repeat(100), 9);
    assert_eq!(clipped, format!("{}…", "😀".repeat(4)));
    assert!(units(&clipped) <= 9);
}

#[test]
fn body_headings_are_escaped() {
    assert_eq!(
        section("Journal", "## fake\nok"),
        "## Journal\n\\## fake\nok"
    );
    assert_eq!(section("Journal", "  "), "## Journal\n(none)");
}

#[test]
fn prefix_keeps_v1_order() {
    let text = frozen_prefix(&Parts {
        standing: "rules".into(),
        message: "hi".into(),
        tail: vec![Said::Person("a".into()), Said::Bot("b".into())],
        ..Parts::default()
    });
    let at = |h: &str| text.find(&format!("## {h}\n")).unwrap();
    let order: Vec<usize> = SESSION_PREFIX_HEADINGS.iter().map(|h| at(h)).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]));
    assert!(text.contains("Person: a\nGOAT Bot: b"));
    assert!(text.ends_with("## Current message\nhi"));
}

#[test]
fn session_and_worker_rules_distinguish_tasks_from_thread_launch_and_keep_mcp_tools() {
    let standing = SESSION_RULES.join("\n");
    // MCP discovery and invocation via goat_describe / goat_call.
    assert!(standing.contains("goat_describe"));
    assert!(standing.contains("goat_call {path, args}"));
    // Explicit worker delegation vs top-level thread.launch distinction.
    assert!(standing.contains("task.create"));
    assert!(standing.contains("thread.start (goat_thread_start, mode async)"));
    assert!(standing.contains("thread.launch (goat_thread_launch)"));
    assert!(standing.contains("separate top-level sidebar thread"));
    assert!(standing.contains("never for routine background work"));
    // Preserves existing direct tool names + canonical paths + OWNER_PERSONAL_DATA_RULE + FOLLOW_THROUGH_RULE.
    assert!(standing.contains("goat_send_to_user"));
    assert!(standing.contains("user.send"));
    assert!(standing.contains("goat_ask"));
    assert!(standing.contains("request.ask"));
    assert!(standing.contains("goat_bot_notes_change"));
    assert!(standing.contains("bot.notes_change"));
    assert!(standing.contains("goat_bot_notes_read"));
    assert!(standing.contains("bot.notes_read"));
    assert!(standing.contains(OWNER_PERSONAL_DATA_RULE));
    assert!(standing.contains(FOLLOW_THROUGH_RULE));
    assert!(!standing.contains(FINAL_CONFIRM_RULE));

    // Worker brief constants keep direct tool names and goat_call canonical paths.
    assert!(FINAL_CONFIRM_RULE.contains("goat_ask"));
    assert!(FINAL_CONFIRM_RULE.contains("request.ask"));
    assert!(REPORT_RESULT.contains("goat_thread_report_result"));
    assert!(REPORT_RESULT.contains("thread.report_result"));
}

#[tokio::test]
async fn brief_omits_duplicate_standing_notes_when_l1_carries_bot_memory_and_rotates_on_isolation_change()
 {
    use crate::core::{Host, HostOptions};
    use crate::stall::StallRecorder;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let bot = host.bots_snapshot()[0].clone();
    // Write BOTH a legacy `<dataDir>/bots/<id>/MEMORY.md` note and a canonical v2 note to
    // verify lossless auto-migration onto `<dataDir>/memory/bots/<id>/MEMORY.md`, zero
    // double-injection for lines already delivered by L1, and preservation of notes not in L1.
    let legacy_path = notes::legacy_notes_path(dir.path(), bot.bot_id.as_str());
    notes::append(
        &legacy_path,
        "Always run canary check.",
        "2026-12-01",
        None,
        None,
    )
    .unwrap();
    let v2_path = notes::v2_notes_path(dir.path(), bot.bot_id.as_str());
    std::fs::create_dir_all(v2_path.parent().unwrap()).unwrap();
    std::fs::write(&v2_path, "## Current\n- Always run canary check.\n").unwrap();

    assert!(l1_carries_bot_memory(&host, &bot));
    let (prefix, mut record) = build(&host, &bot, "deploy now", &[]);
    // Legacy file was transparently migrated into canonical path and cleaned up.
    assert!(!legacy_path.exists());
    // Identical standing note already delivered by L1 is omitted (zero double-injection).
    assert!(
        prefix.contains("## Standing notes\n(none)"),
        "expected duplicate standing note omitted when already in L1: {prefix}"
    );
    assert!(record.bot_memory_revision.is_some());

    // A distinct note saved via `notes_path` (canonical) that is NOT in `l1_delivered_lines`
    // (e.g. when L1 didn't carry it) is still delivered in `## Standing notes`, while notes
    // already in `l1_delivered_lines` are deduplicated cleanly.
    let canonical = notes::notes_path(dir.path(), bot.bot_id.as_str());
    notes::append(
        &canonical,
        "Distinct note PRESERVED_V1_NOTE",
        "2026-12-01",
        None,
        None,
    )
    .unwrap();
    let (prefix_mixed, record_mixed) = build_with_handoff_options(
        &host,
        &bot,
        "deploy now",
        "deploy now",
        &[],
        None,
        &["Always run canary check.".to_owned()],
    );
    assert!(
        prefix_mixed.contains("Distinct note PRESERVED_V1_NOTE"),
        "distinct note not in L1 must NOT be dropped: {prefix_mixed}"
    );
    assert!(
        !prefix_mixed.contains("Always run canary check."),
        "duplicate L1 note must still be suppressed: {prefix_mixed}"
    );
    record = record_mixed;

    let engine_ref = EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "sess-1".into(),
    };
    record.engine_ref = Some(engine_ref.clone());
    write_record(&host, &bot, &record).unwrap();
    assert_eq!(rotation_reason(&host, &bot, Some(&engine_ref)), None);

    // Editing memory/bots/<botId>/MEMORY.md triggers notes rotation.
    std::fs::write(
        &v2_path,
        "## Current\n- Always run canary check AND smoke test.\n",
    )
    .unwrap();
    assert_eq!(
        rotation_reason(&host, &bot, Some(&engine_ref)),
        Some("notes")
    );

    // Re-record at new revision, then toggle exclude_shared_memory -> triggers profile rotation.
    let (_, mut record2) = build(&host, &bot, "deploy now", &[]);
    record2.engine_ref = Some(engine_ref.clone());
    write_record(&host, &bot, &record2).unwrap();
    assert_eq!(rotation_reason(&host, &bot, Some(&engine_ref)), None);

    let mut isolated_bot = bot.clone();
    isolated_bot.exclude_shared_memory = true;
    assert_eq!(
        rotation_reason(&host, &isolated_bot, Some(&engine_ref)),
        Some("profile")
    );

    host.shutdown().await;
}

#[tokio::test]
async fn a_worker_with_google_workspace_data_gives_the_brief_no_words() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let cwd = dir.path().display().to_string();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_owned(), 1, "t".into(), cwd.clone()),
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let thread = |id: &str, kind: &str, parent: Option<&ThreadId>| {
        let id = ThreadId::new(id);
        let selection = goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
            model: "test".into(),
            options: None,
        };
        let mut record = serde_json::json!({
            "kind": kind, "title": "Words of a mail", "followUpMode": "steer",
            "engine": crate::bot::engine_config(
                &selection, goat2_contracts::RuntimeMode::FullAccess, cwd.clone()),
            "googleWorkspaceConnectors": []
        });
        if let Some(parent) = parent {
            record["parent"] = serde_json::json!({"threadId": parent});
        }
        host.create(&id, serde_json::from_value(record).unwrap())
            .unwrap();
        id
    };
    let bot = thread("thr_bot", "bot", None);
    let worker = thread("thr_worker", "worker", Some(&bot));
    let titles = || -> Vec<String> {
        let kids = children(&host, &bot);
        assert!(!kids.recent.is_empty());
        (kids.recent.iter().chain(&kids.open))
            .map(|card| card.title.clone())
            .collect()
    };
    let says = |words: &str| titles().iter().any(|title| title.contains(words));
    assert!(says("Words of a mail"));

    let gmail = ["gmail".to_owned()].into();
    host.note_workspace_data(&worker, &gmail).unwrap();
    assert!(!says("Words of a mail"));
    // A bot that holds the same data already may read about it.
    host.note_workspace_data(&bot, &gmail).unwrap();
    assert!(says("Words of a mail"));
    host.shutdown().await;
}
