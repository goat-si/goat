//! Wave 21-R R2 regressions reachable through the Wave 20-R API: thread links, dotted app ids, turn card ids and
//! titles, and search scores. The tests that keep something as text or out of a list guard what already held.

use super::tests::base_fold_node;
use super::*;

fn thread_record(mention_id: &str, thread_id: &str, title: &str) -> ComposerContextRecordInput {
    ComposerContextRecordInput {
        kind: ComposerContextRecordKind::Thread,
        mention_id: mention_id.to_owned(),
        primary_id: thread_id.to_owned(),
        secondary_id: None,
        label: Some(title.to_owned()),
        secondary_label: None,
        url: None,
        browser_instance_id: None,
        machine_node_id: None,
        machine_name: None,
        bot_id: None,
        bot_name: None,
        always_attach: false,
    }
}

fn send(text: &str, records: &[ComposerContextRecordInput]) -> PreparedComposerMessage {
    prepare_composer_message_for_send(
        ComposerSendPath::SendInput,
        text,
        records,
        ComposerSendSerializeOptions::default(),
    )
    .unwrap()
}

fn records_of(prepared: &PreparedComposerMessage) -> serde_json::Value {
    serde_json::from_str(&prepared.context_records_json).unwrap()
}

fn tool_item(tool: &str, input: &str, output: &str) -> TurnThreadItemInput {
    TurnThreadItemInput {
        run_id: Some("run".to_owned()),
        item_id: "item".to_owned(),
        item_type: "dynamic_tool".to_owned(),
        status: Some("completed".to_owned()),
        tool_name: Some(tool.to_owned()),
        input_json: Some(input.to_owned()),
        output_json: Some(output.to_owned()),
        ..Default::default()
    }
}

fn mention_at_end(text: &str) -> Option<ComposerTriggerMatch> {
    detect_composer_trigger(
        text,
        text.encode_utf16().count() as u32,
        ComposerSurface::Thread,
    )
}

// ---- Links ----

#[test]
fn thread_links_become_thread_records() {
    let prepared = send(
        "See [Fix login](goat-thread://v1/thr_a), [Old](t3-thread://v1/thr_b) and [Wrapped](<goat-thread://v1/thr_(c)>)",
        &[],
    );
    assert_eq!(
        records_of(&prepared),
        serde_json::json!([
            {"kind": "thread", "mentionId": "thread_thr_a", "threadId": "thr_a", "title": "Fix login"},
            {"kind": "thread", "mentionId": "thread_thr_b", "threadId": "thr_b", "title": "Old"},
            {"kind": "thread", "mentionId": "thread_thr__c_", "threadId": "thr_(c)", "title": "Wrapped"},
        ])
    );
    assert!(prepared.text.starts_with(
        "See [Thread: Fix login](thread:thr_a), [Thread: Old](thread:thr_b) and [Thread: Wrapped](thread:"
    ));
    // The destination must stay one Markdown token although the id holds parentheses.
    assert!(prepared.text.ends_with("(thread:thr_%28c%29)"));
}

#[test]
fn thread_link_uses_the_caller_record_of_that_thread() {
    let mut record = thread_record("picked-1", "thr_a", "Live title");
    record.machine_node_id = Some("mac-studio".to_owned());
    record.machine_name = Some("Mac Studio".to_owned());
    let prepared = send("Read [Old title](goat-thread://v1/thr_a)", &[record]);
    assert_eq!(prepared.context_record_count, 1);
    assert_eq!(prepared.stripped_record_count, 0);
    assert_eq!(prepared.remote_thread_machine_names, vec!["Mac Studio"]);
    assert_eq!(
        prepared.text,
        "Read [Thread: Live title](thread:mac-studio:thr_a)"
    );
}

#[test]
fn scoped_and_remote_thread_links_name_the_wire_thread() {
    let prepared = send(
        "[A](goat-thread://v1/env-1::goat2-remote:node%2D1:thr_a) [B](goat-thread://v1/env-1::thr_b)",
        &[],
    );
    let records = records_of(&prepared);
    assert_eq!(records[0]["threadId"], "thr_a");
    assert_eq!(
        records[0]["machine"],
        serde_json::json!({"nodeId": "node-1", "name": "node-1"})
    );
    assert_eq!(records[1]["threadId"], "thr_b");
    assert!(records[1].get("machine").is_none());
}

#[test]
fn repeated_links_share_one_record_and_code_or_images_add_none() {
    let prepared = send(
        "[A](goat-thread://v1/thr_a) [again](goat-thread://v1/thr_a) `[C](goat-thread://v1/thr_c)` ![D](goat-thread://v1/thr_d)",
        &[],
    );
    assert_eq!(prepared.context_record_count, 1);
    assert!(prepared.text.contains("`[C](goat-thread://v1/thr_c)`"));
    assert!(prepared.text.contains("![D](goat-thread://v1/thr_d)"));
}

