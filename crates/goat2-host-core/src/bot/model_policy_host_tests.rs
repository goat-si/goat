//! The bot model policy on a live host with fake engines (S5c-C1b): one-reply overrides, approved
//! backups, strict explicit picks, consent, idempotency and the memory send fence.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ExecutionText, FallbackKind, LogEvent, ModelSelection, ModelUnavailableReason,
    ServerProviderEntry, ServerProviderModel, ThreadId,
};
use serde_json::{Value, json};

use crate::api::WsHost;
use crate::core::Host;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};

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
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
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
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn command(host: &Host, frame: Value) -> crate::api::CommandReply {
    host.command(serde_json::from_value(frame).unwrap()).await
}

/// Refreshes the providers until `instance` lists `models` models.
async fn catalog(host: &Host, key: &str, instance: &str, models: usize) {
    command(
        host,
        json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": key}),
    )
    .await
    .unwrap();
    eventually("catalog published", || {
        host.inner.providers.current().is_some_and(|list| {
            list.iter().any(|e: &ServerProviderEntry| {
                e.instance_id.as_str() == instance
                    && !super::super::models::is_checking_status(e)
                    && e.probe.models.len() == models
            })
        })
    })
    .await;
}

fn member(host: &Host, name: &str, selection: ModelSelection) -> goat2_contracts::BotProfile {
    super::super::registry::create_bot(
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

fn events(host: &Host, thread: &ThreadId) -> Vec<LogEvent> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .map(|line| line.event)
        .collect()
}

fn finished_runs(host: &Host, thread: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    events(host, thread)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .collect()
}

fn accepted_runs(host: &Host, thread: &ThreadId) -> Vec<goat2_contracts::RunAccepted> {
    events(host, thread)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunAccepted(a) => Some(a),
            _ => None,
        })
        .collect()
}

fn refusal(reply: crate::api::CommandReply) -> goat2_contracts::CommandError {
    reply.expect_err("refused")
}

