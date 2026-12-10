#![cfg(unix)]
use super::*;
use goat2_engine_api::LaunchSpec;
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt};

fn fake(script: &str) -> (tempfile::TempDir, ProviderTarget) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let target = ProviderTarget {
        instance_id: "cursor-test".into(),
        launch: Some(LaunchSpec {
            binary: Some(path),
            args: vec![],
            env: BTreeMap::new(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    (dir, target)
}
#[tokio::test]
async fn login_reports_success_and_logout() {
    let (_dir, target) =
        fake("if [ \"$1\" = login ]; then echo https://cursor.com/login; fi\nexit 0");
    let auth = CursorAuth::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = auth.start(&target, None, tx).await.unwrap();
    assert_eq!(
        initial.authorization_url.as_deref(),
        Some("https://cursor.com/login")
    );
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        auth.logout(&target).await.unwrap().phase,
        ProviderAuthPhase::Idle
    );
}
#[tokio::test]
async fn cancel_stops_started_flow_and_api_key_blocks_logout() {
    let (_dir, mut target) = fake("echo https://cursor.com/login\nexec cat");
    let auth = CursorAuth::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = auth.start(&target, None, tx).await.unwrap();
    assert_eq!(
        auth.cancel(&target, initial.flow_id.as_deref().unwrap())
            .await
            .unwrap()
            .phase,
        ProviderAuthPhase::Cancelled
    );
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Cancelled);
    assert!(rx.recv().await.is_none());
    target
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("CURSOR_API_KEY".into(), "secret".into());
    assert!(matches!(
        auth.logout(&target).await,
        Err(EngineError::NotAllowed(_))
    ));
}

#[tokio::test]
async fn replacing_flow_cancels_old_process_and_stream() {
    let (_dir, target) = fake("echo https://cursor.com/login\nexec cat");
    let auth = CursorAuth::new();
    let (old_tx, mut old_rx) = mpsc::unbounded_channel();
    let first = auth.start(&target, None, old_tx).await.unwrap();
    let (new_tx, mut new_rx) = mpsc::unbounded_channel();
    let second = auth.start(&target, None, new_tx).await.unwrap();
    assert_ne!(first.flow_id, second.flow_id);
    assert_eq!(
        old_rx.recv().await.unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
    assert!(old_rx.recv().await.is_none());
    auth.cancel(&target, second.flow_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(
        new_rx.recv().await.unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
}
