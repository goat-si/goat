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
