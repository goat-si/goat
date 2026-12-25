//! G16 H2 delivery gaps: a provider switch's handoff item is recorded \`ready\` (and clears
//! \`pendingHandoff\`) only on a turn whose prompt actually carries the handoff context, and an
//! input that arrives while the handoff still waits (a deferred bare \`/compact\` turn) is not
//! steered into the new provider's empty session but queued for the turn that delivers it.
//! v1 \`ContextHandoffDelivery.ts\` wraps the delivered turn whatever the session's personal
//! capabilities: the summary is the thread's own history, which its previous provider already had.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::bot::BotSessionCapabilities;
use goat2_contracts::{
    ClientFrame, EngineConfig, FollowUpMode, HandoffStatus, LogEvent, ModelSelection,
    ProviderInstanceId, RuntimeMode, ThreadCreated, ThreadId, ThreadKind, TurnItemBody,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

const HANDOFF_HEADER: &str = "Context handoff (full_thread_summary):";

async fn open(path: &Path, generation: u64, fake: &FakeEngine) -> Host {
    let opts = HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(
            path.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let (store, _) = LaneAStore::open(path).unwrap();
    let stall = StallRecorder::open(path).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

async fn command(host: &Host, frame: serde_json::Value) -> goat2_contracts::CommandValue {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    host.command(frame).await.unwrap()
}

async fn add_second_instance(host: &Host) {
    command(
        host,
        serde_json::json!({
            "type": "set_provider_instance", "reqId": "r", "clientRequestId": "instance-codex-2",
            "instanceId": "codex-2", "driver": "codex", "enabled": true,
            "displayName": "Account 2", "config": {}, "environment": [],
        }),
    )
    .await;
}

async fn send(host: &Host, id: &ThreadId, key: &str, text: &str, mode: &str) {
    command(
        host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": key,
            "threadId": id, "text": text, "mode": mode,
        }),
    )
    .await;
}

async fn switch(host: &Host, id: &ThreadId, key: &str) {
    command(
        host,
        serde_json::json!({
            "type": "change_thread", "reqId": "r", "clientRequestId": key, "threadId": id,
            "modelSelection": {"instanceId": "codex-2", "model": "gpt-6.1-terra"},
        }),
    )
    .await;
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn idle_after(host: &Host, id: &ThreadId, runs: u64) -> bool {
    host.store()
        .fold(id)
        .is_some_and(|f| f.active_run_id.is_none() && f.counters.runs >= runs)
}

fn ready_handoffs(host: &Host, id: &ThreadId) -> usize {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter(|l| {
            matches!(&l.event, LogEvent::ItemCompleted(done) if matches!(
                done.item.body,
                TurnItemBody::Handoff { handoff_status: HandoffStatus::Ready, .. }
            ))
        })
        .count()
}

/// A user thread whose capability ceiling withholds the person's context (a spawned worker,
/// side chat or fork with \`contextAwareness: false\`) still gets its own history after a switch.
#[tokio::test]
async fn a_thread_without_context_awareness_still_receives_its_own_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("thr_ceiling_no_personal");
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        store
            .create(
                &id,
                ThreadCreated {
                    capability_ceiling: Some(BotSessionCapabilities::NO_PERSONAL_CAPABILITIES),
                    kind: ThreadKind::User,
                    title: "ceiling".into(),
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
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: ProviderInstanceId::new("codex"),
                        model_selection: ModelSelection {
                            instance_id: ProviderInstanceId::new("codex"),
                            model: "gpt-6.1-terra".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }
    let fake = FakeEngine::new(FakeScript::default());
    let host = open(dir.path(), 1, &fake).await;
    add_second_instance(&host).await;
    send(
        &host,
        &id,
        "first",
        "TOKEN-alpha decided the schema",
        "followup",
    )
    .await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;
    switch(&host, &id, "switch").await;
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
    send(&host, &id, "next", "next question", "followup").await;
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    let prompt = fake.turn_texts(&id).pop().unwrap();
    assert_eq!(ready_handoffs(&host, &id), 1);
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert!(
        prompt.contains(HANDOFF_HEADER),
        "ready handoff never reached the engine: {prompt:?}"
    );
    assert!(prompt.contains("TOKEN-alpha"), "{prompt:?}");
    assert!(
        prompt.ends_with("\n\nUser message:\nnext question"),
        "{prompt:?}"
    );
    host.shutdown().await;
}

/// A bot without personal-memory access (organization trust) gets the restricted brief, which
/// has no handoff note: the switch's context must still reach the engine before \`ready\`.
#[tokio::test]
async fn a_restricted_bot_receives_the_handoff_its_brief_cannot_carry() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let (bot_id, tid) = {
        let host = open(dir.path(), 1, &fake).await;
        add_second_instance(&host).await;
        let created = command(
            &host,
            serde_json::json!({
                "type": "create_bot", "reqId": "r", "clientRequestId": "cb-org",
                "name": "Scout", "purpose": "Research",
                "face": {"shape": "square", "color": "#FF6B00", "goat": false},
                "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
            }),
        )
        .await;
        let (bot_id, tid) = (created.bot_id.unwrap(), created.thread_id.unwrap());
        send(
            &host,
            &tid,
            "b1",
            "ORG-TOKEN-beta picked the vendor",
            "followup",
        )
        .await;
        eventually("bot run 1 done", || idle_after(&host, &tid, 1)).await;
        host.shutdown().await;
        (bot_id, tid)
    };
    // The bot came from an organization: no personal capabilities, restricted brief.
    let file = dir.path().join("bots").join(format!("{bot_id}.json"));
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    record["trustOrigin"] = "organization".into();
    std::fs::write(&file, serde_json::to_vec_pretty(&record).unwrap()).unwrap();

    let fake = FakeEngine::new(FakeScript::default());
    let host = open(dir.path(), 2, &fake).await;
    switch(&host, &tid, "bot-switch").await;
    assert!(host.store().card(&tid).unwrap().handoff_pending.is_some());
    send(&host, &tid, "b2", "what did we pick?", "followup").await;
    eventually("bot run 2 done", || idle_after(&host, &tid, 2)).await;

    let prompt = fake.turn_texts(&tid).pop().unwrap();
    assert_eq!(ready_handoffs(&host, &tid), 1);
    assert!(
        prompt.contains(HANDOFF_HEADER),
        "ready handoff never reached the engine: {prompt:?}"
    );
    assert!(prompt.contains("ORG-TOKEN-beta"), "{prompt:?}");
    host.shutdown().await;
}

/// A message steered while the handoff waits behind a bare \`/compact\` would be answered by the
/// new provider's empty session and never get the context: it waits for the delivering turn.
#[tokio::test]
async fn a_steer_during_a_deferred_handoff_turn_waits_for_the_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = open(dir.path(), 1, &fake).await;
    add_second_instance(&host).await;
    let id = command(
        &host,
        serde_json::json!({
            "type": "start_thread", "reqId": "r", "clientRequestId": "start", "kind": "user",
            "title": "g16", "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
            "cwd": "/tmp", "text": "TOKEN-gamma chose postgres",
        }),
    )
    .await
    .thread_id
    .unwrap();
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;
    switch(&host, &id, "switch").await;
    fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    send(&host, &id, "compact", "/compact", "followup").await;
    eventually("compact turn running", || {
        fake.turn_texts(&id).last().map(String::as_str) == Some("/compact")
            && host
                .store()
                .fold(&id)
                .is_some_and(|f| f.active_run_id.is_some() && f.counters.runs >= 2)
    })
    .await;
    send(&host, &id, "steer", "what did we decide?", "steer").await;
    // The steer is decided before send_input answers (accept -> steer_now): no wait needed.
    let steered: Vec<FakeCall> = fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == &id))
        .collect();
    assert!(
        steered.is_empty(),
        "steered into the empty session: {steered:?}"
    );
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());

    fake.set_script(FakeScript::default());
    assert!(fake.finish_turn(&id, "compacted"));
    eventually("delivering turn done", || idle_after(&host, &id, 3)).await;
    let prompt = fake.turn_texts(&id).pop().unwrap();
    assert!(prompt.contains(HANDOFF_HEADER), "{prompt:?}");
    assert!(prompt.contains("TOKEN-gamma"), "{prompt:?}");
    assert!(
        prompt.ends_with("\n\nUser message:\nwhat did we decide?"),
        "{prompt:?}"
    );
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    host.shutdown().await;
}
