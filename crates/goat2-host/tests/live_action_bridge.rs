use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host_testkit as _;
use std::sync::Arc;
fn test_config(dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}

#[tokio::test]
async fn server_installs_live_actions() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        test_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    assert!(running.speech.live_action_port().is_some());
    running.shutdown().await;
}

use goat2_contracts::{
    ClientFrame, LiveV2Code, LiveV2Id as Id, LiveV2Input as Input, LiveV2WorkState as State,
    RequestKind, RequestOutcome, ThreadId,
};
use goat2_host::api::WsHost;
use goat2_host::engine::EngineEvent;
use goat2_host::speech::live_action::*;
use tokio::time::{Duration, timeout};

fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
fn principal(session: &str) -> LivePrincipal {
    LivePrincipal {
        session: id(session),
        epoch: id("1"),
        connection: id(&format!("conn:{session}")),
        subject: id("local:owner"),
    }
}
async fn create(r: &goat2_host::server::Running, cwd: &std::path::Path, key: &str) -> Id {
    let cmd = serde_json::from_value(serde_json::json!({
        "type":"start_thread","reqId":key,"clientRequestId":key,"kind":"user","title":key,
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":cwd
    }))
    .unwrap();
    let tid = r.host.command(cmd).await.unwrap().thread_id.unwrap();
    id(&format!("thread:{}", tid.as_str()))
}

async fn wait_for(sub: &mut LiveSubscription, job: &Id, state: State) -> u32 {
    timeout(Duration::from_secs(10), async {
        loop {
            if let LiveUpdate::Work(w) = sub.recv().await.unwrap()
                && w.job_id == *job
                && w.state == state
            {
                return w.revision;
            }
        }
    })
    .await
    .expect("timed out awaiting job state")
}

#[tokio::test]
async fn bound_send_replays_only_its_own_turn_and_survives_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
    let running =
        goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
            .await
            .unwrap();
    let port = running.speech.live_action_port().unwrap();
    let target = create(&running, cwd.path(), "one").await;
    let other = create(&running, cwd.path(), "two").await;
    let tid = ThreadId::new(target.as_str().strip_prefix("thread:").unwrap());
    let p = principal("call");
    let scope = port.resolve(&p, 1, &target).await.unwrap();
    let mut forged = scope.clone();
    forged.target = other.clone();
    assert!(port.authorize(&forged, LivePermission::Read).await.is_err());
    let mut impostor = p.clone();
    impostor.connection = id("different");
    assert!(port.resolve(&impostor, 1, &target).await.is_err());
    assert!(!port.capabilities(&scope).await.unwrap().can_save_summary);
    let mut sub = port.subscribe(&scope).await.unwrap();
    let goal = Input::new("thread.send:queue synthetic question").unwrap();
    let event = id("send");
    let w = port.propose(&scope, &event, &goal).await.unwrap();
    assert_eq!(w.state, State::NeedsConfirmation);
    assert_eq!(w.summary.as_ref().unwrap().as_str(), "synthetic question");
    assert_eq!(
        port.propose(&scope, &event, &goal).await.unwrap().job_id,
        w.job_id
    );
    assert!(
        port.propose(&scope, &event, &Input::new("different").unwrap())
            .await
            .is_err()
    );
    assert!(fake.turn_attempts().is_empty());
    let request = w.request_id.clone().unwrap();
    let accepted = port
        .decide(&scope, &id("approval"), &request, yes(&w))
        .await
        .unwrap();
    assert_eq!(accepted.state, State::Accepted);
    assert!(
        port.decide(&scope, &id("duplicate"), &request, yes(&w))
            .await
            .is_err()
    );
    let rev = wait_for(&mut sub, &w.job_id, State::Running).await;
    timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    let queued = port
        .propose(
            &scope,
            &id("queued"),
            &Input::new("thread.send:queue another").unwrap(),
        )
        .await
        .unwrap();
    let queued = port
        .decide(
            &scope,
            &id("queue-ok"),
            queued.request_id.as_ref().unwrap(),
            yes(&queued),
        )
        .await
        .unwrap();
    assert_eq!(queued.state, State::Accepted);
    let cancelled = port
        .cancel(&scope, &id("queue-cancel"), &queued.job_id)
        .await
        .unwrap();
    assert_eq!(cancelled.state, State::Cancelled);
    assert!(fake.active_turn(&tid).is_some());
    assert!(fake.emit(
        &tid,
        EngineEvent::RequestOpened {
            turn_id: fake.active_turn(&tid).unwrap(),
            key: "question".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Which?".into(),
            item: None
        }
    ));
    let ask = wait_for(&mut sub, &w.job_id, State::NeedsInput).await;
    assert!(ask > rev);
    let request_id = running.host.store().fold(&tid).unwrap().open_requests[0]
        .request_id
        .clone();
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "answer".into(),
            client_request_id: "answer".into(),
            thread_id: tid.clone(),
            request_id,
            outcome: RequestOutcome::Answered,
            text: Some("A".into()),
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    assert!(wait_for(&mut sub, &w.job_id, State::Running).await > ask);
    port.disconnect(&p).await;
    assert!(sub.recv().await.is_none());
    assert!(fake.finish_turn(&tid, "Done"));
    let next = port
        .resolve(&principal("reconnect"), 1, &target)
        .await
        .unwrap();
    let mut sub = port.subscribe(&next).await.unwrap();
    let replay = port.propose(&next, &event, &goal).await.unwrap();
    assert_eq!(replay.job_id, w.job_id);
    wait_for(&mut sub, &w.job_id, State::Succeeded).await;
    assert_eq!(fake.turn_attempts().len(), 1);
    assert_eq!(
        port.read(&next, LiveRead::CheckWork(w.job_id.clone()))
            .await
            .unwrap()
            .state,
        State::Succeeded
    );
    let pending = port.propose(&next, &id("new"), &goal).await.unwrap();
    let changed = port.resolve(&next.principal, 2, &other).await.unwrap();
    assert!(sub.recv().await.is_none());
    assert_eq!(
        port.authorize(&next, LivePermission::Decide).await,
        Err(LiveV2Code::ScopeChanged)
    );
    assert!(
        port.decide(
            &changed,
            &id("late"),
            pending.request_id.as_ref().unwrap(),
            yes(&pending)
        )
        .await
        .is_err()
    );
    assert!(
        port.read(&changed, LiveRead::CheckWork(w.job_id))
            .await
            .is_err()
    );
    port.disconnect(&changed.principal).await;
    drop(port);
    running.shutdown().await;
}

