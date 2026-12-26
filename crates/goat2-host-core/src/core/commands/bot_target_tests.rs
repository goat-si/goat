//! A person's bot-chat message addressed to another bot (`bot` composer record, core/commands/bot_target.rs):
//! routed to that bot's session thread, kept in the chat for its own bot, refused visibly for an unknown or archived bot.

use goat2_contracts::{
    BotFace, BotId, BotRole, ClientFrame, CommandError, CommandValue, ComposerContextRecord,
    InputMode, InputSource, LogEvent, ThreadId, ThreadKind,
};

use crate::api::WsHost;
use crate::core::Host;
use crate::core::test_hosts::{make_host_with, selection};
use crate::engine::fake::FakeScript;

async fn setup() -> (Host, tempfile::TempDir) {
    let (host, dir, _fake) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await;
    (host, dir)
}

fn member(host: &Host, name: &str) -> (BotId, ThreadId) {
    let face = BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let bot = crate::bot::registry::create_bot(
        host,
        name.into(),
        "test".into(),
        face,
        selection(),
        BotRole::Member,
    )
    .unwrap();
    (bot.bot_id, bot.session_thread_id)
}

fn to_bot(bot: &BotId) -> ComposerContextRecord {
    ComposerContextRecord::Bot {
        mention_id: "bot-target".into(),
        bot_id: bot.as_str().into(),
        name: None,
    }
}

async fn send(
    host: &Host,
    thread: &ThreadId,
    key: &str,
    records: Option<Vec<ComposerContextRecord>>,
) -> Result<CommandValue, CommandError> {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: records,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: format!("hello from {key}"),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
}

