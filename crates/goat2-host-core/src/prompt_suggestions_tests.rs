use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, FollowUpMode, ModelSelection, RunId, RuntimeMode, ThreadCreated, ThreadId,
    ThreadKind,
};
use serde_json::json;

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::EngineFactory;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn open() -> (Host, FakeEngine, tempfile::TempDir) {
    let (host, mut fakes, dir) = open_with(&[("codex", &["gpt-6-luna"])]).await;
    (host, fakes.remove("codex").expect("the codex fake"), dir)
}

/// A started host whose providers are ready fakes, one per (instance id, catalog).
async fn open_with(
    providers: &[(&str, &[&str])],
) -> (Host, BTreeMap<String, FakeEngine>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    let (store, _) = LaneAStore::open(&path).unwrap();
    let mut fakes = BTreeMap::new();
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    for (id, models) in providers {
        let fake = FakeEngine::new(FakeScript::default());
        let models: Vec<_> = models
            .iter()
            .map(|m| json!({ "slug": m, "name": m, "isCustom": false, "capabilities": null }))
            .collect();
        fake.set_probe(Ok(serde_json::from_value(json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": models, "checkedAt": "2026-12-12T00:00:00Z"
        }))
        .unwrap()));
        factories.insert(
            (*id).to_owned(),
            Arc::new(fake.clone()) as Arc<dyn EngineFactory>,
        );
        fakes.insert((*id).to_owned(), fake);
    }
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host.providers_ready(Duration::from_secs(10))
        .await
        .expect("first provider list");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let list = host.inner.providers.current().unwrap_or_default();
            let checked = |(id, models): &(&str, &[&str])| {
                list.iter()
                    .any(|e| e.instance_id.as_str() == *id && e.probe.models.len() == models.len())
            };
            if providers.iter().all(checked) {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll (10 s) for every provider check to land
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("every provider checked");
    (host, fakes, dir)
}

fn create(host: &Host, id: &ThreadId) {
    host.create(
        id,
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "t".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        },
    )
    .unwrap();
}

fn event(value: serde_json::Value) -> goat2_contracts::LogEvent {
    serde_json::from_value(value).expect("a log event")
}

fn input(id: &str, from: &str, text: &str) -> goat2_contracts::LogEvent {
    event(json!({
        "type": "input.accepted", "inputId": id, "from": {"kind": from}, "mode": "followup",
        "text": text, "clientRequestId": format!("c-{id}")
    }))
}

/// A whole run as the log records it: the person's input, its start, the answer and the end.
fn run(host: &Host, thread: &ThreadId, n: u32, from: &str, outcome: &str) -> RunId {
    let (input_id, run_id) = (format!("in-{n}"), format!("run-{n}"));
    host.append(
        thread,
        vec![input(&input_id, from, "Fix the flaky retry test")],
    )
    .unwrap();
    host.append(
        thread,
        vec![
            event(json!({
                "type": "run.started", "runId": run_id, "inputIds": [input_id], "generation": 1,
                "engineRef": null
            })),
            event(json!({
                "type": "item.completed", "runId": run_id, "engineLocator": null,
                "item": {
                    "id": format!("a-{n}"), "threadId": thread, "runId": run_id,
                    "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                    "parentItemId": null, "ordinal": n, "status": "completed", "title": null,
                    "startedAt": null, "completedAt": null, "updatedAt": "2026-12-12T00:00:00Z",
                    "type": "assistant_message", "messageId": format!("m-{n}"),
                    "text": "Fixed the race in the retry loop.", "streaming": false
                }
            })),
            event(json!({ "type": "run.finished", "runId": run_id, "outcome": outcome })),
        ],
    )
    .unwrap();
    RunId::new(run_id)
}

async fn shown(host: &Host, thread: &ThreadId) -> Option<String> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(s) = host.prompt_suggestion(thread) {
                return s.text;
            }
            // discipline-allow: test-fixed-sleep bounded poll (10 s) for the suggestion to appear
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .ok()
}

