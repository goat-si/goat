//! Moved from host-core model policy tests; this test needs bot services.

use crate::api::WsHost;
use crate::core::Host;
use crate::engine::fake::{FakeCall, FakeEngine};
use goat2_contracts::{ModelSelection, ServerProviderEntry, ServerProviderModel, ThreadId};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

fn m(slug: &str, default: bool) -> ServerProviderModel {
    serde_json::from_value(json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default,
        "capabilities": { "optionDescriptors": [{
            "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
            "options": [{"id": "low", "label": "Low"}, {"id": "medium", "label": "Medium"}, {"id": "high", "label": "High"}]
        }] }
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

fn sel(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: model.into(),
        options: None,
    }
}

fn open(dir: &std::path::Path, engines: &[(&str, FakeEngine)]) -> Host {
    use crate::engine::EngineFactory;
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>> = engines
        .iter()
        .map(|(name, engine)| {
            (
                (*name).to_owned(),
                Arc::new(engine.clone()) as Arc<dyn EngineFactory>,
            )
        })
        .collect();
    Host::open_with_factories(
        {
            let mut opts =
                crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        factories,
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

async fn started(dir: &std::path::Path, engines: &[(&str, FakeEngine)]) -> Host {
    let host = open(dir, engines);
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn command(host: &Host, frame: Value) -> crate::api::CommandReply {
    host.command(serde_json::from_value(frame).unwrap()).await
}

async fn catalog(host: &Host, key: &str, instance: &str, models: usize) {
    command(
        host,
        json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": key}),
    )
    .await
    .unwrap();
    eventually("catalog published", || {
        host.providers_service().current().is_some_and(|list| {
            list.iter().any(|e: &ServerProviderEntry| {
                e.instance_id.as_str() == instance
                    && !crate::bot::models::test_is_checking_status(e)
                    && e.probe.models.len() == models
            })
        })
    })
    .await;
}

fn member(host: &Host, name: &str, selection: ModelSelection) -> goat2_contracts::BotProfile {
    crate::bot::registry::test_create_bot(
        host,
        name.into(),
        "research".into(),
        goat2_contracts::BotFace {
            shape: "round".into(),
            color: "#10A37F".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        selection,
        goat2_contracts::BotRole::Member,
    )
    .unwrap()
}

fn send(thread: &ThreadId, key: &str, text: &str, model_override: Option<Value>) -> Value {
    let mut frame = json!({
        "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": thread,
        "text": text, "mode": "followup"
    });
    if let Some(model_override) = model_override {
        frame["modelOverride"] = model_override;
    }
    frame
}

fn turn_models(fake: &FakeEngine, thread: &ThreadId) -> Vec<(Vec<String>, String)> {
    fake.calls()
        .into_iter()
        .filter_map(|call| match call {
            FakeCall::Turn {
                thread_id,
                texts,
                model,
                ..
            } if thread_id == *thread => Some((texts, model)),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_override_reply_passes_the_memory_send_fence() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    crate::bot::model_policy::set_enabled(&host, true);
    let bot = member(&host, "Scout", sel("codex", "gpt-6.1-terra"));
    let legacy = crate::bot::notes::legacy_notes_path(dir.path(), bot.bot_id.as_str());
    crate::bot::notes::append(&legacy, "NOTE_FENCED_BY_PAUSE", "2026-12-01", None, None).unwrap();
    let tid = bot.session_thread_id.clone();
    let (entered_rx, release_tx) =
        crate::core::commands::test_pause_memory(format!("recall-pause:{tid}"));
    command(
        &host,
        send(
            &tid,
            "ov-mem",
            "deploy now please",
            Some(json!({"selection": {"instanceId": "codex", "model": "gpt-6.2-astra"}})),
        ),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("the turn was prepared")
        .unwrap();
    host.memory().update_settings(false, false);
    release_tx.send(()).unwrap();
    eventually("the turn started", || !turn_models(&codex, &tid).is_empty()).await;
    let (texts, model) = turn_models(&codex, &tid).remove(0);
    assert_eq!(model, "gpt-6.2-astra");
    let text = texts.join("\n");
    assert!(!text.contains("NOTE_FENCED_BY_PAUSE"), "{text}");
    assert!(
        text.contains(
            "## Standing notes
(none)"
        ),
        "{text}"
    );
    assert!(text.contains("deploy now please"), "{text}");
    host.shutdown().await;
}