#[test]
fn unsafe_thread_links_stay_text() {
    for href in [
        "goat-thread://v1/",
        "goat-thread://v1/..",
        "goat-thread://v1/a/b",
        "goat-thread://v1/a?b",
        "goat-thread://v2/thr_a",
    ] {
        let text = format!("[x]({href})");
        let prepared = send(&text, &[]);
        assert_eq!(prepared.text, text);
        assert_eq!(prepared.context_record_count, 0);
    }
}

#[test]
fn dotted_and_encoded_app_links_become_app_records() {
    // app_<hex> of com.apple.Safari, as desktop and iOS chips carry it (appContextId.ts).
    let hex: String = "com.apple.Safari"
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect();
    let prepared = send(
        &format!(
            "[Code](goat-context://v1/app/com.microsoft.VSCode) [Safari](goat-context://v1/capability/app_{hex}) [한글](goat-context://v1/app/kr.co.%ED%95%9C%EA%B8%80)"
        ),
        &[],
    );
    let records = records_of(&prepared);
    assert_eq!(records[0]["appBundleId"], "com.microsoft.VSCode");
    assert_eq!(records[0]["name"], "Code");
    assert_eq!(records[0]["mentionId"], "app_com_microsoft_VSCode");
    assert_eq!(records[1]["appBundleId"], "com.apple.Safari");
    assert_eq!(records[2]["appBundleId"], "kr.co.한글");
    assert!(
        prepared
            .text
            .starts_with("[@Code](app:com.microsoft.VSCode) [@Safari](app:com.apple.Safari)")
    );
}

#[test]
fn an_app_link_may_leave_a_path_unescaped() {
    let prepared = send("[Editor](goat-context://v1/app//opt/editor.desktop)", &[]);
    assert_eq!(
        records_of(&prepared)[0]["appBundleId"],
        "/opt/editor.desktop"
    );
}

#[test]
fn an_app_link_without_a_readable_id_stays_text() {
    let text = "[Gone](goat-context://v1/app/app_1) [Bad](goat-context://v1/app/%zz)";
    let prepared = send(text, &[]);
    assert_eq!(prepared.text, text);
    assert_eq!(prepared.context_record_count, 0);
}

#[test]
fn links_past_the_record_limit_stay_readable_without_an_error() {
    let text: String = (0..40)
        .map(|i| format!("[T{i}](goat-thread://v1/thr_{i}) "))
        .collect();
    let prepared = send(&text, &[]);
    assert_eq!(prepared.context_record_count, 32);
    assert!(prepared.text.contains("[Thread: T39](thread:thr_39)"));
}

#[test]
fn a_long_korean_title_is_still_a_link() {
    let title = "가".repeat(200);
    let prepared = send(&format!("[{title}](goat-thread://v1/thr_a)"), &[]);
    assert_eq!(records_of(&prepared)[0]["title"], title);
}

// ---- Mentions and triggers ----

#[test]
fn mention_queries_accept_thread_links() {
    for raw in [
        "goat-thread://v1/thr_a",
        "thread:goat-thread://v1/thr_a",
        "threads: t3-thread://v1/thr_a",
    ] {
        let parsed = parse_mention_query(raw);
        assert_eq!(parsed.prefix, Some(MentionPrefixKind::Thread), "{raw}");
        assert_eq!(parsed.query, "thr_a", "{raw}");
        assert_eq!(parsed.raw_query, raw);
    }
    assert!(!should_fetch_computer_use_targets("goat-thread://v1/thr_a"));
    let app = parse_mention_query("app:com.apple.Safari");
    assert_eq!(app.prefix, Some(MentionPrefixKind::App));
    assert_eq!(app.query, "com.apple.Safari");
}

#[test]
fn long_app_ids_and_thread_links_keep_the_trigger_open() {
    let app = mention_at_end("open @app:com.microsoft.VisualStudioCode.Insiders").unwrap();
    assert_eq!(app.mention_prefix, Some(MentionPrefixKind::App));
    assert_eq!(app.query, "com.microsoft.VisualStudioCode.Insiders");
    assert_eq!(app.range_start_utf16, 5);

    let link =
        mention_at_end("한글 (@goat-thread://v1/thr_0123456789abcdef0123456789abcdef").unwrap();
    assert_eq!(link.mention_prefix, Some(MentionPrefixKind::Thread));
    assert_eq!(link.query, "thr_0123456789abcdef0123456789abcdef");
    assert_eq!(link.range_start_utf16, 4);

    // Plain long tokens close as they do in both apps.
    assert_eq!(mention_at_end(&format!("@{}", "a".repeat(40))), None);
    assert_eq!(mention_at_end(&format!("@app:{}", "a".repeat(600))), None);
}