#[tokio::test]
async fn bounded_reads_reject_escapes_and_do_not_create_turns() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join("example.rs"), "fn synthetic() {}").unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let r = goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
        .await
        .unwrap();
    let port = r.speech.live_action_port().unwrap();
    let target = create(&r, cwd.path(), "projection").await;
    let s = port.resolve(&principal("read"), 1, &target).await.unwrap();
    let mut sub = port.subscribe(&s).await.unwrap();
    for q in [
        "thread.list",
        "thread.search projection",
        "thread.read",
        "thread.status",
        "host.status",
        "pull_request.list",
        "pull_request.checks",
        "pull_request.read",
        "mcp_server.list",
        "mcp_server.status absent",
        "workspace.list",
        "workspace.read example.rs",
        "workspace.search example",
        "repo.map",
        "memory.search synthetic",
    ] {
        let mut w = port
            .read(&s, LiveRead::Find(Input::new(q).unwrap()))
            .await
            .unwrap_or_else(|e| panic!("{q}: {e:?}"));
        if w.state == State::Running {
            wait_for(&mut sub, &w.job_id, State::Succeeded).await;
            w = port.read(&s, LiveRead::CheckWork(w.job_id)).await.unwrap();
        }
        assert_eq!(w.state, State::Succeeded, "{q}");
        let proposal = port
            .propose(&s, &id(q), &Input::new(q).unwrap())
            .await
            .unwrap();
        assert!(proposal.request_id.is_none());
        assert!(
            matches!(proposal.state, State::Running | State::Succeeded),
            "{q}"
        );
        wait_for(&mut sub, &proposal.job_id, State::Succeeded).await;
        let final_card = port
            .read(&s, LiveRead::CheckWork(proposal.job_id))
            .await
            .unwrap();
        assert_eq!(final_card.title, w.title, "{q}");
        assert_eq!(final_card.state, State::Succeeded, "{q}");
        assert!(w.summary.as_ref().unwrap().as_str().chars().count() <= 240);
        if q.starts_with("workspace.read") {
            assert!(w.summary.unwrap().as_str().contains("synthetic"))
        }
    }
    for q in [
        "workspace.read ../example.rs",
        "workspace.read .git/config",
        "workspace.read /etc/passwd",
    ] {
        assert!(
            port.propose(&s, &id(q), &Input::new(q).unwrap())
                .await
                .is_err()
        );
        assert!(
            port.read(&s, LiveRead::Find(Input::new(q).unwrap()))
                .await
                .is_err()
        )
    }
    assert!(fake.turn_attempts().is_empty());
    port.disconnect(&s.principal).await;
    r.shutdown().await;
}