/// The person's inputs logged on `thread`: (client request id, records).
fn inputs(host: &Host, thread: &ThreadId) -> Vec<(String, Vec<ComposerContextRecord>)> {
    host.inner
        .store
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => Some((
                input.client_request_id.clone(),
                input.context_records.clone(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_message_addressed_to_another_bot_lands_in_that_bots_chat_as_the_persons_input() {
    let (host, _dir) = setup().await;
    let (_writer, writer_chat) = member(&host, "Writer");
    let (shuffle, shuffle_chat) = member(&host, "셔플");

    let routed = send(&host, &writer_chat, "routed", Some(vec![to_bot(&shuffle)]))
        .await
        .expect("routed send");
    assert_eq!(routed.thread_id.as_ref(), Some(&shuffle_chat));
    assert!(routed.input_id.is_some());
    // The record is consumed: the target logs the person's message without it; the source chat logs nothing.
    assert_eq!(
        inputs(&host, &shuffle_chat),
        vec![("routed".into(), vec![])]
    );
    assert!(inputs(&host, &writer_chat).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn without_a_target_or_with_the_chats_own_bot_the_message_stays_in_the_chat() {
    let (host, _dir) = setup().await;
    let (writer, writer_chat) = member(&host, "Writer");
    let (_shuffle, shuffle_chat) = member(&host, "셔플");

    let plain = send(&host, &writer_chat, "plain", None).await.unwrap();
    assert_eq!(plain.thread_id.as_ref(), Some(&writer_chat));
    let own = send(&host, &writer_chat, "own", Some(vec![to_bot(&writer)]))
        .await
        .unwrap();
    assert_eq!(own.thread_id.as_ref(), Some(&writer_chat));
    let logged = inputs(&host, &writer_chat);
    assert_eq!(logged.len(), 2);
    assert!(logged.iter().all(|(_, records)| records.is_empty()));
    assert!(inputs(&host, &shuffle_chat).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn an_unknown_or_archived_bot_is_refused_visibly_and_nothing_is_written() {
    let (host, _dir) = setup().await;
    let (_writer, writer_chat) = member(&host, "Writer");
    let (old, old_chat) = member(&host, "Old bot");
    crate::bot::registry::update_bot(&host, &old, |b| {
        b.archived_at = Some("2026-12-13T00:00:00Z".into());
    })
    .unwrap();

    let ghost = send(
        &host,
        &writer_chat,
        "ghost",
        Some(vec![to_bot(&BotId::new("ghost"))]),
    )
    .await
    .expect_err("an unknown bot is refused");
    assert_eq!(ghost.reason, "bot_target_unavailable");
    assert!(
        ghost
            .message
            .starts_with("Bot \"ghost\" is not available. Reachable bots: "),
        "{}",
        ghost.message
    );
    assert!(ghost.message.contains("Writer"), "{}", ghost.message);

    let archived = send(&host, &writer_chat, "archived", Some(vec![to_bot(&old)]))
        .await
        .expect_err("an archived bot is refused");
    assert_eq!(archived.reason, "bot_target_unavailable");
    assert!(
        archived
            .message
            .starts_with("Bot \"Old bot\" is not available."),
        "{}",
        archived.message
    );
    assert!(
        !archived.message.contains("Reachable bots: Old bot"),
        "{}",
        archived.message
    );

    assert!(
        inputs(&host, &writer_chat).is_empty(),
        "never falls back to the current bot"
    );
    assert!(inputs(&host, &old_chat).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn a_bot_target_outside_a_persons_bot_chat_send_is_refused() {
    let (host, _dir) = setup().await;
    let (shuffle, shuffle_chat) = member(&host, "셔플");
    let (_writer, writer_chat) = member(&host, "Writer");

    // Two bots in one message.
    let two = send(
        &host,
        &writer_chat,
        "two",
        Some(vec![
            to_bot(&shuffle),
            ComposerContextRecord::Bot {
                mention_id: "bot-2".into(),
                bot_id: "goat".into(),
                name: None,
            },
        ]),
    )
    .await
    .expect_err("one bot per message");
    assert!(two.message.contains("one bot"), "{}", two.message);

    // A coding thread is no bot chat.
    let coding = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-plain".into(),
            kind: ThreadKind::User,
            title: Some("coding".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let from_coding = send(&host, &coding, "coding", Some(vec![to_bot(&shuffle)]))
        .await
        .expect_err("only a bot chat addresses a bot");
    assert_eq!(from_coding.reason, "invalid_request");

    // start_thread never takes one.
    let start = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: Some(vec![to_bot(&shuffle)]),
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-bot".into(),
            kind: ThreadKind::User,
            title: Some("addressed".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("hi".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect_err("start_thread refuses a bot record");
    assert_eq!(start.reason, "invalid_request");

    assert!(inputs(&host, &writer_chat).is_empty());
    assert!(inputs(&host, &shuffle_chat).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn a_delayed_pooled_send_cannot_land_on_a_standalone_bot() {
    let (host, _dir) = setup().await;
    let (_, thread) = member(&host, "Writer");
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"send_input","reqId":"r1","clientRequestId":"owner-retry",
        "threadId":thread,"text":"stale","mode":"followup",
        "expectedPoolOwner":{
            "clusterId":"0531f674-e63c-46ca-97ec-c80bbde81c3a",
            "generation":"2","rosterRevision":"3","nodeId":"hub"
        }
    }))
    .unwrap();
    let result = host.command(frame).await;
    let written = inputs(&host, &thread);
    host.shutdown().await;
    assert_eq!(result.unwrap_err().reason, "not_available");
    assert!(written.is_empty());
}

#[tokio::test]
async fn a_send_already_in_the_mailbox_rechecks_ownership_before_append() {
    let (host, _dir) = setup().await;
    let (_, thread) = member(&host, "Writer");
    // Start after command admission, as if the host had left its fleet while the
    // message was waiting. No command-layer check can catch this send.
    let result = super::send_with_attachments(
        &host,
        thread.clone(),
        "stale".into(),
        InputMode::Followup,
        vec![],
        vec![],
        "mailbox-owner".into(),
        None,
        None,
        None,
        Some(crate::core::actor::UiSend {
            expected_pool_owner: Some(Box::new(goat2_contracts::ExpectedPoolOwner {
                cluster_id: "cluster".into(),
                generation: 1,
                roster_revision: 1,
                node_id: "hub".into(),
            })),
        }),
    )
    .await;
    let written = inputs(&host, &thread);
    host.shutdown().await;
    let refused = result.expect_err("the former owner must refuse");
    assert_eq!(refused.error.reason, "not_available");
    assert!(refused.passing);
    assert!(written.is_empty());
}

#[tokio::test]
async fn stalled_bot_update_does_not_block_another_bot_send() {
    use std::time::Duration;
    let (host, _dir) = setup().await;
    let (bot, thread) = member(&host, "Stalled");
    let (_, other_thread) = member(&host, "Other");
    let (tx, mut mailbox) = tokio::sync::mpsc::unbounded_channel();
    host.inner.actors.lock().unwrap().insert(thread.clone(), tx);
    let update_host = host.clone();
    let update = tokio::spawn(async move {
        update_host
            .command(ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                machine: None,
                req_id: "update".into(),
                client_request_id: "update-stalled".into(),
                bot_id: bot,
                name: None,
                purpose: None,
                face: None,
                default_model_selection: None,
                instructions: None,
                exclude_shared_memory: None,
                capabilities: None,
                tools: None,
                connectors: None,
                approved_fallbacks: None,
                runtime_mode: Some(goat2_contracts::RuntimeMode::ApprovalRequired),
                final_confirm: None,
                expected_pool_owner: None,
            })
            .await
    });
    let msg = tokio::time::timeout(Duration::from_secs(10), mailbox.recv())
        .await
        .expect("update reached actor mailbox")
        .expect("mailbox open");
    let sent = tokio::time::timeout(
        Duration::from_secs(2),
        send(&host, &other_thread, "independent", None),
    )
    .await;
    host.inner.actors.lock().unwrap().remove(&thread);
    host.actor(&thread).unwrap().send(msg).unwrap();
    let updated = tokio::time::timeout(Duration::from_secs(10), update)
        .await
        .unwrap()
        .unwrap();
    host.shutdown().await;
    updated.expect("update completes after release");
    sent.expect("other bot send must not wait for stalled update")
        .expect("send succeeds");
}

#[tokio::test]
async fn secret_intake_frames_are_refused_before_cache_or_log() {
    let (host, _dir) = setup().await;
    let (_, thread) = member(&host, "intake test");
    let before_log = host.inner.store.read_after(&thread, 0).unwrap().len();
    for (name, source) in [
        (
            "intake",
            include_str!(
                "../../../../goat2-contracts/tests/fixtures/client_frame/open_secret_intake.json"
            ),
        ),
        (
            "envelope",
            include_str!(
                "../../../../goat2-contracts/tests/fixtures/client_frame/answer_secret_envelope.json"
            ),
        ),
    ] {
        for remote in [false, true] {
            let mut value: serde_json::Value = serde_json::from_str(source).unwrap();
            value["threadId"] = serde_json::json!(thread.as_str());
            let key = format!("{name}-{remote}");
            value["clientRequestId"] = serde_json::json!(key);
            if remote {
                value["machine"] = serde_json::json!({"nodeId": "other", "name": "Other"});
            }
            let frame: ClientFrame = serde_json::from_value(value).unwrap();
            let error = host.command(frame).await.unwrap_err();
            assert_eq!(error.reason, "not_available");
            assert!(!host.inner.dedupe.lock().unwrap().contains_key(&key));
        }
    }
    assert_eq!(
        host.inner.store.read_after(&thread, 0).unwrap().len(),
        before_log
    );
    host.shutdown().await;
}
