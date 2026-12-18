//! B-13 Part A on a live host with the bot services: the opt-in fast route of a bot's quick
//! message (same provider instance only), recorded on run.accepted, and the refusal latch with
//! one retry on the bot's own model.

use crate::api::WsHost;
use crate::bot::HostBots;
use crate::core::Host;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_contracts::{
    FallbackKind, LogEvent, ModelSelection, ServerProviderEntry, ServerProviderModel, ThreadId,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

fn m(slug: &str, default: bool) -> ServerProviderModel {
    serde_json::from_value(json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default,
        "capabilities": {
            "contextWindowTokens": 200000,
            "optionDescriptors": [{
                "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
                "options": [{"id": "low", "label": "Low"}, {"id": "high", "label": "High"}]
            }]
        }
    }))
    .unwrap()
}

fn probe(models: &[ServerProviderModel]) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated" },
        "models": models,
        "checkedAt": "2026-12-05T00:00:00Z"
    }))
    .unwrap()
}

fn open(dir: &std::path::Path, engine: &FakeEngine) -> Host {
    use crate::engine::EngineFactory;
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(engine.clone()) as Arc<dyn EngineFactory>,
    )]
    .into();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

pub(super) async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(super) async fn command(host: &Host, frame: Value) -> crate::api::CommandReply {
    host.command(serde_json::from_value(frame).unwrap()).await
}

/// A started host whose "codex" instance lists the bot's model and a fast sibling; `tune` runs
/// after open, before start.
pub(super) async fn host_with_catalog(
    dir: &std::path::Path,
    tune: impl FnOnce(&Host),
) -> (Host, FakeEngine) {
    host_with_models(dir, tune, &["claude-opus-5", "claude-haiku-4"]).await
}

/// [host_with_catalog] with these models (the first is the default).
async fn host_with_models(
    dir: &std::path::Path,
    tune: impl FnOnce(&Host),
    slugs: &[&str],
) -> (Host, FakeEngine) {
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let models: Vec<_> = slugs
        .iter()
        .enumerate()
        .map(|(i, s)| m(s, i == 0))
        .collect();
    codex.set_probe(Ok(probe(&models)));
    let host = open(dir, &codex);
    tune(&host);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    command(
        &host,
        json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-1"}),
    )
    .await
    .unwrap();
    eventually("catalog published", || {
        host.providers_service().current().is_some_and(|list| {
            list.iter().any(|e: &ServerProviderEntry| {
                e.instance_id.as_str() == "codex"
                    && !crate::bot::models::test_is_checking_status(e)
                    && e.probe.models.len() == slugs.len()
            })
        })
    })
    .await;
    (host, codex)
}

pub(super) fn member(host: &Host) -> goat2_contracts::BotProfile {
    crate::bot::registry::test_create_bot(
        host,
        "Quick".into(),
        "chat".into(),
        goat2_contracts::BotFace {
            shape: "round".into(),
            color: "#10A37F".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "claude-opus-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap()
}

pub(super) async fn say(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    command(
        host,
        json!({
            "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": thread,
            "text": text, "mode": "followup"
        }),
    )
    .await
    .unwrap();
}

pub(super) fn turn_models(fake: &FakeEngine, thread: &ThreadId) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter_map(|call| match call {
            FakeCall::Turn {
                thread_id, model, ..
            } if thread_id == *thread => Some(model),
            _ => None,
        })
        .collect()
}

/// Reports 10k used tokens of a 200k window, finishes the running turn, and waits until the
/// thread is idle again.
pub(super) async fn finish(host: &Host, fake: &FakeEngine, thread: &ThreadId, answer: &str) {
    let turn = fake.active_turn(thread).expect("a running turn");
    fake.emit(
        thread,
        crate::engine::EngineEvent::TokenUsage {
            turn_id: Some(turn),
            usage: serde_json::from_value(json!({"usedTokens": 10000, "maxTokens": 200000}))
                .unwrap(),
        },
    );
    assert!(fake.finish_turn(thread, answer));
    eventually("the thread is idle", || {
        fake.active_turn(thread).is_none()
            && host.store().card(thread).is_some_and(|c| {
                c.status == goat2_contracts::ThreadStatus::Idle && c.context_usage.is_some()
            })
    })
    .await;
}

fn accepted_kinds(host: &Host, thread: &ThreadId) -> Vec<Option<FallbackKind>> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RunAccepted(accepted) => Some(
                accepted
                    .actual_execution
                    .and_then(|e| e.fallback_reason.map(|why| why.kind)),
            ),
            _ => None,
        })
        .collect()
}

