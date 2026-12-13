//! Thread-tag `@bot` mentions (`ComposerContextRecord::Bot`) and peer-bot mutual conversation:
//! tagging another bot keeps the person's message in the current chat, resolves the tagged bot's
//! authoritative session thread into `<goat_context version="1">` (supporting multiple tags and
//! failing closed on unknown/archived bots), and stamps peer-bot sender identity when one bot
//! messages another via `thread.send`.

use std::time::{Duration, Instant};

use goat2_contracts::{
    Actor, BotFace, BotId, BotRole, ClientFrame, CommandError, CommandValue, ComposerContextRecord,
    CreationSource, InputMode, InputSource, LogEvent, ThreadId,
};

use crate::api::WsHost;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands::ask;
use crate::core::test_hosts::{make_host_with, selection};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};

async fn setup() -> (Host, tempfile::TempDir, FakeEngine) {
    make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await
}

fn member(host: &Host, name: &str, purpose: &str) -> (BotId, ThreadId) {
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
        purpose.into(),
        face,
        selection(),
        BotRole::Member,
    )
    .unwrap();
    (bot.bot_id, bot.session_thread_id)
}

fn bot_tag(mention_id: &str, bot: &BotId, name: Option<&str>) -> ComposerContextRecord {
    ComposerContextRecord::Bot {
        mention_id: mention_id.into(),
        bot_id: bot.as_str().into(),
        name: name.map(str::to_owned),
    }
}

async fn send(
    host: &Host,
    thread: &ThreadId,
    key: &str,
    text: &str,
    records: Option<Vec<ComposerContextRecord>>,
) -> Result<CommandValue, CommandError> {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: records,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
}

async fn wait_for_turn_text(fake: &FakeEngine, needle: &str) -> String {
    let start = Instant::now();
    loop {
        for call in fake.calls() {
            if let FakeCall::Turn { texts, .. } = call {
                let joined = texts.join("\n");
                if joined.contains(needle) {
                    return joined;
                }
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for Turn containing {needle:?}; calls: {:?}",
            fake.calls()
        );
        // discipline-allow: test-fixed-sleep bounded poll of in-memory fake engine calls (10s cap)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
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
async fn tagging_other_bots_stays_in_current_chat_and_resolves_their_threads_in_prompt() {
    let (host, _dir, fake) = setup().await;
    let (_writer, writer_chat) = member(&host, "Writer", "Drafts docs");
    let (shuffle, shuffle_chat) = member(&host, "셔플", "Summarizes notes");
    let (research, research_chat) = member(&host, "Researcher", "Checks sources");

    let tags = vec![
        bot_tag("bot_1", &shuffle, Some("셔플")),
        bot_tag("bot_2", &research, Some("Researcher")),
    ];
    let accepted = send(
        &host,
        &writer_chat,
        "multi-tag",
        "@셔플 @Researcher 같이 정리해줘",
        Some(tags.clone()),
    )
    .await
    .expect("tagged send stays in current chat");

    assert_eq!(accepted.thread_id.as_ref(), Some(&writer_chat));
    assert_eq!(inputs(&host, &writer_chat), vec![("multi-tag".into(), tags)]);
    assert!(
        inputs(&host, &shuffle_chat).is_empty(),
        "tagged bot chat never receives a redirected user message"
    );
    assert!(inputs(&host, &research_chat).is_empty());

    let delivered = wait_for_turn_text(&fake, "@셔플 @Researcher 같이 정리해줘").await;
    assert!(
        delivered.contains(&format!(
            "<context kind=\"bot\" mentionId=\"bot_1\" botId=\"{}\" threadId=\"{}\" name=\"셔플\" purpose=\"Summarizes notes\" />",
            shuffle.as_str(),
            shuffle_chat.as_str(),
        )),
        "expected resolved shuffle bot context in prompt:\n{delivered}"
    );
    assert!(
        delivered.contains(&format!(
            "<context kind=\"bot\" mentionId=\"bot_2\" botId=\"{}\" threadId=\"{}\" name=\"Researcher\" purpose=\"Checks sources\" />",
            research.as_str(),
            research_chat.as_str(),
        )),
        "expected resolved researcher bot context in prompt:\n{delivered}"
    );
    assert!(delivered.contains("waitForReply: true"), "{delivered}");
    host.shutdown().await;
}

#[tokio::test]
async fn archived_or_unknown_bot_tag_stays_in_chat_and_fails_closed_as_unavailable() {
    let (host, _dir, fake) = setup().await;
    let (writer, writer_chat) = member(&host, "Writer", "Drafts docs");
    let (old, old_chat) = member(&host, "Old bot", "Retired");
    crate::bot::registry::update_bot(&host, &old, |b| {
        b.archived_at = Some("2026-12-13T00:00:00Z".into());
    })
    .unwrap();

    let tags = vec![
        bot_tag("bot_1", &old, Some("Old bot")),
        bot_tag("bot_2", &BotId::new("ghost"), None),
        bot_tag("bot_3", &writer, Some("Writer")),
    ];
    let accepted = send(
        &host,
        &writer_chat,
        "mixed-tags",
        "@Old @ghost @Writer 확인해줘",
        Some(tags),
    )
    .await
    .expect("message stays in current chat");
    assert_eq!(accepted.thread_id.as_ref(), Some(&writer_chat));
    assert!(inputs(&host, &old_chat).is_empty());

    let delivered = wait_for_turn_text(&fake, "@Old @ghost @Writer 확인해줘").await;
    assert!(
        delivered.contains("mentionId=\"bot_1\"") && delivered.contains("status=\"unavailable\""),
        "{delivered}"
    );
    assert!(
        !delivered.contains(old_chat.as_str()),
        "archived bot threadId must not be exposed:\n{delivered}"
    );
    assert!(
        delivered.contains("mentionId=\"bot_2\"") && delivered.contains("Reachable bots:"),
        "{delivered}"
    );
    assert!(
        delivered.contains(&format!(
            "mentionId=\"bot_3\" botId=\"{}\" threadId=\"{}\" name=\"Writer\" purpose=\"Drafts docs\" self=\"true\"",
            writer.as_str(),
            writer_chat.as_str(),
        )),
        "self-mention should be marked self=true:\n{delivered}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn peer_bot_message_stamps_sender_bot_identity_on_delivered_turn() {
    let (host, _dir, fake) = setup().await;
    let (writer, writer_chat) = member(&host, "Writer", "Drafts docs");
    let (_shuffle, shuffle_chat) = member(&host, "셔플", "Summarizes notes");

    let peer_input = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: Some(Actor::Agent),
        sender_thread_id: Some(writer_chat.clone()),
        creation_source: Some(CreationSource::Mcp),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "요약 포인트 3개만 알려줘".into(),
        attachments: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "peer-msg-1".into(),
        model_override: None,
    };
    ask(&host, &shuffle_chat, |reply| Msg::Input(peer_input, reply))
        .await
        .expect("peer bot input accepted");

    let delivered = wait_for_turn_text(&fake, "요약 포인트 3개만 알려줘").await;
    assert!(
        delivered.contains(&format!(
            "[GOAT: the agent in GOAT thread \"{}\" sent this message, not the user.]",
            writer_chat.as_str()
        )),
        "base agent sender note missing:\n{delivered}"
    );
    assert!(
        delivered.contains(&format!(
            "[GOAT: this sender is bot \"Writer\" (botId \"{}\"). Reply directly and concisely; do not send empty acknowledgements back.]",
            writer.as_str()
        )),
        "peer bot identity addendum missing:\n{delivered}"
    );
    host.shutdown().await;
}