// ---- Turn cards ----

#[test]
fn an_async_task_result_gets_a_card() {
    let targets = collect_turn_thread_targets(&[tool_item(
        "goat_call",
        r#"{"path":"task.create","args":{"title":"Audit"}}"#,
        r#"{"status":"ok","value":{"started":{"childThreadId":"thr_c"},"taskId":"thr_c","childThreadId":"thr_c"}}"#,
    )]);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].thread_id, "thr_c");
    assert_eq!(targets[0].title.as_deref(), Some("Audit"));
    assert!(targets[0].is_subagent);
}

#[test]
fn each_created_thread_keeps_its_title() {
    let targets = collect_turn_thread_targets(&[tool_item(
        "goat_create_threads",
        r#"{"title":"Shared"}"#,
        r#"{"threads":[{"threadId":"a","title":"One"},{"threadId":"b"}]}"#,
    )]);
    assert_eq!(targets[0].title.as_deref(), Some("One"));
    assert_eq!(targets[1].title, None);
}

// ---- Scores ----

#[test]
fn scores_match_the_shared_search_ranking() {
    let score = |query: &str, text: &str| score_composer_text(query, text, &[], None, 0.0);
    assert_eq!(score("fix", "-fix"), Some(0.82)); // boundary at 1: 4 + 2 + 1 = 7
    assert_eq!(score("fix", "a-fix"), Some(0.62)); // boundary at 2: 4 + 4 + 2 = 10
    let far = "the quick brown fox jumps over";
    let near = |got: Option<f64>, want: f64| got.is_some_and(|g| (g - want).abs() < 1e-9);
    assert!(near(score("over", far), 0.29)); // boundary at 26: 4 + 52 + 26 = 82
    assert!(near(score("ver", far), 0.25)); // contains at 27: 10 + 54 + 27 = 91, at the floor
    assert!(near(score("ac", "abc"), 0.475)); // fuzzy: gap 1 * 3 + span 1 + length 1 = 5
}

#[test]
fn decomposed_hangul_matches_composed_text() {
    let decomposed = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt"; // 한글.txt as macOS names it
    assert_eq!(
        score_composer_text("한글", decomposed, &[], None, 0.0),
        Some(0.92)
    );
    assert_eq!(
        score_composer_text("ㅎㄱ", decomposed, &[], None, 0.0),
        Some(0.84)
    );
}

#[test]
fn fold_keeps_subagents_out_of_every_list() {
    let owner = base_fold_node("owner", "local", 10);
    let mut sub = base_fold_node("sub", "local", 9);
    sub.classification.parent_thread_id = Some("owner".to_owned());
    sub.classification.lineage_relationship = Some("subagent".to_owned());
    sub.is_running = true;
    let fold = fold_nested_thread_tree(&[owner, sub], ThreadFoldOptions::default());
    assert_eq!(fold.root_scoped_ids, vec!["local:owner"]);
    assert!(fold.nested_children.is_empty());
    assert!(fold.summaries.is_empty());
    assert_eq!(fold.hidden_subagent_ids, vec!["local:sub"]);
}
// ---- New API: link options and serializers ----

const MINTED: &str = "thr_0123456789abcdef0123456789abcdef";

#[test]
fn a_thread_link_never_picks_another_machines_thread() {
    let on = |mention: &str, node: Option<&str>, title: &str| ComposerContextRecordInput {
        machine_node_id: node.map(str::to_owned),
        machine_name: node.map(|n| format!("Name of {n}")),
        ..thread_record(mention, "thr_a", title)
    };
    let both = [
        on("m1", Some("node-1"), "One"),
        on("m2", Some("node-2"), "Two"),
    ];

    let named = send("[x](goat-thread://v1/goat2-remote:node-2:thr_a)", &both);
    assert_eq!(named.text, "[Thread: Two](thread:node-2:thr_a)");
    assert_eq!(named.remote_thread_machine_names, vec!["Name of node-2"]);
    assert_eq!(named.stripped_record_count, 1);

    // The link names no machine and two hold the id.
    let ambiguous = "[x](goat-thread://v1/thr_a)";
    let prepared = send(ambiguous, &both);
    assert_eq!(prepared.text, ambiguous);
    assert_eq!(prepared.context_record_count, 0);

    // The thread on the timeline's own machine wins over a remote one.
    let with_local = [both[0].clone(), on("m3", None, "Here")];
    assert_eq!(
        send(ambiguous, &with_local).text,
        "[Thread: Here](thread:thr_a)"
    );

    // A machine none of the records name gets a record of its own.
    let third = send("[x](goat-thread://v1/goat2-remote:node-3:thr_a)", &both);
    assert_eq!(third.text, "[Thread: x](thread:node-3:thr_a)");

    // A machine id the wire refuses must not turn into a local thread.
    let bad = "[x](goat-thread://v1/goat2-remote:bad%20node:thr_a)";
    assert_eq!(send(bad, &[]).text, bad);
}

