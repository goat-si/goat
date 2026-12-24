//! `bot.proactive_update` asks Slack and Discord without holding the run lock, so Stop never waits for them,
//! and a run that ended meanwhile saves nothing.

use std::time::Duration;

use goat2_contracts::ProactiveSourceKind::Slack;
use goat2_contracts::{BotId, ThreadKind};
use goat2_host_bot::bot::proactive::channel_fakes::{FakePlatforms, channel};
use serde_json::json;

use crate::HostMcp as _;
use crate::api::McpHost;
use crate::core::bot_work_kind_tests::{make_host, person_says, wait_for_active_caller};

#[tokio::test]
async fn stop_does_not_wait_for_a_channel_lookup_and_nothing_is_saved_after_it() {
    let (host, _dir) = make_host().await;
    host.settings_store()
        .update(|s| s.proactive_bot.sources.channels_chosen = vec![Slack])
        .unwrap();
    let fake = FakePlatforms::install(
        &host,
        &[(Slack, "team-a")],
        vec![channel(Slack, "team-a", "C0ENG", "eng")],
    );
    let chat = host.bot(&BotId::from("goat")).unwrap().session_thread_id;
    let call = || {
        serde_json::from_value(json!({ "addChannels": [{ "source": "slack", "id": "C0ENG" }] }))
            .unwrap()
    };
    person_says(&host, &chat, "one", "watch eng").await;
    let caller = wait_for_active_caller(&host, &chat, ThreadKind::Bot).await;
    let before = host.settings_store().get().proactive_bot;

    fake.hold(true);
    let (asking, me) = (host.clone(), caller.clone());
    let adding = tokio::spawn(async move { asking.mcp().bot_proactive_update(&me, call()).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.asked().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Slack is asked");
    // Slack still holds its answer.
    let stopped =
        tokio::time::timeout(Duration::from_secs(10), host.stop_thread(&chat, true)).await;
    assert!(stopped.expect("Stop does not wait for Slack").is_ok());
    assert!(!adding.is_finished());
    fake.hold(false);
    let result = adding.await.unwrap();
    assert!(!result.is_ok(), "the run is over: {result:?}");
    assert_eq!(host.settings_store().get().proactive_bot, before);

    // The same call in a run that is still active.
    person_says(&host, &chat, "two", "watch eng").await;
    let caller = wait_for_active_caller(&host, &chat, ThreadKind::Bot).await;
    let result = host.mcp().bot_proactive_update(&caller, call()).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        host.settings_store()
            .get()
            .proactive_bot
            .sources
            .slack_channel_ids,
        ["C0ENG"]
    );
    host.shutdown().await;
}