/// Waits (bounded) until every task the host tracked since `mark` ended: the fallback ran to its
/// end, returned early or was aborted.
async fn settled(host: &Host, mark: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !host.tracked_finished_since(mark) {
            // discipline-allow: test-fixed-sleep bounded poll (20 s) for the fallback task to end
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the fallback task ended");
}

fn generate_calls(fake: &FakeEngine) -> usize {
    fake.calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::GenerateText { .. }))
        .count()
}

fn generated_models(fake: &FakeEngine) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::GenerateText { model, .. } => Some(model),
            _ => None,
        })
        .collect()
}

/// With the background model left on Auto, the fallback call runs on the shared lightweight chain
/// (goat2-host-kit lightweight_model): with no Codex or Claude provider, Antigravity's
/// gemini-4-hydrogen, ahead of Cursor, which v1's order alone would pick. A pinned
/// textGenerationModelSelection runs as pinned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fallback_call_runs_on_the_auto_lightweight_model_or_the_pinned_one() {
    let (host, fakes, _dir) = open_with(&[
        ("cursor", &["auto", "composer-2"]),
        ("antigravity", &["gemini-4-neon", "gemini-4-hydrogen"]),
    ])
    .await;
    let (cursor, antigravity) = (&fakes["cursor"], &fakes["antigravity"]);
    antigravity.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the full test suite"}))),
        Duration::ZERO,
    );
    cursor.set_text_answer(
        Some(Ok(json!({"suggestion": "Open a pull request"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s8");
    create(&host, &thread);
    run(&host, &thread, 1, "user", "completed");
    assert_eq!(
        shown(&host, &thread).await.as_deref(),
        Some("Run the full test suite")
    );
    assert_eq!(generated_models(antigravity), ["gemini-4-hydrogen"]);
    assert_eq!(generated_models(cursor), Vec::<String>::new());

    WsHost::command(
        &host,
        serde_json::from_value(json!({
            "type": "update_settings", "reqId": "r1", "clientRequestId": "c1",
            "textGenerationModelSelection": {"instanceId": "cursor", "model": "composer-2"}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    run(&host, &thread, 2, "user", "completed");
    assert_eq!(
        shown(&host, &thread).await.as_deref(),
        Some("Open a pull request")
    );
    assert_eq!(generated_models(cursor), ["composer-2"]);
    assert_eq!(generated_models(antigravity), ["gemini-4-hydrogen"]);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completed_person_run_gets_a_fallback_suggestion_that_clears_with_the_next_input() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the full test suite"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s1");
    create(&host, &thread);
    let first = run(&host, &thread, 1, "user", "completed");

    assert_eq!(
        shown(&host, &thread).await.as_deref(),
        Some("Run the full test suite")
    );
    let suggestion = WsHost::prompt_suggestion(&host, &thread).expect("shown to subscribers");
    assert_eq!(suggestion.source_run_id, first);
    let prompt = fake.calls().into_iter().find_map(|c| match c {
        FakeCall::GenerateText { prompt, .. } => Some(prompt),
        _ => None,
    });
    let prompt = prompt.expect("one background call");
    assert!(prompt.contains("Fix the flaky retry test") && prompt.contains("Fixed the race"));

    host.append(&thread, vec![input("in-9", "user", "next")])
        .unwrap();
    assert_eq!(
        host.prompt_suggestion(&thread),
        None,
        "a new input clears it at once"
    );
    // A late offer for the run that is no longer the last stays out.
    assert!(!host.offer_prompt_suggestion(&thread, &first, "Commit the fix", true));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_fallback_for_a_run_no_person_started_or_that_did_not_complete() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the tests"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s2");
    create(&host, &thread);
    let mark = host.tracked_tasks();
    run(&host, &thread, 1, "system", "completed");
    let failed = run(&host, &thread, 2, "user", "failed");
    settled(&host, mark).await;
    assert_eq!(generate_calls(&fake), 0);
    assert_eq!(host.prompt_suggestion(&thread), None);
    assert!(!host.offer_prompt_suggestion(&thread, &failed, "Retry it", true));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offers_pass_redaction_and_the_silence_filter_and_a_native_one_keeps_the_fallback_out() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Fallback text"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s3");
    create(&host, &thread);
    let mark = host.tracked_tasks();
    let done = run(&host, &thread, 1, "user", "completed");

    assert!(!host.offer_prompt_suggestion(&thread, &done, "Thanks!", true));
    assert!(!host.offer_prompt_suggestion(&thread, &done, "Should I commit?", true));
    let secret = format!("Use the key ghp_{}", "a1B2c3D4e5F6g7H8i9J0".repeat(2));
    assert_ne!(
        goat2_secret_redaction::redact_text(&secret),
        secret,
        "fixture holds a secret"
    );
    assert!(!host.offer_prompt_suggestion(&thread, &done, &secret, true));
    assert!(host.offer_prompt_suggestion(&thread, &done, "Commit the fix", true));

    settled(&host, mark).await;
    assert_eq!(
        generate_calls(&fake),
        0,
        "a stored native suggestion keeps the fallback out"
    );
    assert_eq!(
        host.prompt_suggestion(&thread).map(|s| s.text).as_deref(),
        Some("Commit the fix")
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_the_setting_off_clears_and_stops_suggestions() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Open a pull request"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s4");
    create(&host, &thread);
    run(&host, &thread, 1, "user", "completed");
    assert_eq!(
        shown(&host, &thread).await.as_deref(),
        Some("Open a pull request")
    );

    WsHost::command(
        &host,
        serde_json::from_value(json!({
            "type": "update_settings", "reqId": "r1", "clientRequestId": "c1",
            "promptSuggestions": false
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(host.prompt_suggestion(&thread), None);
    let mark = host.tracked_tasks();
    let next = run(&host, &thread, 2, "user", "completed");
    assert_eq!(host.tracked_tasks(), mark, "no fallback starts while off");
    assert!(!host.offer_prompt_suggestion(&thread, &next, "Open a pull request", true));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_input_while_the_fallback_call_runs_drops_its_answer() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the full test suite"}))),
        Duration::from_millis(1500),
    );
    let thread = ThreadId::new("thr-s5");
    create(&host, &thread);
    let mark = host.tracked_tasks();
    run(&host, &thread, 1, "user", "completed");
    // Wait (bounded) for the background call to start, then the person types on.
    tokio::time::timeout(Duration::from_secs(10), async {
        while generate_calls(&fake) == 0 {
            // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fallback call to start
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fallback call started");
    host.append(&thread, vec![input("in-9", "user", "next")])
        .unwrap();
    settled(&host, mark).await;
    assert_eq!(
        host.prompt_suggestion(&thread),
        None,
        "the aborted call's answer never shows"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn critical_pressure_skips_the_fallback_call() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the tests"}))),
        Duration::ZERO,
    );
    host.force_critical_pressure_for_tests();
    assert_eq!(host.pressure().level, crate::pressure::Level::Critical);
    let thread = ThreadId::new("thr-s6");
    create(&host, &thread);
    let mark = host.tracked_tasks();
    run(&host, &thread, 1, "user", "completed");
    assert!(host.tracked_tasks() > mark, "the fallback started");
    settled(&host, mark).await;
    assert_eq!(
        generate_calls(&fake),
        0,
        "no background call under critical pressure"
    );
    assert_eq!(host.prompt_suggestion(&thread), None);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_finishes_after_shutdown_starts_no_fallback() {
    let (host, fake, _dir) = open().await;
    fake.set_text_answer(
        Some(Ok(json!({"suggestion": "Run the tests"}))),
        Duration::ZERO,
    );
    let thread = ThreadId::new("thr-s7");
    create(&host, &thread);
    let weak = Arc::downgrade(&host.inner);
    host.shutdown().await;
    let tracked = host.tracked_tasks();
    run(&host, &thread, 1, "user", "completed");
    assert_eq!(
        host.tracked_tasks(),
        tracked,
        "no background task keeps a host that shut down"
    );
    drop(host);
    assert!(weak.upgrade().is_none(), "nothing retained the host");
}