#[test]
fn escaped_thread_ids_match_records_and_keep_their_own_escapes() {
    let record = thread_record("m", "goat2-remote:node-1:thr_a", "Scoped");
    let prepared = send(
        "[x](goat-thread://v1/goat2-remote%3Anode-1%3Athr_a)",
        &[record],
    );
    assert_eq!(prepared.text, "[Thread: Scoped](thread:node-1:thr_a)");
    let derived = send(
        "[x](goat-thread://v1/env%3A%3Agoat2-remote%3Anode-1%3Athr_a)",
        &[],
    );
    assert_eq!(derived.text, "[Thread: x](thread:node-1:thr_a)");
    let own = send("[x](goat-thread://v1/thr%5Fa)", &[]);
    assert_eq!(records_of(&own)[0]["threadId"], "thr%5Fa");
}

#[test]
fn context_links_name_a_thread_only_by_a_minted_id() {
    let uuid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let fork = "thr_fork_0123456789abcdef01234567";
    let imported = "goat1-0123456789abcdef0123456789abcdef";
    let channel = "thr_slack_unlinked_0123456789abcdef";
    for id in [MINTED, uuid, fork, imported, channel] {
        let prepared = send(&format!("[T](goat-context://v1/thread/thread_{id})"), &[]);
        assert_eq!(records_of(&prepared)[0]["threadId"], id);
        assert_eq!(
            records_of(&prepared)[0]["mentionId"],
            format!("thread_{id}")
        );
    }
    for id in [
        "thread_1",
        "thread_goat2-remote_node_thr_a",
        "thread_env-thr-a-0123456789abcdef",
        "thread_thr_fork_0123",
        "thread_thr_0123456789abcdef0123456789abcdef_2",
        "thread_goat1-0123",
        "thr_1",
    ] {
        let text = format!("[T](goat-context://v1/thread/{id})");
        assert_eq!(send(&text, &[]).text, text);
    }
}

