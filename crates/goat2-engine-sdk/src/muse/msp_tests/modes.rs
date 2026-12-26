//! In-session mode changes, workspace roots and provider routing.

use goat2_contracts::EngineDriver;
use goat2_engine_api::ProgramStatus;

use super::*;

fn approval_modes(fixture: &Fixture) -> Vec<String> {
    fixture
        .frames("session/setApprovalMode")
        .iter()
        .map(|params| params["mode"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn set_config_changes_the_approval_mode_and_model_in_place() {
    let fixture = Fixture::new(json!({}));
    let handle = fixture.start(RuntimeMode::ApprovalRequired).await;
    let config = async |mode| handle.session.set_config(&settings(mode)).await;
    config(RuntimeMode::ApprovalRequired).await.unwrap();
    assert!(approval_modes(&fixture).is_empty(), "nothing to change");
    config(RuntimeMode::AutoAcceptEdits).await.unwrap();
    config(RuntimeMode::Auto).await.unwrap();
    config(RuntimeMode::ApprovalRequired).await.unwrap();
    assert_eq!(approval_modes(&fixture), ["onRequest", "promptUnmatched"]);

    let mut other = settings(RuntimeMode::ApprovalRequired);
    other.model_selection = model("muse-b");
    handle.session.set_config(&other).await.unwrap();
    assert_eq!(
        fixture.frames("session/setModel")[0]["model"],
        json!({ "modelId": "muse-b", "providerId": "meta" })
    );
    // The sandbox is a launch flag, so full access needs another process.
    assert!(config(RuntimeMode::FullAccess).await.is_err());
    assert_eq!(approval_modes(&fixture).len(), 2);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_turn_applies_its_mode_first_and_a_refused_change_never_runs() {
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[completed()]] } }));
    let mut handle = fixture.start(RuntimeMode::AutoAcceptEdits).await;
    assert_eq!(
        fixture.frames("session/start")[0]["approvalMode"],
        "onRequest"
    );
    start_turn(&handle, "go", RuntimeMode::ApprovalRequired).await;
    until(&mut handle, finished).await;
    assert_eq!(approval_modes(&fixture), ["promptUnmatched"]);
    handle.session.shutdown().await;

    // Muse refuses the change, or reports another mode in effect: a stricter mode must hold first.
    for scenario in [
        json!({ "errors": { "session/setApprovalMode": "commandRejected" } }),
        json!({ "results": { "session/setApprovalMode": { "effectiveMode": { "mode": "onRequest" } } } }),
    ] {
        let fixture = Fixture::new(scenario);
        let handle = fixture.start(RuntimeMode::Auto).await;
        let refused = handle
            .session
            .start_turn(input("go"), &settings(RuntimeMode::ApprovalRequired))
            .await;
        assert!(
            matches!(refused, TurnStartResult::Declined { .. }),
            "{refused:?}"
        );
        assert!(fixture.frames("turn/start").is_empty());
        assert!(!handle.session.has_pending_background_work());
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn crossing_the_sandbox_boundary_asks_for_a_new_process() {
    for (from, to) in [
        (RuntimeMode::FullAccess, RuntimeMode::ApprovalRequired),
        (RuntimeMode::Auto, RuntimeMode::FullAccess),
    ] {
        let fixture = Fixture::new(json!({}));
        let handle = fixture.start(from).await;
        assert_eq!(handle.session.program_status(), ProgramStatus::Current);
        let refused = handle.session.start_turn(input("go"), &settings(to)).await;
        assert!(
            matches!(&refused, TurnStartResult::Declined { reason } if reason.contains("fresh Muse host")),
            "{refused:?}"
        );
        assert!(approval_modes(&fixture).is_empty() && fixture.frames("turn/start").is_empty());
        // The host replaces a stale idle session before its next turn.
        assert_eq!(handle.session.program_status(), ProgramStatus::Stale);
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn every_workspace_folder_is_sent_once() {
    let fixture = Fixture::new(json!({}));
    let cwd = fixture.root.to_string_lossy().into_owned();
    let extra = fixture.root.join("extra").to_string_lossy().into_owned();
    let mut spec = fixture.spec(RuntimeMode::FullAccess);
    spec.engine.additional_workspace_roots = Some(vec![
        extra.clone(),
        format!("{cwd}/"),
        " ".into(),
        extra.clone(),
    ]);
    let handle = MuseFactory::new().start(spec).await.unwrap();
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    assert_eq!(
        fixture.frames("turn/start")[0]["workspaceRoots"],
        json!([cwd, extra])
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_provider_comes_from_the_launch_and_the_catalog() {
    let catalog = json!({ "providerId": "gateway", "models": [
        { "providerId": "gateway", "modelId": "muse-a" },
        { "providerId": "other", "modelId": "elsewhere" },
    ] });
    let mut fixture = Fixture::new(json!({ "models": catalog }));
    fixture.args = vec!["--provider".into(), "custom".into()];
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    assert_eq!(fixture.frames("session/start")[0]["providerId"], "gateway");
    let mut other = settings(RuntimeMode::FullAccess);
    other.model_selection = model("muse-b");
    handle.session.set_config(&other).await.unwrap();
    assert_eq!(
        fixture.frames("session/setModel")[0]["model"]["providerId"],
        "gateway"
    );
    handle.session.shutdown().await;

    let probe = MuseFactory::new()
        .probe_instance(&fixture.target())
        .await
        .unwrap();
    let slugs: Vec<_> = probe.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["muse-a"]);

    // No catalog: the launch flag itself. No flag: Meta, whatever else the host could route to.
    let mut fixture = Fixture::new(json!({ "errors": { "model/list": "internal" } }));
    fixture.args = vec!["--provider=custom".into()];
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    assert_eq!(fixture.frames("session/start")[0]["providerId"], "custom");
    handle.session.shutdown().await;
    let fixture = Fixture::new(json!({}));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    assert_eq!(fixture.frames("session/start")[0]["providerId"], "meta");
    assert_eq!(handle.engine_ref.driver, EngineDriver::Muse);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn no_other_change_gets_between_a_turns_mode_and_the_turn() {
    use goat2_engine_api::{SendGate, SendPermit, SendRefused};
    use std::sync::Arc;
    use tokio::sync::Notify;
    #[derive(Default)]
    struct Held {
        asked: Notify,
        open: Notify,
    }
    #[async_trait::async_trait]
    impl SendGate for Held {
        async fn acquire(&self) -> Result<SendPermit, SendRefused> {
            self.asked.notify_one();
            self.open.notified().await;
            Ok(SendPermit::new(()))
        }
    }
    let fixture = Fixture::new(json!({}));
    let handle = fixture.start(RuntimeMode::Auto).await;
    let gate = Arc::new(Held::default());
    let strict = settings(RuntimeMode::ApprovalRequired);
    let loose = settings(RuntimeMode::Auto);
    let held: Arc<dyn SendGate> = Arc::clone(&gate) as Arc<dyn SendGate>;
    let start = handle
        .session
        .start_turn_gated(input("go"), &strict, Some(held));
    let change = async {
        // The turn's mode is set and its start waits to be written.
        gate.asked.notified().await;
        let change = handle.session.set_config(&loose);
        tokio::pin!(change);
        let early = tokio::time::timeout(Duration::from_millis(200), &mut change).await;
        assert!(early.is_err(), "the change waits for the turn");
        gate.open.notify_one();
        change.await.unwrap();
    };
    let (started, ()) = tokio::join!(start, change);
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let log = std::fs::read_to_string(fixture.root.join("frames.jsonl")).unwrap();
    let order: Vec<_> = log
        .lines()
        .filter_map(|line| {
            ["promptUnmatched", "onRequest", "turn/start"]
                .into_iter()
                .find(|w| line.contains(w))
        })
        .collect();
    assert_eq!(
        order,
        ["onRequest", "promptUnmatched", "turn/start", "onRequest"]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_start_that_overlaps_a_change_never_undoes_it_and_can_be_stopped() {
    // The change holds the settings while Muse is slow to confirm it.
    let slow = json!({ "delayMs": { "session/setApprovalMode": 1500 } });
    for stop in [false, true] {
        let fixture = Fixture::new(slow.clone());
        let handle = fixture.start(RuntimeMode::Auto).await;
        let loose = settings(RuntimeMode::Auto);
        let strict = settings(RuntimeMode::ApprovalRequired);
        let change = handle.session.set_config(&strict);
        let start = async {
            wait_for(&fixture, "session/setApprovalMode").await;
            let began = std::time::Instant::now();
            let started = handle.session.start_turn(input("go"), &loose).await;
            (started, began.elapsed())
        };
        let stopped = async {
            while stop && !handle.session.has_pending_background_work() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if stop {
                handle.session.interrupt("").await.unwrap();
            }
        };
        let (changed, (started, took), ()) = tokio::join!(change, start, stopped);
        changed.unwrap();
        assert!(
            matches!(started, TurnStartResult::Declined { .. }),
            "{started:?}"
        );
        assert!(
            !stop || took < Duration::from_millis(1000),
            "a stop does not wait: {took:?}"
        );
        assert_eq!(approval_modes(&fixture), ["promptUnmatched"]);
        assert!(fixture.frames("turn/start").is_empty());
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_continuation_that_overlaps_a_change_never_undoes_it() {
    let fixture = Fixture::new(json!({
        "delayMs": { "session/setApprovalMode": 500 },
        "after": { "turn/start": [[completed(), frame("turn/started", json!({ "turnId": "wake" }))]] },
    }));
    let mut handle = fixture.start(RuntimeMode::Auto).await;
    start_turn(&handle, "go", RuntimeMode::Auto).await;
    let offered = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = offered.last() else {
        unreachable!()
    };
    let loose = settings(RuntimeMode::Auto);
    let strict = settings(RuntimeMode::ApprovalRequired);
    let resume = async {
        wait_for(&fixture, "session/setApprovalMode").await;
        handle.session.start_continuation(key, vec![], &loose).await
    };
    let (changed, resumed) = tokio::join!(handle.session.set_config(&strict), resume);
    changed.unwrap();
    assert!(
        matches!(resumed, TurnStartResult::Declined { .. }),
        "{resumed:?}"
    );
    assert_eq!(approval_modes(&fixture), ["promptUnmatched"]);
    // The offer stays, and runs in the thread's mode.
    let again = handle
        .session
        .start_continuation(key, vec![], &strict)
        .await;
    assert!(
        matches!(again, TurnStartResult::Accepted { .. }),
        "{again:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_abandoned_change_leaves_the_mode_and_model_to_be_set_again() {
    let fixture = Fixture::new(json!({ "delayMs": {
        "session/setApprovalMode": 300, "session/setModel": 300,
    } }));
    let handle = fixture.start(RuntimeMode::ApprovalRequired).await;
    let abandon = async |settings: TurnSettings, method: &str| {
        tokio::select! {
            changed = handle.session.set_config(&settings) => panic!("too early: {changed:?}"),
            () = wait_for(&fixture, method) => {}
        }
    };
    abandon(settings(RuntimeMode::Auto), "session/setApprovalMode").await;
    let mut other = settings(RuntimeMode::ApprovalRequired);
    other.model_selection = model("muse-b");
    abandon(other, "session/setModel").await;
    // Muse applies both late. The thread's own settings still win.
    start_turn(&handle, "go", RuntimeMode::ApprovalRequired).await;
    assert_eq!(approval_modes(&fixture), ["onRequest", "promptUnmatched"]);
    let models: Vec<_> = fixture
        .frames("session/setModel")
        .iter()
        .map(|params| params["model"]["modelId"].clone())
        .collect();
    assert_eq!(models, ["muse-b", "muse-a"]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_continuation_waiting_for_its_mode_can_be_stopped() {
    let fixture = Fixture::new(json!({
        "delayMs": { "session/setApprovalMode": 1500 },
        "after": { "turn/start": [[completed(), frame("turn/started", json!({ "turnId": "wake" }))]] },
    }));
    let mut handle = fixture.start(RuntimeMode::Auto).await;
    start_turn(&handle, "go", RuntimeMode::Auto).await;
    let offered = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = offered.last() else {
        unreachable!()
    };
    let strict = settings(RuntimeMode::ApprovalRequired);
    let began = std::time::Instant::now();
    let (resumed, ()) = tokio::join!(
        handle.session.start_continuation(key, vec![], &strict),
        async {
            wait_for(&fixture, "session/setApprovalMode").await;
            handle.session.interrupt("").await.unwrap();
        }
    );
    assert!(
        matches!(resumed, TurnStartResult::Declined { .. }),
        "{resumed:?}"
    );
    assert!(
        began.elapsed() < Duration::from_millis(1000),
        "{:?}",
        began.elapsed()
    );
    // The offer is still there.
    let again = handle
        .session
        .start_continuation(key, vec![], &strict)
        .await;
    assert!(
        matches!(again, TurnStartResult::Accepted { .. }),
        "{again:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_start_waiting_for_its_model_can_be_stopped() {
    let fixture = Fixture::new(json!({ "delayMs": { "session/setModel": 1500 } }));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let mut other = settings(RuntimeMode::FullAccess);
    other.model_selection = model("muse-b");
    let began = std::time::Instant::now();
    let (started, ()) = tokio::join!(handle.session.start_turn(input("go"), &other), async {
        wait_for(&fixture, "session/setModel").await;
        handle.session.interrupt("").await.unwrap();
    });
    assert!(
        matches!(started, TurnStartResult::Declined { .. }),
        "{started:?}"
    );
    assert!(
        began.elapsed() < Duration::from_millis(1000),
        "{:?}",
        began.elapsed()
    );
    assert!(fixture.frames("turn/start").is_empty());
    // Muse may have applied it late, so the next start names its own model again.
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let models: Vec<_> = fixture
        .frames("session/setModel")
        .iter()
        .map(|params| params["model"]["modelId"].clone())
        .collect();
    assert_eq!(models, ["muse-b", "muse-a"]);
    handle.session.shutdown().await;
}

async fn wait_for(fixture: &Fixture, method: &str) {
    let seen = async {
        while fixture.frames(method).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, seen).await.unwrap();
}

#[tokio::test]
async fn a_resumed_session_on_another_model_is_moved_to_the_threads() {
    for known in [json!("muse-old"), Value::Null] {
        let fixture = Fixture::new(json!({ "results": { "session/resume": {
            "session": { "sessionId": "$sessionId", "modelId": known },
            "history": { "mode": "none", "noneReason": "excluded" },
        } } }));
        let mut spec = fixture.spec(RuntimeMode::FullAccess);
        spec.resume = Some(goat2_contracts::EngineRef {
            driver: EngineDriver::Muse,
            id: "old".into(),
        });
        let handle = MuseFactory::new().start(spec).await.unwrap();
        start_turn(&handle, "go", RuntimeMode::FullAccess).await;
        assert_eq!(
            fixture.frames("session/setModel")[0]["model"]["modelId"],
            "muse-a"
        );
        handle.session.shutdown().await;
    }
}