#[tokio::test]
async fn queued_send_sees_prior_question_and_rejects_edited_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
    let r = goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
        .await
        .unwrap();
    let port = r.speech.live_action_port().unwrap();
    let target = create(&r, cwd.path(), "blocked").await;
    let tid = ThreadId::new(target.as_str().strip_prefix("thread:").unwrap());
    let scope = port
        .resolve(&principal("blocked"), 1, &target)
        .await
        .unwrap();
    let send = async |key: &str| {
        let w = port
            .propose(&scope, &id(key), &Input::new(key).unwrap())
            .await
            .unwrap();
        port.decide(
            &scope,
            &id(&format!("ok-{key}")),
            w.request_id.as_ref().unwrap(),
            yes(&w),
        )
        .await
        .unwrap()
    };
    send("first").await;
    timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert!(fake.emit(
        &tid,
        EngineEvent::RequestOpened {
            turn_id: fake.active_turn(&tid).unwrap(),
            key: "blocking".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Which?".into(),
            item: None
        }
    ));
    timeout(Duration::from_secs(10), async {
        while r.host.store().fold(&tid).unwrap().open_requests.is_empty() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    let queued = send("second").await;
    let blocked = port
        .read(&scope, LiveRead::CheckWork(queued.job_id.clone()))
        .await
        .unwrap();
    let row = r.host.queue_snapshot(&tid).unwrap().queued_inputs.remove(0);
    r.host
        .command(ClientFrame::EditQueued {
            machine: None,
            thread_id: tid.clone(),
            req_id: "edit".into(),
            client_request_id: "edit".into(),
            input_id: row.input_id,
            text: "edited".into(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    assert!(
        port.cancel(&scope, &id("cancel"), &queued.job_id)
            .await
            .is_err()
    );
    assert_eq!(
        r.host.queue_snapshot(&tid).unwrap().queued_inputs[0].text,
        "edited"
    );
    assert_eq!(blocked.state, State::NeedsInput);
    port.disconnect(&scope.principal).await;
    r.shutdown().await;
}

#[tokio::test]
async fn declined_steers_keep_their_job_through_cancellation_and_followup() {
    use goat2_host::engine::SteerResult;
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
    let r = goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
        .await
        .unwrap();
    let port = r.speech.live_action_port().unwrap();
    let target = create(&r, cwd.path(), "steer").await;
    let s = port.resolve(&principal("steer"), 1, &target).await.unwrap();
    let tid = ThreadId::new(s.target.as_str());
    let mut sub = port.subscribe(&s).await.unwrap();
    let send = async |key: &str, text: &str| {
        let p = port
            .propose(&s, &id(key), &Input::new(text).unwrap())
            .await
            .unwrap();
        port.decide(
            &s,
            &id(&format!("confirm-{key}")),
            p.request_id.as_ref().unwrap(),
            yes(&p),
        )
        .await
        .unwrap()
    };
    let first = send("start", "first").await;
    wait_for(&mut sub, &first.job_id, State::Running).await;
    let active = async |prior: Option<String>| {
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(turn) = fake.active_turn(&tid)
                    && Some(&turn) != prior.as_ref()
                {
                    return turn;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    };
    let first_turn = active(None).await;
    for key in ["cancelled", "followup"] {
        fake.push_steer_result(
            &tid,
            SteerResult::Declined {
                reason: "busy".into(),
            },
        );
        let w = send(key, &format!("thread.send:steer {key}")).await;
        let queue = r.host.queue_snapshot(&tid).unwrap();
        assert_eq!(queue.queued_inputs.len(), 1);
        assert_eq!(
            queue.queued_inputs[0].mode,
            goat2_contracts::InputMode::Followup
        );
        let check = port
            .read(&s, LiveRead::CheckWork(w.job_id.clone()))
            .await
            .unwrap();
        assert_eq!(check.state, State::Accepted);
        if key == "cancelled" {
            let result = port.cancel(&s, &id("cancel"), &w.job_id).await.unwrap();
            assert_eq!(result.state, State::Cancelled);
            assert!(
                r.host
                    .queue_snapshot(&tid)
                    .unwrap()
                    .queued_inputs
                    .is_empty()
            );
        } else {
            assert!(fake.finish_turn(&tid, "first finished"));
            active(Some(first_turn.clone())).await;
            wait_for(&mut sub, &w.job_id, State::Running).await;
            assert!(fake.finish_turn(&tid, "second finished"));
            wait_for(&mut sub, &w.job_id, State::Succeeded).await;
            assert_eq!(fake.turn_attempts().len(), 2);
        }
    }
    port.disconnect(&s.principal).await;
    r.shutdown().await;
}

#[path = "live_action_bridge/live_v2.rs"]
mod live_v2;
#[path = "pen_support/pen_client.rs"]
mod pen_client;

fn yes(work: &goat2_contracts::LiveV2Work) -> LiveDecision {
    LiveDecision::Approve(work.approval.as_ref().map(|a| a.digest.clone()))
}
