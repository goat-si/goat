//! G16 H1 (v1 ProviderSwitchService / ProviderSessionTransitionPolicy @916b5ccc1b2): a started
//! thread moves to another provider instance through a context handoff when both drivers support
//! it. The move is written while the thread is idle; one asked for during a run is refused. Delivering
//! the handoff is H2.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, InputMode, LogEvent, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn setup(script: FakeScript) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        provider_handoff: true,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(script);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    add_instance(&host, "codex-2", true).await;
    (host, fake, dir)
}

async fn add_instance(host: &Host, id: &str, enabled: bool) {
    host.command(ClientFrame::SetProviderInstance {
        custom_models: None,
        req_id: "r".into(),
        client_request_id: format!("instance-{id}-{enabled}"),
        instance_id: id.into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
    })
    .await
    .unwrap();
}

fn selection(instance: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    }
}

fn change(id: &ThreadId, key: &str, instance: &str) -> ClientFrame {
    ClientFrame::ChangeThread {
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        model_selection: Some(selection(instance)),
        runtime_mode: None,
        follow_up_mode: None,
    }
}

fn send(id: &ThreadId, key: &str) -> ClientFrame {
    ClientFrame::SendInput {
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: "go".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn started_thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        attachments: None,
        machine: None,
        project_id: None,
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("g16".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(selection("codex")),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

fn switches(host: &Host, id: &ThreadId) -> Vec<goat2_contracts::ProviderSwitched> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::ProviderSwitched(s) => Some(*s),
            _ => None,
        })
        .collect()
}

fn idle(host: &Host, id: &ThreadId) -> bool {
    host.store()
        .fold(id)
        .is_some_and(|f| f.active_run_id.is_none() && f.counters.runs > 0)
}

#[tokio::test]
async fn an_idle_started_thread_switches_and_the_handoff_waits() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    assert!(
        card.engine_ref.is_none(),
        "the old native session never resumes"
    );
    let pending = card.handoff_pending.expect("handoff pending");
    let switched = switches(&host, &id);
    assert_eq!(switched.len(), 1);
    assert_eq!(switched[0].context_handoff_id, pending.context_handoff_id);
    assert_eq!(switched[0].from_provider_instance_id.to_string(), "codex");
    assert!(
        fake.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if *thread_id == id)),
        "the old instance's session ended"
    );
    // A second switch while the first is pending is refused.
    let refused = host
        .command(change(&id, "again", "codex"))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "handoff_pending");
    assert_eq!(switches(&host, &id).len(), 1);
}

#[tokio::test]
async fn a_switch_during_a_run_is_refused_and_changes_nothing() {
    let script = FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    };
    let (host, fake, _dir) = setup(script).await;
    let id = started_thread(&host).await;
    eventually("running", || fake.active_turn(&id).is_some()).await;
    let before = host.store().card(&id).unwrap().engine.runtime_mode;
    let wanted = if before == goat2_contracts::RuntimeMode::FullAccess {
        goat2_contracts::RuntimeMode::ApprovalRequired
    } else {
        goat2_contracts::RuntimeMode::FullAccess
    };
    let mut frame = change(&id, "switch", "codex-2");
    if let ClientFrame::ChangeThread { runtime_mode, .. } = &mut frame {
        *runtime_mode = Some(wanted);
    }
    let refused = host.command(frame).await.unwrap_err();
    assert_eq!(refused.reason, "thread_running");
    // Nothing moved and the other settings in the same command were not applied either.
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex");
    assert_eq!(card.engine.runtime_mode, before);
    fake.finish_turn(&id, "done");
    eventually("first run done", || idle(&host, &id)).await;
    assert!(switches(&host, &id).is_empty());
    // Once idle the same move goes through.
    host.command(change(&id, "switch-2", "codex-2"))
        .await
        .unwrap();
    assert_eq!(switches(&host, &id).len(), 1);
}

/// A native fork has an engine ref before its first input; the store counts that as started
/// (lane A 0c0e297e55a), so it moves like any started thread and is not fenced.
#[tokio::test]
async fn a_native_fork_without_input_switches() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let source = started_thread(&host).await;
    eventually("first run done", || idle(&host, &source)).await;
    let engine = host.store().card(&source).unwrap().engine;
    let id = ThreadId::new("native-fork");
    host.store()
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                kind: ThreadKind::User,
                title: "fork".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: Some(goat2_contracts::EngineRef {
                    driver: goat2_contracts::EngineDriver::Codex,
                    id: "native-target".into(),
                }),
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            },
        )
        .unwrap();
    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    assert_eq!(switches(&host, &id).len(), 1);
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    assert_eq!(card.engine_ref, None);
    // Not fenced: the fork's first input runs on the new instance.
    host.command(send(&id, "first")).await.unwrap();
    eventually("fork ran on codex-2", || {
        fake.start_targets()
            .last()
            .cloned()
            .flatten()
            .is_some_and(|t| t.instance_id.to_string() == "codex-2")
    })
    .await;
}

#[tokio::test]
async fn without_handoff_support_the_provider_stays_locked() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.sessions.supports_provider_switching_via_handoff = false;
    fake.set_capabilities(caps);
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    let refused = host
        .command(change(&id, "switch", "codex-2"))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "This thread runs on Codex. Start a new thread to use Codex (Account 2)."
    );
    assert!(switches(&host, &id).is_empty());
}

#[tokio::test]
async fn a_turned_off_target_is_refused() {
    let (host, _fake, _dir) = setup(FakeScript::default()).await;
    add_instance(&host, "codex-2", false).await;
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    let refused = host
        .command(change(&id, "switch", "codex-2"))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "provider codex-2 is turned off in settings"
    );
    assert!(switches(&host, &id).is_empty());
}
