//! The facade of messages between threads, called as the native apps call it. The rules themselves are held by
//! crates/goat2-client-core/tests/cross_thread_golden.rs and native_rules_golden.rs.

use goat2_client_ffi::*;

fn item(run: &str, tool: &str, input: &str, output: &str) -> FfiCrossThreadFeedEntry {
    FfiCrossThreadFeedEntry::Item {
        item: FfiTurnThreadItemInput {
            run_id: Some(run.to_owned()),
            item_id: "i".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some(tool.to_owned()),
            input_json: Some(input.to_owned()),
            output_json: Some(output.to_owned()),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            target_model: None,
            target_provider_instance_id: None,
            target_machine_name: None,
            target_machine_node_id: None,
            launched_via: None,
        },
    }
}

fn bots() -> Vec<FfiAddressableBot> {
    [("env::main", "GOAT"), ("env::ops", "Ops Night")]
        .map(|(bot_id, name)| FfiAddressableBot {
            bot_id: bot_id.to_owned(),
            name: name.to_owned(),
        })
        .to_vec()
}

#[test]
fn a_legacy_send_gets_its_title_from_the_feed_and_its_text_without_secrets() {
    let feed = vec![
        item(
            "r1",
            "goat_thread_launch",
            r#"{"title":"Fix login"}"#,
            r#"{"threadId":"t"}"#,
        ),
        item(
            "r2",
            "goat_thread_send",
            r#"{"text":"use token=abc123\nnow"}"#,
            r#"{"threadId":"t"}"#,
        ),
        FfiCrossThreadFeedEntry::HostMessage {
            text: "[child thread u \"Audit\" finished: completed]\nDone".to_owned(),
        },
        FfiCrossThreadFeedEntry::Name {
            name: FfiFeedThreadName {
                thread_id: "v".to_owned(),
                title: Some("Studio job".to_owned()),
                host: Some("Studio".to_owned()),
                node_id: None,
                is_sender_label: false,
            },
        },
    ];
    let cards = collect_cross_thread_targets(feed.clone());
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[1].title.as_deref(), Some("Fix login"));
    assert_eq!(
        cards[1].message_preview.as_deref(),
        Some("use token=[REDACTED] now")
    );

    let titles = FeedThreadTitleIndexHandle::new(feed);
    let title = |id: &str, host: Option<&str>| {
        titles.title_of(id.to_owned(), host.map(str::to_owned), None)
    };
    assert_eq!(title("env::u", None).as_deref(), Some("Audit"));
    assert_eq!(title("v", Some("studio")).as_deref(), Some("Studio job"));
    assert_eq!(title("v", Some("Air")), None);
}

#[test]
fn a_typed_address_finds_the_bot_and_keeps_the_rest() {
    let read = |text: &str| {
        read_typed_bot_address(text.to_owned(), bots(), Some("env::x".to_owned()), vec![])
    };
    assert_eq!(
        read("@Ops Night에게 배포"),
        FfiTypedBotAddress::Bot {
            bot_id: "env::ops".to_owned(),
            name: "Ops Night".to_owned(),
            text: "배포".to_owned(),
        }
    );
    assert_eq!(read("@GOAT에게서 받음"), FfiTypedBotAddress::StayInChat);
    assert_eq!(
        read("@유령에게 안녕"),
        FfiTypedBotAddress::Unknown {
            handle: "@유령에게".to_owned()
        }
    );
    let found = find_addressed_bot("@goat한테".to_owned(), bots());
    assert_eq!(found.map(|bot| bot.bot_id).as_deref(), Some("env::main"));
    let address = korean_address("GOAT에게만".to_owned()).expect("address");
    assert_eq!(
        (address.name.as_str(), address.particle.as_str()),
        ("GOAT", "에게만")
    );
    assert_eq!(
        format_bot_handle("Ops Night".to_owned(), "ops".to_owned()),
        "Ops-Night"
    );
    assert_eq!(
        bot_mention_aliases("GOAT에게".to_owned(), "GOAT".to_owned(), "main".to_owned()),
        ["GOAT에게"]
    );
}

#[test]
fn bot_records_go_out_as_the_host_reads_them() {
    let records = vec![
        bot_recipient_context_record("env::main".to_owned(), "GOAT".to_owned()),
        bot_chat_context_record(
            "env::ops".to_owned(),
            "Ops".to_owned(),
            "thr_ops".to_owned(),
        ),
        bot_chat_context_record(
            "env::art".to_owned(),
            "Art".to_owned(),
            "thr_art".to_owned(),
        ),
    ];
    let sent = goat2_client_core::composer_subagent::prepare_composer_message_for_send(
        goat2_client_core::composer_subagent::ComposerSendPath::GoatBotSend,
        "Ask [Ops](goat-thread://v1/thr_ops)에게",
        &records.into_iter().map(Into::into).collect::<Vec<_>>(),
        Default::default(),
    )
    .expect("prepared");
    assert_eq!(sent.text, "Ask [Bot: Ops](thread:thr_ops)에게");
    let wire: serde_json::Value = serde_json::from_str(&sent.context_records_json).expect("json");
    assert_eq!(
        wire,
        serde_json::json!([
            {"kind": "bot", "mentionId": "bot-target", "botId": "main", "name": "GOAT"},
            {"kind": "thread", "mentionId": "thr_thr_ops", "threadId": "thr_ops", "title": "Ops", "botId": "ops", "botName": "Ops"},
        ])
    );
}