fn details_reason(error: &goat2_contracts::CommandError) -> ModelUnavailableReason {
    let details: goat2_contracts::ModelUnavailable =
        serde_json::from_value(error.details.clone().expect("structured details")).unwrap();
    details.reason
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_override_runs_that_one_reply_and_changes_nothing_saved() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    super::set_enabled(&host, true);
    let own = sel("codex", "gpt-6.1-terra");
    let bot = member(&host, "Scout", own.clone());
    let tid = bot.session_thread_id.clone();
    let astra = json!({"selection": {"instanceId": "codex", "model": "gpt-6.2-astra"}});

    command(
        &host,
        send(&tid, "ov-1", "one on astra", Some(astra.clone())),
    )
    .await
    .unwrap();
    eventually("the override reply finished", || {
        finished_runs(&host, &tid).len() == 1
    })
    .await;
    command(&host, send(&tid, "plain-1", "back to terra", None))
        .await
        .unwrap();
    eventually("the next reply finished", || {
        finished_runs(&host, &tid).len() == 2
    })
    .await;

    // The driver got the override for that reply only; the next one runs on the bot's model.
    let models: Vec<String> = turn_models(&codex, &tid).into_iter().map(|t| t.1).collect();
    assert_eq!(models, ["gpt-6.2-astra", "gpt-6.1-terra"]);
    // Nothing saved moved: the bot's default, on disk too, and its thread.
    assert_eq!(host.bot(&bot.bot_id).unwrap().default_model_selection, own);
    let on_disk: goat2_contracts::BotProfile = serde_json::from_slice(
        &std::fs::read(dir.path().join("bots").join(format!("{}.json", bot.bot_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(on_disk.default_model_selection, own);
    assert_eq!(host.store().card(&tid).unwrap().engine.model_selection, own);

    // What ran is recorded from the session that accepted it; the model is never guessed.
    let accepted = accepted_runs(&host, &tid);
    let first = accepted[0].actual_execution.as_deref().expect("recorded");
    assert_eq!(first.requested, sel("codex", "gpt-6.2-astra"));
    assert_eq!(
        first.provider,
        ExecutionText::Confirmed {
            value: "codex".into()
        }
    );
    assert_eq!(first.model, ExecutionText::Unknown);
    let why = first.fallback_reason.as_ref().expect("an override");
    assert_eq!(why.kind, FallbackKind::ReplyOverride);
    assert_eq!(why.default_selection, own);
    let second = accepted[1].actual_execution.as_deref().expect("recorded");
    assert_eq!(second.requested, own);
    assert_eq!(second.fallback_reason, None);

    // The same key with another override (or none) is not this send; the same one is.
    let changed = json!({"selection": {"instanceId": "codex", "model": "gpt-6.1-terra"}});
    let conflict = refusal(command(&host, send(&tid, "ov-1", "one on astra", Some(changed))).await);
    assert_eq!(conflict.reason, "idempotency_conflict");
    let dropped = refusal(command(&host, send(&tid, "ov-1", "one on astra", None)).await);
    assert_eq!(dropped.reason, "idempotency_conflict");
    command(&host, send(&tid, "ov-1", "one on astra", Some(astra)))
        .await
        .unwrap();
    assert_eq!(turn_models(&codex, &tid).len(), 2, "a replay sends nothing");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_override_runs_alone_never_steers_and_keeps_its_model_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let script = FakeScript {
        auto_finish: false,
        ..Default::default()
    };
    let codex = FakeEngine::new(script.clone());
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    super::set_enabled(&host, true);
    let tid = command(
        &host,
        json!({"type": "start_thread", "reqId": "s", "clientRequestId": "s", "kind": "user",
               "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"}}),
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    command(&host, send(&tid, "a", "first", None))
        .await
        .unwrap();
    eventually("the first turn runs", || codex.active_turn(&tid).is_some()).await;
    // Asked to steer, the override still waits for its own run.
    let mut steer = send(
        &tid,
        "b",
        "second on astra",
        Some(json!({"selection": {"instanceId": "codex", "model": "gpt-6.2-astra"}})),
    );
    steer["mode"] = json!("steer");
    command(&host, steer).await.unwrap();
    command(&host, send(&tid, "c", "third", None))
        .await
        .unwrap();
    let queued = host.store().fold(&tid).unwrap().queued_inputs;
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].mode, goat2_contracts::InputMode::Followup);
    assert_eq!(
        queued[0]
            .model_override
            .as_ref()
            .map(|o| o.selection.model.as_str()),
        Some("gpt-6.2-astra")
    );
    assert!(turn_models(&codex, &tid).len() == 1, "nothing was steered");

    for n in 2..=3 {
        assert!(codex.finish_turn(&tid, "done"));
        eventually("the next turn runs", || {
            turn_models(&codex, &tid).len() == n && codex.active_turn(&tid).is_some()
        })
        .await;
    }
    let turns = turn_models(&codex, &tid);
    assert_eq!(turns[1].0.len(), 1, "the override ran alone: {turns:?}");
    assert!(turns[1].0[0].contains("second on astra"));
    assert_eq!(turns[1].1, "gpt-6.2-astra");
    assert!(turns[2].0[0].contains("third"));
    assert_eq!(turns[2].1, "gpt-6.1-terra");
    assert!(codex.finish_turn(&tid, "done"));

    // Queued behind a running turn, an override is on disk with its input: a restart keeps it
    // bound to that one input.
    eventually("idle", || codex.active_turn(&tid).is_none()).await;
    command(&host, send(&tid, "d", "fourth", None))
        .await
        .unwrap();
    eventually("the fourth turn runs", || codex.active_turn(&tid).is_some()).await;
    command(
        &host,
        send(
            &tid,
            "e",
            "fifth on astra",
            Some(json!({"selection": {"instanceId": "codex", "model": "gpt-6.2-astra"}})),
        ),
    )
    .await
    .unwrap();
    host.shutdown().await;
    drop(host);
    let codex2 = FakeEngine::new(script);
    codex2.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = open(dir.path(), &[("codex", codex2)]);
    let queued = host.store().fold(&tid).unwrap().queued_inputs;
    let fifth = queued
        .iter()
        .find(|q| q.text == "fifth on astra")
        .expect("still queued after the restart");
    assert_eq!(
        fifth.model_override.as_ref().map(|o| o.selection.clone()),
        Some(sel("codex", "gpt-6.2-astra"))
    );
    // A resend after the restart is matched against the logged override.
    crate::core::commands::rebuild_dedupe(&host).await;
    let conflict = refusal(command(&host, send(&tid, "e", "fifth on astra", None)).await);
    assert_eq!(conflict.reason, "idempotency_conflict");
    assert_eq!(
        host.store().card(&tid).unwrap().engine.model_selection,
        sel("codex", "gpt-6.1-terra")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_picks_drop_unsupported_options_off_and_refuse_them_on() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    let xhigh = json!({"instanceId": "codex", "model": "gpt-6.2-astra",
                       "options": [{"id": "reasoningEffort", "value": "xhigh"}]});
    let new_thread = |key: &str| {
        json!({"type": "start_thread", "reqId": key, "clientRequestId": key, "kind": "user",
               "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"}})
    };
    let change = |thread: &ThreadId, key: &str| {
        json!({"type": "change_thread", "reqId": key, "clientRequestId": key,
               "threadId": thread, "modelSelection": xhigh})
    };
    let create = |key: &str| {
        json!({"type": "create_bot", "reqId": key, "clientRequestId": key, "name": "Ops",
               "purpose": "deploys", "face": {"shape": "round", "color": "#224466", "goat": false},
               "modelSelection": xhigh})
    };

    // Off (legacy clients): the option is dropped and the pick lands.
    let off = command(&host, new_thread("t-off"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    command(&host, change(&off, "c-off")).await.unwrap();
    let card = host.store().card(&off).unwrap();
    assert_eq!(card.engine.model_selection.model, "gpt-6.2-astra");
    assert_eq!(card.engine.model_selection.options, None);
    command(&host, create("b-off")).await.unwrap();
    // A one-reply override is refused, never ignored.
    let refused = refusal(
        command(
            &host,
            send(
                &off,
                "ov-off",
                "hi",
                Some(json!({"selection": {"instanceId": "codex", "model": "gpt-6.2-astra"}})),
            ),
        )
        .await,
    );
    assert_eq!(refused.reason, "not_available");
    assert_eq!(host.store().fold(&off).unwrap().counters.inputs, 0);

    // On: refused as options_unsupported, naming the option; nothing changed.
    super::set_enabled(&host, true);
    let on = command(&host, new_thread("t-on"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refused = refusal(command(&host, change(&on, "c-on")).await);
    assert_eq!(refused.reason, "not_available");
    assert_eq!(
        details_reason(&refused),
        ModelUnavailableReason::OptionsUnsupported
    );
    assert_eq!(
        refused.details.as_ref().unwrap()["unsupportedOptions"],
        json!(["reasoningEffort"])
    );
    assert_eq!(
        host.store().card(&on).unwrap().engine.model_selection,
        sel("codex", "gpt-6.1-terra")
    );
    let bots_before = host.bots_snapshot().len();
    let refused = refusal(command(&host, create("b-on")).await);
    assert_eq!(
        details_reason(&refused),
        ModelUnavailableReason::OptionsUnsupported
    );
    assert_eq!(host.bots_snapshot().len(), bots_before);
    // An override whose options the model does not offer is refused the same way.
    let refused = refusal(
        command(
            &host,
            send(&on, "ov-on", "hi", Some(json!({"selection": xhigh}))),
        )
        .await,
    );
    assert_eq!(
        details_reason(&refused),
        ModelUnavailableReason::OptionsUnsupported
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_falls_back_only_to_an_approved_backup_whose_check_passes() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    // Only an older version of the bots' family is here.
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    let own = sel("codex", "gpt-6.3-astra");
    let bare = member(&host, "Bare", own.clone());
    let backed = member(&host, "Backed", own.clone());
    let legacy = member(&host, "Legacy", own.clone());
    command(
        &host,
        json!({"type": "update_bot", "reqId": "u", "clientRequestId": "u", "botId": backed.bot_id,
               "approvedFallbacks": [{"selection": {"instanceId": "codex", "model": "gpt-6.1-terra"}}]}),
    )
    .await
    .unwrap();

    // Off: the bot sends on its own model as before (the policy changes nothing).
    command(&host, send(&legacy.session_thread_id, "l", "hi", None))
        .await
        .unwrap();
    eventually("the legacy turn ran", || {
        finished_runs(&host, &legacy.session_thread_id).len() == 1
    })
    .await;
    assert_eq!(
        turn_models(&codex, &legacy.session_thread_id)[0].1,
        "gpt-6.3-astra"
    );
    assert_eq!(
        accepted_runs(&host, &legacy.session_thread_id)[0].actual_execution,
        None,
        "nothing new is written with the policy off"
    );

    super::set_enabled(&host, true);
    // No approved backup: nothing is sent, and the run says why.
    command(&host, send(&bare.session_thread_id, "b", "hi", None))
        .await
        .unwrap();
    eventually("the bare run failed", || {
        finished_runs(&host, &bare.session_thread_id).len() == 1
    })
    .await;
    let failed = &finished_runs(&host, &bare.session_thread_id)[0];
    assert_eq!(failed.outcome, goat2_contracts::RunOutcome::Failed);
    let why = failed.model_unavailable.as_deref().expect("structured");
    assert_eq!(why.reason, ModelUnavailableReason::ModelUnavailable);
    assert_eq!(why.selection, own);
    assert!(turn_models(&codex, &bare.session_thread_id).is_empty());
    let resend = host
        .store()
        .fold(&bare.session_thread_id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
        .expect("the person can resend once the model is back");
    assert!(
        resend.summary.starts_with("The model could not run here"),
        "{}",
        resend.summary
    );

    // The approved backup runs this reply; the bot keeps its own model.
    command(&host, send(&backed.session_thread_id, "k", "hi", None))
        .await
        .unwrap();
    eventually("the backed turn ran", || {
        finished_runs(&host, &backed.session_thread_id).len() == 1
    })
    .await;
    assert_eq!(
        turn_models(&codex, &backed.session_thread_id)[0].1,
        "gpt-6.1-terra"
    );
    let accepted = accepted_runs(&host, &backed.session_thread_id);
    let actual = accepted[0].actual_execution.as_deref().expect("recorded");
    let why = actual.fallback_reason.as_ref().expect("a fallback");
    assert_eq!(why.kind, FallbackKind::ApprovedFallback);
    assert_eq!(why.default_selection, own);
    assert_eq!(
        why.unavailable.as_ref().map(|u| u.reason.clone()),
        Some(ModelUnavailableReason::ModelUnavailable)
    );
    assert_eq!(
        host.bot(&backed.bot_id).unwrap().default_model_selection,
        own
    );
    assert_eq!(
        host.store()
            .card(&backed.session_thread_id)
            .unwrap()
            .engine
            .model_selection,
        own
    );
    host.shutdown().await;
}

/// Review r1 P1: the send-time check verifies the bot's own model as the catalog runs it (here a
/// newer version of its family); that verified slug is what reaches the driver, not the saved one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_sends_its_own_model_as_the_check_verified_it() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(&[
        m("gpt-6.1-terra", true),
        m("gpt-6.2-astra", false),
    ])));
    let host = started(dir.path(), &[("codex", codex.clone())]).await;
    catalog(&host, "rp-1", "codex", 2).await;
    super::set_enabled(&host, true);
    // Saved before the catalog had it: the catalog runs this family's newer version.
    let saved = sel("codex", "gpt-6-astra");
    let bot = member(&host, "Scout", saved.clone());
    let tid = bot.session_thread_id.clone();
    command(&host, send(&tid, "k", "hi", None)).await.unwrap();
    eventually("the turn ran", || finished_runs(&host, &tid).len() == 1).await;
    assert_eq!(turn_models(&codex, &tid)[0].1, "gpt-6.2-astra");
    let accepted = accepted_runs(&host, &tid);
    let actual = accepted[0].actual_execution.as_deref().expect("recorded");
    assert_eq!(actual.requested, sel("codex", "gpt-6.2-astra"));
    assert_eq!(
        actual.fallback_reason, None,
        "its own model, not a fallback"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_provider_needs_consent_and_is_not_run_here() {
    let dir = tempfile::tempdir().unwrap();
    let codex = FakeEngine::new(Default::default());
    codex.set_probe(Ok(probe(&[m("gpt-6.1-terra", true)])));
    let claude = FakeEngine::new(Default::default());
    claude.set_probe(Ok(probe(&[m("claude-opus-5-5", true)])));
    let host = started(
        dir.path(),
        &[("codex", codex.clone()), ("claudeAgent", claude.clone())],
    )
    .await;
    catalog(&host, "rp-1", "claudeAgent", 1).await;
    super::set_enabled(&host, true);
    let bot = member(&host, "Scout", sel("codex", "gpt-6.1-terra"));
    let tid = bot.session_thread_id.clone();
    let opus = json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"});
    let consent = |scope: &str| json!({"fromProvider": "codex", "selection": opus, "consentedAt": "2026-12-05T01:00:00Z", "scope": scope});
    let update = |key: &str, entry: Value| {
        json!({"type": "update_bot", "reqId": key, "clientRequestId": key, "botId": bot.bot_id,
               "approvedFallbacks": [entry]})
    };

    let refused = refusal(command(&host, update("u1", json!({"selection": opus}))).await);
    assert_eq!(refused.reason, "invalid_request");
    let refused = refusal(
        command(
            &host,
            update(
                "u2",
                json!({"selection": opus, "consent": consent("one_reply")}),
            ),
        )
        .await,
    );
    assert_eq!(refused.reason, "invalid_request");
    assert!(host.bot(&bot.bot_id).unwrap().approved_fallbacks.is_empty());
    command(
        &host,
        update(
            "u3",
            json!({"selection": opus, "consent": consent("bot_fallback")}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(host.bot(&bot.bot_id).unwrap().approved_fallbacks.len(), 1);

    // Review r1 P2: a model change alone is checked against the kept backups too. Moving the bot
    // to claude makes its consented claude backup the bot's own model, and a same-provider codex
    // backup would cross providers without consent: both refused before anything is written.
    let terra = json!({"selection": {"instanceId": "codex", "model": "gpt-6.1-terra"}});
    let other = member(&host, "Other", sel("codex", "gpt-6.2-astra"));
    command(
        &host,
        json!({"type": "update_bot", "reqId": "ob1", "clientRequestId": "ob1", "botId": other.bot_id,
               "approvedFallbacks": [terra]}),
    )
    .await
    .unwrap();
    let to_claude = |key: &str, bot: &goat2_contracts::BotProfile| {
        json!({"type": "update_bot", "reqId": key, "clientRequestId": key, "botId": bot.bot_id,
               "defaultModelSelection": opus})
    };
    for (key, target) in [("d1", &bot), ("d2", &other)] {
        let refused = refusal(command(&host, to_claude(key, target)).await);
        assert_eq!(refused.reason, "invalid_request", "{refused:?}");
        let kept = host.bot(&target.bot_id).unwrap();
        assert_eq!(kept.default_model_selection.instance_id.as_str(), "codex");
        assert_eq!(
            host.store()
                .card(&target.session_thread_id)
                .unwrap()
                .engine
                .provider_instance_id
                .as_str(),
            "codex"
        );
    }
    // The same through the bot's own thread (change_thread).
    let refused = refusal(
        command(
            &host,
            json!({"type": "change_thread", "reqId": "c1", "clientRequestId": "c1",
                   "threadId": other.session_thread_id, "modelSelection": opus}),
        )
        .await,
    );
    assert_eq!(refused.reason, "invalid_request", "{refused:?}");
    assert_eq!(
        host.bot(&other.bot_id)
            .unwrap()
            .default_model_selection
            .instance_id
            .as_str(),
        "codex"
    );
    // With the backups replaced in the same edit, the move is accepted.
    command(
        &host,
        json!({"type": "update_bot", "reqId": "d3", "clientRequestId": "d3", "botId": other.bot_id,
               "defaultModelSelection": opus, "approvedFallbacks": []}),
    )
    .await
    .unwrap();
    assert_eq!(
        host.bot(&other.bot_id)
            .unwrap()
            .default_model_selection
            .instance_id
            .as_str(),
        "claudeAgent"
    );

    // A one-reply override on another provider: consent first, then refused as not run here.
    let refused = refusal(
        command(
            &host,
            send(&tid, "o1", "hi", Some(json!({"selection": opus}))),
        )
        .await,
    );
    assert_eq!(refused.reason, "invalid_request");
    let refused = refusal(
        command(
            &host,
            send(
                &tid,
                "o2",
                "hi",
                Some(json!({"selection": opus, "consent": consent("one_reply")})),
            ),
        )
        .await,
    );
    assert_eq!(refused.reason, "not_available");
    assert_eq!(
        details_reason(&refused),
        ModelUnavailableReason::CrossProviderUnsupported
    );
    assert!(
        host.store()
            .fold(&tid)
            .is_none_or(|f| f.counters.inputs == 0)
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistence_refuses_unsupported_start_and_change_even_with_policy_off() {
    let dir = tempfile::tempdir().unwrap();
    let driver = goat2_contracts::EngineDriver::Codex.driver_kind();
    let engine = FakeEngine::new(Default::default());
    engine.set_probe(Ok(probe(&[m("standard", true)])));
    let host = started(dir.path(), &[(driver, engine)]).await;
    catalog(&host, "refresh", driver, 1).await;
    super::set_enabled(&host, false);
    let selection = sel(driver, "standard");
    let start = |key: &str, model: Value| {
        json!({
            "type":"start_thread", "kind":"user", "reqId": key, "clientRequestId": key,
            "modelSelection":model
        })
    };
    let tid = command(&host, start("plain", json!(selection)))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    for (index, option) in [
        json!({"id":"persistenceMode","value":true}),
        json!({"id":"persistenceMode","value":"true"}),
        json!({"id":"reasoningEffort","value":"persistent"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut requested = json!(selection);
        requested["options"] = json!([option]);
        let key = format!("change-{index}");
        refusal(
            command(
                &host,
                json!({
                    "type":"change_thread", "threadId":tid, "reqId":key, "clientRequestId":key,
                    "modelSelection":requested
                }),
            )
            .await,
        );
        assert_eq!(
            host.store().card(&tid).unwrap().engine.model_selection,
            selection
        );
        refusal(command(&host, start(&format!("start-{index}"), requested)).await);
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistence_is_thread_only_and_disable_survives_catalog_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let driver = goat2_contracts::EngineDriver::Codex.driver_kind();
    let engine = FakeEngine::new(Default::default());
    let mut supported = m("standard", true);
    supported
        .capabilities
        .as_mut()
        .unwrap()
        .option_descriptors
        .as_mut()
        .unwrap()
        .push(
            serde_json::from_value(json!({
                "type":"boolean","id":"persistenceMode","label":"Persistence"
            }))
            .unwrap(),
        );
    engine.set_probe(Ok(probe(&[supported])));
    let host = started(dir.path(), &[(driver, engine.clone())]).await;
    catalog(&host, "ready", driver, 1).await;
    let pick = |enabled: bool| {
        json!({"instanceId":driver,"model":"standard","options":[
            {"id":"reasoningEffort","value":"high"},{"id":"persistenceMode","value":enabled}
        ]})
    };
    let bot = member(&host, "Scout", sel(driver, "standard"));
    command(&host, json!({
        "type":"change_thread", "threadId":bot.session_thread_id, "reqId":"enable","clientRequestId":"enable",
        "modelSelection":pick(true)
    })).await.unwrap();
    assert_eq!(
        json!(
            host.store()
                .card(&bot.session_thread_id)
                .unwrap()
                .engine
                .model_selection
        ),
        pick(true)
    );
    let default = host.bot(&bot.bot_id).unwrap().default_model_selection;
    assert_eq!(
        json!(default)["options"],
        json!([{"id":"reasoningEffort","value":"high"}])
    );
    let tid = command(
        &host,
        json!({
            "type":"start_thread", "kind":"user", "reqId":"new","clientRequestId":"new",
            "modelSelection":pick(true)
        }),
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    let saved = |id: &ThreadId| json!(host.store().card(id).unwrap().engine.model_selection);
    assert_eq!(saved(&tid), pick(true));
    let side = command(
        &host,
        json!({
            "type":"start_thread", "kind":"user", "reqId":"side","clientRequestId":"side",
            "sideChatOf":tid
        }),
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    assert_eq!(
        saved(&side)["options"],
        json!([{"id":"reasoningEffort","value":"high"}])
    );
    engine.set_probe(Ok(probe(&[m("standard", true), m("other", false)])));
    catalog(&host, "downgrade", driver, 2).await;
    super::set_enabled(&host, true);
    command(
        &host,
        json!({
            "type":"change_thread", "threadId":tid, "reqId":"off","clientRequestId":"off",
            "modelSelection":pick(false)
        }),
    )
    .await
    .unwrap();
    assert_eq!(saved(&tid), pick(false));
    command(&host, send(&tid, "dispatch", "ordinary", None))
        .await
        .unwrap();
    eventually("disabled thread dispatched", || {
        !accepted_runs(&host, &tid).is_empty()
    })
    .await;
    let accepted = accepted_runs(&host, &tid);
    let execution = accepted[0]
        .actual_execution
        .as_deref()
        .expect("recorded dispatch");
    assert_eq!(json!(execution.requested), pick(false));
    assert_eq!(saved(&tid), pick(false));
    host.shutdown().await;
}
