//! Wave 21-R R2 regressions reachable through the Wave 20-R API: thread links, dotted app ids, turn card ids and
//! titles, and search scores. The tests that keep something as text or out of a list guard what already held.

use super::context_serializer::derived_input;
use super::tests::base_fold_node;
use super::*;

fn thread_record(mention_id: &str, thread_id: &str, title: &str) -> ComposerContextRecordInput {
    let kind = ComposerContextRecordKind::Thread;
    ComposerContextRecordInput {
        label: Some(title.to_owned()),
        ..derived_input(kind, thread_id.to_owned(), mention_id.to_owned())
    }
}

pub(super) fn send_on(
    path: ComposerSendPath,
    text: &str,
    records: &[ComposerContextRecordInput],
) -> PreparedComposerMessage {
    prepare_composer_message_for_send(path, text, records, Default::default()).unwrap()
}

pub(super) fn send(text: &str, records: &[ComposerContextRecordInput]) -> PreparedComposerMessage {
    send_on(ComposerSendPath::SendInput, text, records)
}

fn records_of(prepared: &PreparedComposerMessage) -> serde_json::Value {
    serde_json::from_str(&prepared.context_records_json).unwrap()
}

pub(super) fn tool_item(tool: &str, input: &str, output: &str) -> TurnThreadItemInput {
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

pub(super) fn mention_at_end(text: &str) -> Option<ComposerTriggerMatch> {
    detect_composer_trigger(
        text,
        text.encode_utf16().count() as u32,
        ComposerSurface::Thread,
    )
}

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

pub(super) fn record(
    kind: ComposerContextRecordKind,
    id: &str,
    label: &str,
) -> ComposerContextRecordInput {
    ComposerContextRecordInput {
        kind,
        ..thread_record("m1", id, label)
    }
}

#[test]
fn every_kind_reads_back_from_json_and_from_its_reference() {
    use ComposerContextRecordKind::{App, Bot, Tab, Thread, Window};
    let window = ComposerContextRecordInput {
        secondary_id: Some("com.a(b)".to_owned()),
        secondary_label: Some("편집기 [1]".to_owned()),
        ..record(Window, "w:42", "메모 · 초안")
    };
    let remote = ComposerContextRecordInput {
        machine_node_id: Some("node-1".to_owned()),
        machine_name: Some("서재 Mac 🚀".to_owned()),
        bot_id: Some("bot_1".to_owned()),
        bot_name: Some("셔플".to_owned()),
        ..record(Thread, "thr_a", "C:\\x [\\_] 🚀")
    };
    let tab = ComposerContextRecordInput {
        url: Some("https://e.x/a (1)?q=한".to_owned()),
        secondary_id: Some("env".to_owned()),
        browser_instance_id: Some("b1".to_owned()),
        ..record(Tab, "t1", "Docs `v2`")
    };
    let rows = [
        (
            window,
            "[@편집기 &#91;1&#93; · 메모 · 초안](app:com.a%28b%29:w%3A42)",
        ),
        (
            remote,
            "[Bot: C:\\\\x &#91;\\\\_&#93; 🚀](thread:node-1:thr_a)",
        ),
        (
            record(App, "/opt/에디터", "에디터"),
            "[@에디터](app:%2Fopt%2F%EC%97%90%EB%94%94%ED%84%B0)",
        ),
        (tab, "[Docs 'v2'](https://e.x/a%20%281%29?q=한)"),
        (bot_recipient_context_record("bot_1", "셔플"), "@셔플"),
    ];
    for (row, reference) in rows {
        let json = encode_context_records(std::slice::from_ref(&row)).unwrap();
        assert_eq!(validate_context_records(&json), Ok(1), "{json}");
        assert_eq!(
            decode_context_records(&json).unwrap(),
            std::slice::from_ref(&row)
        );
        assert_eq!(format_context_reference(&row).unwrap(), reference);
        if row.kind != Bot {
            let by_id = send("[x](goat-context://v1/app/m1)", std::slice::from_ref(&row));
            assert_eq!(
                (by_id.text.as_str(), by_id.context_records_json),
                (reference, json)
            );
        }
        if matches!(row.kind, Tab | Bot) {
            continue;
        }
        let read = context_draft_links(reference).remove(0).record.unwrap();
        assert_eq!((read.kind, &read.primary_id), (row.kind, &row.primary_id));
        assert_eq!(
            (&read.label, &read.secondary_label),
            (&row.label, &row.secondary_label)
        );
        assert_eq!(
            (&read.secondary_id, &read.machine_node_id),
            (&row.secondary_id, &row.machine_node_id)
        );
        let sent = send(reference, &[]);
        assert_eq!(
            (sent.text.as_str(), sent.context_record_count),
            (reference, 1)
        );
        assert_eq!(send(reference, &[row]).text, reference);
    }
}

#[test]
fn record_lists_reject_or_drop_what_the_host_refuses() {
    let app = |i: usize| format!(r#"{{"kind":"app","mentionId":"m{i}","appBundleId":"a{i}"}}"#);
    let bot = r#"{"kind":"bot","mentionId":"b","botId":"1"}"#;
    let list = |rows: &[String]| format!("[{}]", rows.join(","));
    let many = list(&(0..33).map(app).collect::<Vec<_>>());
    let too_many = ComposerContextError::TooManyRecords { count: 33, max: 32 };
    assert_eq!(validate_context_records(&many), Err(too_many));
    assert_eq!(decode_context_records(&many).unwrap().len(), 32);
    let bots = list(&[bot.to_owned(), bot.replace("1", "2")]);
    assert_eq!(
        validate_context_records(&bots),
        Err(ComposerContextError::MultipleBotTargets)
    );
    assert_eq!(
        validate_context_records(&list(&[bot.to_owned(), app(0)])),
        Ok(2)
    );
    let shared = list(&[bot.replace("\"b\"", "\"m0\""), app(0)]);
    assert_eq!(validate_context_records(&shared), Ok(2));
    for bad in [
        r#"{"kind":"bot","mentionId":"m","botId":" "}"#,
        r#"{"kind":"terminal","mentionId":"m"}"#,
        r#"{"kind":"app","mentionId":"m"}"#,
        r#"{"kind":"app","mentionId":"m","appBundleId":" "}"#,
        r#"{"kind":"thread","mentionId":"m","threadId":"t","machine":{"nodeId":"no de","name":"N"}}"#,
    ] {
        assert!(
            validate_context_records(&list(&[bad.to_owned()])).is_err(),
            "{bad}"
        );
        let kept = decode_context_records(&list(&[bad.to_owned(), app(1)])).unwrap();
        assert_eq!(kept.len(), 1, "{bad}");
    }
    for text in ["", "{}", "[1", "null"] {
        assert!(decode_context_records(text).is_err(), "{text}");
    }
}

#[test]
fn sent_text_follows_the_rules_both_phones_had() {
    use ComposerContextRecordKind::{App, Tab};
    let bad_node = ComposerContextRecordInput {
        machine_node_id: Some("no\nde".to_owned()),
        ..thread_record("t", "thr_a", "T")
    };
    let safari = record(App, "com.apple.Safari", "Safari");
    let kept = |text: &'static str| (text, None, text, 0);
    let rows = [
        (
            "[E](goat-context://v1/app//opt/e.app)",
            None,
            "[@E](app:%2Fopt%2Fe.app)",
            1,
        ),
        (
            "[`fix` it](goat-thread://v1/thr_a)",
            None,
            "[Thread: 'fix' it](thread:thr_a)",
            1,
        ),
        (
            "[Bot: Ops](thread:thr_a)",
            None,
            "[Bot: Ops](thread:thr_a)",
            1,
        ),
        (
            "[x](goat-thread://v1/thr_a)",
            Some(bad_node),
            "[x](goat-thread://v1/thr_a)",
            0,
        ),
        (
            "[@Safari](goat-context://v1/app/com.apple.Safari)",
            None,
            "[@Safari](app:com.apple.Safari)",
            1,
        ),
        ("[Docs](goat-context://v1/tab/m1)", None, "Docs", 0),
        (
            "[Docs](goat-context://v1/tab/m1)",
            Some(record(Tab, "t1", " ")),
            "Docs",
            1,
        ),
        (
            "[L](goat-context://v1/window/m1)",
            Some(record(App, &"가".repeat(3000), "L")),
            "[L](goat-context://v1/window/m1)",
            0,
        ),
        kept("[a](thread:thr_a) [b](app:com.b)"),
        kept("[@L](app:https://e.x) [@M](app:a:)"),
        kept("[Thread: x](thread:a%2Fb) [Thread: y](thread:n%20o:c)"),
        kept("`[@S](app:s)` [@x ` y](app:s) `"),
    ];
    for (text, known, expected, count) in rows {
        let sent = send(text, known.as_slice());
        assert_eq!(
            (sent.text.as_str(), sent.context_record_count),
            (expected, count)
        );
    }

    let mut other = safari.clone();
    other.mention_id = "m2".to_owned();
    let twice = "[a](goat-context://v1/app/m1) [b](goat-context://v1/app/m2)";
    assert_eq!(send(twice, &[safari, other]).context_record_count, 1);

    let gone =
        "[A](goat-context://v1/app/app_1) [B](goat-context://v1/x/%zz) [C](goat-context://v2)";
    assert_eq!(
        send_on(ComposerSendPath::StartThread, gone, &[]).text,
        "A B C"
    );
    assert_eq!(send(gone, &[]).text, gone);

    // The recipient of a bot message stays when the limit drops other records.
    let mut full: Vec<_> = (0..40)
        .map(|i| record(App, &format!("a{i}"), "A"))
        .collect();
    full.push(bot_recipient_context_record("bot_1", "Ops"));
    full.iter_mut().for_each(|r| r.always_attach = true);
    let sent = send_on(ComposerSendPath::GoatBotSend, "hi", &full);
    assert_eq!(
        (sent.context_record_count, sent.bot_target_id.as_deref()),
        (32, Some("bot_1"))
    );
    assert!(sent.context_records_json.contains(r#""kind":"bot""#));
    assert_eq!(sent.stripped_record_count, 9);

    let once = send("[go](capability:browser) 한글", &[]).text;
    assert_eq!(send(&once, &[]).text, once);
    let block = "<goat_context version=\"1\">\n<context kind=\"bot\" id=\"b\">\nx\n</context>\n</goat_context>";
    let joined = send(&format!("[@Phone](capability:phone)\n\n{block}"), &[]).text;
    assert_eq!(joined.matches("<goat_context").count(), 1);
    assert!(joined.contains("id=\"b\"") && joined.contains("id=\"capability_phone\""));
}

#[test]
fn draft_helpers_count_utf16_and_leave_quoted_text_alone() {
    let text = "🚀 `코드` [@Phone](capability:phone) [창](goat-context://v1/thread/thread_1)";
    assert_eq!(closed_code_ranges_utf16(text), [(3, 7)]);
    let links = context_draft_links(text);
    assert_eq!(
        (links[0].range_start_utf16, links[0].range_end_utf16),
        (8, 34)
    );
    assert_eq!(links[0].capability, Some(ComposerCapabilityKind::Phone));
    assert_eq!(links[1].record.as_ref().unwrap().mention_id, "thread_1");
    assert_eq!(context_plain_text(text), "🚀 `코드` @Phone 창");

    let apps = ["Code", "Code Insiders"].map(|n| record(ComposerContextRecordKind::App, n, n));
    let plain = "@code insiders와 @Code에서 (@BROWSER) `@phone` [a @phone](http://x) a@phone !@phone @browser.com @phones";
    assert_eq!(
        link_plain_mentions(plain, &apps),
        "[@Code Insiders](app:Code%20Insiders)와 [@Code](app:Code)에서 ([@Browser](capability:browser)) `@phone` [a @phone](http://x) a@phone !@phone @browser.com @phones"
    );

    assert_eq!(context_mention_id("tab", "t_1"), "tab_t_1");
    assert_ne!(
        context_mention_id("tab", "탭/1"),
        context_mention_id("tab", "창/1")
    );
    let id = context_mention_id("tab", &"가".repeat(500));
    let link = serialize_composer_tab_link("[a]", &id).unwrap();
    assert_eq!(context_draft_links(&link)[0].label, "[a]");
    assert_eq!(serialize_composer_tab_link("a", "b c"), None);

    let app = app_context_id("com.apple.Safari").unwrap();
    assert_eq!(
        app_id_of_context_id(&app).as_deref(),
        Some("com.apple.Safari")
    );
    assert_eq!(app_context_id(&"a".repeat(62)), None);
}