async fn enable_fast(host: &Host, bot: &goat2_contracts::BotProfile, key: &str) {
    command(
        host,
        json!({
            "type": "update_bot", "reqId": key, "clientRequestId": key,
            "botId": bot.bot_id, "fastRouting": {"enabled": true}
        }),
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fast_replies_are_off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex) = host_with_catalog(dir.path(), |_| {}).await;
    let bot = member(&host);
    let tid = bot.session_thread_id.clone();
    say(&host, &tid, "off-1", "hello").await;
    eventually("first turn", || turn_models(&codex, &tid).len() == 1).await;
    finish(&host, &codex, &tid, "Hi.").await;
    say(&host, &tid, "off-2", "고마워").await;
    eventually("second turn", || turn_models(&codex, &tid).len() == 2).await;
    assert_eq!(
        turn_models(&codex, &tid),
        ["claude-opus-5", "claude-opus-5"]
    );
    assert_eq!(accepted_kinds(&host, &tid), [None, None]);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_opted_in_quick_message_runs_on_the_same_instance_fast_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex) = host_with_catalog(dir.path(), |_| {}).await;
    let bot = member(&host);
    let tid = bot.session_thread_id.clone();
    enable_fast(&host, &bot, "fast-on").await;
    assert!(
        crate::bot::registry::bot_of_thread(&host, &tid)
            .and_then(|b| b.fast_routing)
            .is_some_and(|f| f.enabled),
        "update_bot kept fastRouting"
    );
    // The first (briefed) turn keeps the bot's model.
    say(&host, &tid, "q-1", "hello").await;
    eventually("first turn", || turn_models(&codex, &tid).len() == 1).await;
    finish(&host, &codex, &tid, "Hi.").await;
    // A quick message runs on the fast sibling of the same instance, recorded on run.accepted
    // with the model policy switch off.
    say(&host, &tid, "q-2", "고마워").await;
    eventually("second turn", || turn_models(&codex, &tid).len() == 2).await;
    finish(&host, &codex, &tid, "천만에.").await;
    // A work request keeps the bot's model.
    say(&host, &tid, "q-3", "fix the tests in this repo").await;
    eventually("third turn", || turn_models(&codex, &tid).len() == 3).await;
    finish(&host, &codex, &tid, "Done.").await;
    // A continuation phrase keeps it too.
    say(&host, &tid, "q-4", "ok").await;
    eventually("fourth turn", || turn_models(&codex, &tid).len() == 4).await;
    assert_eq!(
        turn_models(&codex, &tid),
        [
            "claude-opus-5",
            "claude-haiku-4",
            "claude-opus-5",
            "claude-opus-5"
        ]
    );
    let kinds = accepted_kinds(&host, &tid);
    assert_eq!(kinds[1], Some(FallbackKind::FastRoute), "{kinds:?}");
    assert_eq!(kinds[0], None);
    assert_eq!(kinds[2], None);
    // The thread's own model never changed.
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .model_selection
            .model,
        "claude-opus-5"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proven_model_refusal_is_latched_and_retried_once_on_the_bot_model() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex) = host_with_models(
        dir.path(),
        |_| {},
        &["claude-opus-5", "claude-haiku-4", "claude-flash-5"],
    )
    .await;
    let bot = member(&host);
    let tid = bot.session_thread_id.clone();
    command(
        &host,
        json!({
            "type": "update_bot", "reqId": "fe", "clientRequestId": "fe", "botId": bot.bot_id,
            "fastRouting": {"enabled": true, "allowEffortDowngrade": true}
        }),
    )
    .await
    .unwrap();
    say(&host, &tid, "r-1", "hello").await;
    eventually("first turn", || turn_models(&codex, &tid).len() == 1).await;
    finish(&host, &codex, &tid, "Hi.").await;
    codex.push_turn_result(
        &tid,
        crate::engine::TurnStartResult::Declined {
            reason: crate::engine::model_refused("claude-haiku-4 is not on this plan"),
        },
    );
    say(&host, &tid, "r-2", "고마워").await;
    // The declined fast start is not listed (the fake lists accepted starts); its input runs once
    // more on the bot's own model with its own options: no other sibling, no lowered effort.
    eventually("the retry", || turn_models(&codex, &tid).len() == 2).await;
    assert_eq!(
        turn_models(&codex, &tid),
        ["claude-opus-5", "claude-opus-5"]
    );
    assert_eq!(
        accepted_kinds(&host, &tid),
        [None, None],
        "the retry is not fast-routed"
    );
    let lines = host.store().read_after(&tid, 0).unwrap();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RequestOpened(_))),
        "no resend request"
    );
    assert!(
        host.bot_services()
            .fast_route_latch
            .is_latched(&"codex".into(), "claude-haiku-4")
    );
    finish(&host, &codex, &tid, "천만에.").await;
    // The next quick message takes the other sibling; the latched one is never picked again.
    say(&host, &tid, "r-3", "고마워!").await;
    eventually("third turn", || turn_models(&codex, &tid).len() == 3).await;
    assert_eq!(turn_models(&codex, &tid)[2], "claude-flash-5");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn any_other_declined_fast_start_keeps_the_resend_hold_and_latches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex) = host_with_catalog(dir.path(), |_| {}).await;
    let bot = member(&host);
    let tid = bot.session_thread_id.clone();
    enable_fast(&host, &bot, "fast-on").await;
    say(&host, &tid, "d-1", "hello").await;
    eventually("first turn", || turn_models(&codex, &tid).len() == 1).await;
    finish(&host, &codex, &tid, "Hi.").await;
    codex.push_turn_result(
        &tid,
        crate::engine::TurnStartResult::Declined {
            reason: "the engine is restarting".into(),
        },
    );
    say(&host, &tid, "d-2", "고마워").await;
    let resend = || {
        host.store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestOpened(opened) => Some(opened.request_id),
                _ => None,
            })
    };
    eventually("the resend request", || resend().is_some()).await;
    assert_eq!(
        turn_models(&codex, &tid),
        ["claude-opus-5"],
        "nothing retried on its own"
    );
    assert!(
        !host
            .bot_services()
            .fast_route_latch
            .is_latched(&"codex".into(), "claude-haiku-4")
    );
    // The person's Resend is still a quick message: it may run on the fast sibling.
    command(
        &host,
        json!({
            "type": "resolve_request", "reqId": "rs", "clientRequestId": "rs-1",
            "threadId": tid, "requestId": resend().unwrap(), "outcome": "resend"
        }),
    )
    .await
    .unwrap();
    eventually("the resent turn", || turn_models(&codex, &tid).len() == 2).await;
    assert_eq!(turn_models(&codex, &tid)[1], "claude-haiku-4");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_bot_refuses_invalid_turn_economy_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _codex) = host_with_catalog(dir.path(), |_| {}).await;
    let bot = member(&host);
    for (key, field) in [
        (
            "bad-1",
            json!({"fastRouting": {"enabled": true, "fastModel": " haiku"}}),
        ),
        (
            "bad-2",
            json!({"cachePolicy": {"keepwarmWindowMinutes": 0}}),
        ),
        (
            "bad-3",
            json!({"cachePolicy": {"keepwarmWindowMinutes": 1441}}),
        ),
    ] {
        let mut frame = json!({"type": "update_bot", "reqId": key, "clientRequestId": key, "botId": bot.bot_id});
        for (k, v) in field.as_object().unwrap() {
            frame[k] = v.clone();
        }
        assert!(command(&host, frame).await.is_err(), "{key} refused");
    }
    let saved = crate::bot::registry::bot_of_thread(&host, &bot.session_thread_id).unwrap();
    assert_eq!(saved.fast_routing, None);
    assert_eq!(saved.cache_policy, None);
    assert!(
        crate::api::WsHost::serves_bot_turn_economy(&host),
        "host_status.botTurnEconomy"
    );
    host.shutdown().await;
}