#[test]
fn send_options_keep_links_and_leave_out_the_target_machine() {
    let text = "[T](goat-thread://v1/goat2-remote:node-1:thr_a)";
    let prepared = prepare_composer_message_for_send(
        ComposerSendPath::StartThread,
        text,
        &[],
        ComposerSendSerializeOptions {
            keep_thread_links: true,
            target_environment_id: Some("node-1".to_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(prepared.text, text);
    assert_eq!(
        records_of(&prepared),
        serde_json::json!([{"kind": "thread", "mentionId": "thread_thr_a", "threadId": "thr_a", "title": "T"}])
    );
    assert!(!prepared.has_remote_thread_context);

    // The caller's record of that thread is the same thread, although it names no machine.
    let mut record = thread_record("m", "thr_a", "Known");
    record.always_attach = true;
    let known = prepare_composer_message_for_send(
        ComposerSendPath::SendInput,
        text,
        &[record],
        ComposerSendSerializeOptions {
            target_environment_id: Some("node-1".to_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(known.context_record_count, 1);
    assert_eq!(known.text, "[Thread: Known](thread:thr_a)");

    // Hosts without structured records get the same threads and apps in the envelope.
    let inline = prepare_composer_message_for_send(
        ComposerSendPath::StartThread,
        "[T](goat-thread://v1/thr_a) [S](goat-context://v1/app/com.apple.Safari)",
        &[],
        ComposerSendSerializeOptions {
            structured_records: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(inline.context_records_json, "[]");
    assert!(inline.text.contains("threadId: thr_a"));
    assert!(inline.text.contains("appId: com.apple.Safari"));
}

#[test]
fn written_links_read_back_as_the_same_target() {
    for id in [MINTED, "thr_(b)", "goat2-remote:node-1:thr_a"] {
        let link = serialize_composer_thread_link("Fix [the]\nbuild", id).unwrap();
        assert!(link.starts_with("[Fix the build]("), "{link}");
        let records = records_of(&send(&link, &[]));
        assert_eq!(records[0]["threadId"], id.rsplit(':').next().unwrap());
    }
    assert_eq!(serialize_composer_thread_link("x", ""), None);
    assert_eq!(serialize_composer_thread_link("x", "a/b"), None);
    assert_eq!(serialize_composer_thread_link("x", "a>b"), None);

    assert_eq!(
        serialize_composer_app_link("Safari", "com.apple.Safari").unwrap(),
        "[Safari](goat-context://v1/app/com.apple.Safari)"
    );
    for id in [
        "firefox",
        "C:\\Program Files (x86)\\App\\app.exe",
        "app_0a",
        "kr.co.한글",
    ] {
        let link = serialize_composer_app_link("App", id).unwrap();
        let prepared = send(&link, &[]);
        assert_eq!(records_of(&prepared)[0]["appBundleId"], id);
        assert!(prepared.text.starts_with("[@App](app:"));
    }
    assert_eq!(serialize_composer_app_link("x", " "), None);
    assert_eq!(serialize_composer_app_link("x", "a\u{7}b"), None);
}

// ---- New API: turn card labels ----

#[test]
fn cards_carry_the_model_and_provider_of_calls() {
    let labels = |tool: &str, input: &str, output: &str| {
        collect_turn_thread_targets(&[tool_item(tool, input, output)])
            .into_iter()
            .map(|t| (t.model_label, t.provider_label))
            .collect::<Vec<_>>()
    };
    let pair = |m: &str, p: &str| (Some(m.to_owned()), Some(p.to_owned()));

    // What actually ran wins over what was asked for.
    assert_eq!(
        labels(
            "task.create",
            r#"{"target":{"model":"asked","providerInstanceId":"asked"}}"#,
            r#"{"childThreadId":"a","started":{"childThreadId":"a","model":"ran","providerInstanceId":"codex"}}"#
        ),
        vec![pair("ran", "codex")]
    );
    assert_eq!(
        labels(
            "goat_call",
            r#"{"path":"thread.launch","args":"{\"modelSelection\":{\"instanceId\":\"claudeAgent\",\"model\":\"opus\"}}"}"#,
            r#"{"threadId":"a"}"#
        ),
        vec![pair("opus", "claudeAgent")]
    );
    assert_eq!(
        labels(
            "thread.launch",
            r#"{"model":"m","provider":"codex"}"#,
            r#"{"threadId":"a"}"#
        ),
        vec![pair("m", "codex")]
    );
    // Rows take their own request, and the shared one when rows were dropped.
    let input = r#"{"model":"shared","threads":[{"modelSelection":{"model":"m1","instanceId":"p1"}},{"title":"b"}]}"#;
    assert_eq!(
        labels(
            "create_threads",
            input,
            r#"{"threads":[{"threadId":"a"},{"threadId":"b"}]}"#
        ),
        vec![pair("m1", "p1"), (Some("shared".to_owned()), None)]
    );
    assert_eq!(
        labels("create_threads", input, r#"{"threads":[{"threadId":"b"}]}"#),
        vec![(Some("shared".to_owned()), None)]
    );
}

fn created(node: Option<&str>, name: Option<&str>) -> TurnThreadItemInput {
    TurnThreadItemInput {
        run_id: Some("run".to_owned()),
        item_id: "created".to_owned(),
        item_type: "thread_created".to_owned(),
        target_thread_id: Some("thr_a".to_owned()),
        title: Some("Worker".to_owned()),
        target_model: Some("sonnet".to_owned()),
        target_provider_instance_id: Some("codex".to_owned()),
        target_machine_node_id: node.map(str::to_owned),
        target_machine_name: name.map(str::to_owned),
        launched_via: Some("delegate_task".to_owned()),
        ..Default::default()
    }
}

#[test]
fn created_threads_carry_their_labels_and_machine_through_a_merge() {
    let remote = collect_turn_thread_targets(&[created(Some("node-1"), Some("Studio"))]);
    assert_eq!(remote[0].model_label.as_deref(), Some("sonnet"));
    assert_eq!(remote[0].provider_label.as_deref(), Some("codex"));
    assert_eq!(remote[0].host.as_deref(), Some("Studio"));
    assert_eq!(remote[0].node_id.as_deref(), Some("node-1"));
    assert!(remote[0].placed && remote[0].is_subagent);

    let local = collect_turn_thread_targets(&[created(None, None)]);
    assert!(!local[0].placed);

    // The launch call names the same machine by another label, or none at all (ssh): still one card.
    for output in [
        r#"{"threadId":"thr_a","peerNodeId":"node-1","host":"studio.local"}"#,
        r#"{"threadId":"thr_a","host":"studio.local"}"#,
    ] {
        let call = tool_item("ssh.thread_launch", r#"{"model":"asked"}"#, output);
        for items in [
            [call.clone(), created(Some("node-1"), Some("Studio"))],
            [created(Some("node-1"), Some("Studio")), call.clone()],
        ] {
            let cards = collect_turn_thread_targets(&items);
            assert_eq!(cards.len(), 1, "{output}");
            assert_eq!(cards[0].node_id.as_deref(), Some("node-1"));
            assert!(cards[0].model_label.is_some());
        }
    }
}

#[test]
fn task_ids_stand_in_only_for_new_local_tasks() {
    let ids = |input: &str, output: &str| {
        let mut item = tool_item("task.create", input, output);
        item.output_omitted = true;
        collect_turn_thread_targets(&[item])
            .into_iter()
            .map(|t| t.thread_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("{}", r#"{"taskId":"thr_t"}"#), vec!["thr_t"]);
    assert!(ids(r#"{"continueFrom":"thr_0"}"#, r#"{"taskId":"thr_t"}"#).is_empty());
    assert!(ids("{}", r#"{"taskId":"thr_t","peerNodeId":"n"}"#).is_empty());

    for tool in [
        "thread.start",
        "goat_thread_start",
        "goat-thr_x_goat_thread_start",
    ] {
        let started = r#"{"started":{"childThreadId":"thr_c","title":"Child"}}"#;
        let cards = collect_turn_thread_targets(&[tool_item(tool, "{}", started)]);
        assert_eq!(cards[0].thread_id, "thr_c", "{tool}");
        assert_eq!(cards[0].title.as_deref(), Some("Child"));
        assert!(cards[0].is_subagent);
    }
}

#[test]
fn unplaced_mentions_keep_the_machine_either_names() {
    let omitted = |output: &str| {
        let mut item = tool_item("thread.launch", "{}", output);
        item.output_omitted = true;
        item
    };
    let bare = omitted(r#"{"threadId":"a"}"#);
    let named = omitted(r#"{"threadId":"a","peerNodeId":"n1","host":"One"}"#);
    let other = omitted(r#"{"threadId":"a","peerNodeId":"n2","host":"Two"}"#);
    let merged = collect_turn_thread_targets(&[bare, named.clone()]);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].host.as_deref(), Some("One"));
    assert!(!merged[0].placed);
    assert_eq!(collect_turn_thread_targets(&[named, other]).len(), 2);

    // A send the result gives no host for is still on the machine the call named.
    let send_call = tool_item(
        "thread.send",
        r#"{"host":"Studio","threadId":"a"}"#,
        r#"{"threadId":"a"}"#,
    );
    assert_eq!(
        collect_turn_thread_targets(&[send_call])[0].host.as_deref(),
        Some("Studio")
    );
}

// ---- New API: launch fold ----

fn launched(id: &str, by: &str, updated_at_ms: i64) -> ThreadFoldNodeInput {
    let mut node = base_fold_node(id, "local", updated_at_ms);
    node.classification.launched_by_kind = Some("launch".to_owned());
    node.classification.launched_by_thread_id = Some(by.to_owned());
    node
}

fn unfolded(parent: &str, total: u32, running: u32, attention: u32) -> LaunchUnfoldedSummary {
    LaunchUnfoldedSummary {
        parent_scoped_id: format!("local:{parent}"),
        total,
        running,
        attention,
    }
}

#[test]
fn fold_counts_children_that_keep_their_own_row() {
    let owner = base_fold_node("owner", "local", 100);
    let folded = launched("folded", "owner", 90);
    let mut pinned = launched("pinned", "owner", 80);
    pinned.classification.is_pinned = true;
    pinned.is_running = true;
    let mut detached = launched("detached", "owner", 70);
    detached.classification.organized_parent_mode = OrganizedParentMode::Detached;
    detached.has_pending_input = true;
    // Launched by a hidden subagent: counted for the row that stands in for it.
    let mut hidden = base_fold_node("hidden", "local", 60);
    hidden.classification.parent_thread_id = Some("owner".to_owned());
    let mut via_hidden = launched("via-hidden", "hidden", 50);
    via_hidden.classification.is_pinned = true;

    let fold = fold_nested_thread_tree(
        &[owner, folded, pinned, detached, hidden, via_hidden],
        ThreadFoldOptions::default(),
    );
    assert_eq!(
        fold.root_scoped_ids,
        vec![
            "local:owner",
            "local:pinned",
            "local:detached",
            "local:via-hidden"
        ]
    );
    assert_eq!(fold.unfolded_by_parent, vec![unfolded("owner", 3, 1, 1)]);
    assert!(fold.unfolded_escaped_by_parent.is_empty());
    assert!(fold.escaped_children.is_empty());

    // The host counts all four launches; the group shows the one that is folded.
    let host = HostChildCounts {
        total: 4,
        running: 1,
        needs_you: 1,
    };
    let group =
        summarize_mixed_fold_with_unfolded(&fold.summaries[0], host, &fold.unfolded_by_parent[0]);
    assert_eq!(group.summary_text, "1 thread");
    let stale = summarize_mixed_fold_with_unfolded(
        &fold.summaries[0],
        HostChildCounts::default(),
        &fold.unfolded_by_parent[0],
    );
    assert_eq!(stale.total_count, 1);
}

#[test]
fn fold_reports_children_that_escape_a_snoozed_or_settled_parent() {
    let mut snoozed = base_fold_node("snoozed", "local", 100);
    snoozed.is_snoozed = true;
    let mut running = launched("running", "snoozed", 90);
    running.is_running = true;
    let quiet = launched("quiet", "snoozed", 80);
    let mut settled = base_fold_node("settled", "local", 70);
    settled.is_settled = true;
    let done = launched("done", "settled", 60);

    let fold = fold_nested_thread_tree(
        &[snoozed, running, quiet, settled, done],
        ThreadFoldOptions::default(),
    );
    assert_eq!(fold.nested_children.len(), 1);
    assert_eq!(fold.nested_children[0].scoped_id, "local:quiet");
    let escaped = |id: &str, parent: &str, state, lift| EscapedLaunchChild {
        scoped_id: format!("local:{id}"),
        parent_scoped_id: format!("local:{parent}"),
        kind: ThreadChildKind::LaunchedSubthread,
        state,
        lift,
    };
    assert_eq!(
        fold.escaped_children,
        vec![
            escaped(
                "running",
                "snoozed",
                LaunchChildState::Working,
                Some(LaunchLift::Working)
            ),
            escaped("done", "settled", LaunchChildState::Finished, None),
        ]
    );
    let counts = vec![unfolded("settled", 1, 0, 0), unfolded("snoozed", 1, 1, 0)];
    assert_eq!(fold.unfolded_escaped_by_parent, counts);
    assert_eq!(fold.unfolded_by_parent, counts);
}

#[test]
fn threads_on_a_launch_loop_are_unfolded_but_not_escaped() {
    let fold = fold_nested_thread_tree(
        &[launched("a", "b", 2), launched("b", "a", 1)],
        ThreadFoldOptions::default(),
    );
    assert_eq!(fold.root_scoped_ids.len(), 2);
    assert!(fold.escaped_children.is_empty());
    assert_eq!(
        fold.unfolded_by_parent,
        vec![unfolded("a", 1, 0, 0), unfolded("b", 1, 0, 0)]
    );
}

// ---- New API: weighted fields and ranking ----

fn field(text: &str, weight: f64) -> WeightedSearchField {
    WeightedSearchField {
        text: text.to_owned(),
        weight,
    }
}

#[test]
fn every_weighted_field_can_match() {
    let score = |query: &str, secondary: &[WeightedSearchField]| {
        score_composer_fields(query, "Thread", &["alias".to_owned()], secondary)
    };
    let fields = [field("goat repo", 0.6), field("Mac Studio", 0.5)];
    assert_eq!(score("goat", &fields), Some(0.92 * 0.6));
    assert_eq!(score("mac", &fields), Some(0.92 * 0.5));
    assert_eq!(score("alias", &fields), Some(0.96));
    // Words may match in different fields.
    assert_eq!(
        score("goat mac", &fields),
        Some((0.92 * 0.6 + 0.92 * 0.5) / 2.0 * 0.94)
    );
    assert_eq!(score("goat zzz", &fields), None);
    assert_eq!(score("  ", &fields), Some(0.5));
    // The best field counts, in any order.
    assert_eq!(
        score("mac", &[field("Mac", 0.2), field("Mac", 0.7)]),
        Some(0.7)
    );
    for weight in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(score("mac", &[field("Mac", weight)]), None);
    }
}

#[test]
fn ranking_orders_by_match_then_prior_then_sort_key() {
    let row = |id: &str, primary: &str, prior: f64, sort_key: Option<&str>| ComposerRankCandidate {
        id: id.to_owned(),
        primary: primary.to_owned(),
        aliases: Vec::new(),
        secondary: vec![field("shared words", 0.5)],
        prior,
        sort_key: sort_key.map(str::to_owned),
    };
    let ranked = rank_composer_candidates(
        "goat",
        &[
            row("prefix", "goat two", 6.0, None),
            row("none", "zebra", 30.0, None),
            row("exact", "goat", 1.0, None),
            row("tie-b", "goat x", 6.0, Some("b")),
            row("tie-a", "goat y", 6.0, Some("a")),
            row("odd", "goat z", f64::NAN, None),
        ],
    );
    let order: Vec<(&str, u32)> = ranked.iter().map(|r| (r.id.as_str(), r.index)).collect();
    assert_eq!(
        order,
        vec![
            ("exact", 2),
            ("tie-a", 4),
            ("tie-b", 3),
            ("prefix", 0),
            ("odd", 5)
        ]
    );
    assert_eq!(ranked[0].score, 101.0);
}

#[test]
fn latin_marks_fold_to_their_letters() {
    for (query, text) in [
        ("lodz", "Lódz\u{0301}"),
        ("cesky", "Český"),
        ("istanbul", "İstanbul"),
    ] {
        assert_eq!(score_composer_fields(query, text, &[], &[]), Some(1.0));
    }
}

// ---- Bot cross-thread cards ----

#[test]
fn send_cards_name_the_bot_and_preview_from_the_row_or_the_result() {
    let row = r#"{"threadId":"thr_b","messageId":"in_1","threads":[{"threadId":"thr_b","messageId":"in_1","title":"GOAT","threadKind":"bot","botId":"bot_1","botName":"GOAT","messagePreview":"Ship it"}]}"#;
    let result = r#"{"status":"ok","value":{"threadId":"thr_b","inputId":"in_1","title":"GOAT","targetKind":"bot","targetBotId":"bot_1","targetBotName":"GOAT","messagePreview":"Ship it"}}"#;
    for (output, omitted) in [(row, true), (result, false)] {
        let mut item = tool_item("goat_call", r#"{"path":"thread.send"}"#, output);
        item.output_omitted = omitted;
        let cards = collect_turn_thread_targets(&[item]);
        assert_eq!(cards.len(), 1, "{output}");
        assert_eq!(cards[0].via, TurnThreadCardVia::Send);
        assert_eq!(cards[0].target_bot_id.as_deref(), Some("bot_1"));
        assert_eq!(cards[0].target_bot_name.as_deref(), Some("GOAT"));
        assert!(cards[0].target_is_bot);
        assert_eq!(cards[0].message_preview.as_deref(), Some("Ship it"));
        assert_eq!(cards[0].placed, !omitted);
    }
}

#[test]
fn a_thread_a_bot_only_started_is_not_a_bot() {
    let output = r#"{"threadId":"thr_w","threads":[{"threadId":"thr_w","threadKind":"worker","botId":"bot_1","botName":"GOAT"}]}"#;
    let cards = collect_turn_thread_targets(&[tool_item("thread.send", "{}", output)]);
    assert!(!cards[0].target_is_bot);
    assert_eq!(cards[0].target_bot_id, None);
    assert_eq!(cards[0].target_bot_name, None);
}

#[test]
fn send_previews_prefer_the_hosts_and_fall_back_to_the_call() {
    let preview = |input: &str, output: &str| {
        collect_turn_thread_targets(&[tool_item("thread.send", input, output)])[0]
            .message_preview
            .clone()
    };
    let older = r#"{"threadId":"a"}"#;
    assert_eq!(
        preview(r#"{"text":"one\n two"}"#, older).as_deref(),
        Some("one two")
    );
    assert_eq!(
        preview(r#"{"message":"alias"}"#, older).as_deref(),
        Some("alias")
    );
    assert_eq!(preview("{}", older), None);
    assert_eq!(
        preview(
            r#"{"text":"key hunter2"}"#,
            r#"{"threadId":"a","messagePreview":"key [REDACTED]"}"#
        )
        .as_deref(),
        Some("key [REDACTED]")
    );
    let long = format!(r#"{{"text":"{}"}}"#, "한글🐐 ".repeat(200));
    let cut = preview(&long, older).unwrap();
    assert!(cut.chars().count() <= goat2_contracts::MESSAGE_PREVIEW_MAX_CHARS);
    assert!(cut.ends_with('…'));

    // Two messages to one thread are one card with the later text. A launch has no preview.
    let send = |text: &str| {
        tool_item(
            "thread.send",
            "{}",
            &format!(r#"{{"threadId":"a","messagePreview":"{text}"}}"#),
        )
    };
    let cards = collect_turn_thread_targets(&[send("first"), send("second")]);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].message_preview.as_deref(), Some("second"));
    let launch = tool_item("thread.launch", r#"{"text":"brief"}"#, older);
    assert_eq!(
        collect_turn_thread_targets(&[launch])[0].message_preview,
        None
    );
}

#[test]
fn a_thread_mention_picked_as_a_bot_keeps_the_bot() {
    let text = "Ask [GOAT](goat-context://v1/thread/thread_1)";
    let mut record = thread_record("thread_1", "thr_bot", "GOAT");
    record.bot_id = Some("bot_1".to_owned());
    record.bot_name = Some("GOAT".to_owned());
    let wire = records_of(&send(text, &[record]));
    assert_eq!(wire[0]["kind"], "thread");
    assert_eq!(wire[0]["botId"], "bot_1");
    assert_eq!(wire[0]["botName"], "GOAT");
    let plain = records_of(&send(text, &[thread_record("thread_1", "thr_bot", "GOAT")]));
    assert_eq!(plain[0].get("botId"), None);
}
