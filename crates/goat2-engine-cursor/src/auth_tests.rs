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

// The CLI exits on its own at the moment a cancel holds the flow table: stopping the flow must not
// wait on a task that is itself waiting for that table.
#[tokio::test]
async fn stopping_a_flow_whose_process_just_exited_does_not_hang() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let go = dir.path().join("go");
    let (_bin, target) = fake(&format!(
        "echo $$ > '{pid}'\necho https://cursor.com/login\nwhile [ ! -f '{go}' ]; do sleep 0.02; done\nexit 1",
        pid = pid_file.display(),
        go = go.display()
    ));
    let auth = CursorAuth::new();
    let (tx, _rx) = mpsc::unbounded_channel();
    auth.start(&target, None, tx).await.unwrap();
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(raw) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = raw.trim().parse::<u32>()
            {
                return pid;
            }
            // discipline-allow: test-fixed-sleep poll interval inside a bounded wait for the child to prove its state
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fake sign-in process starts");
    let mut active = auth.active.lock().await;
    std::fs::write(&go, b"").unwrap();
    // Reaped means the flow's task has seen the exit and now waits for the table we hold.
    tokio::time::timeout(Duration::from_secs(10), async {
        while std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            // discipline-allow: test-fixed-sleep poll interval inside a bounded wait for the child to prove its state
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fake sign-in process exits and is reaped");
    let flow = active.remove(&key(&target)).expect("flow still registered");
    tokio::time::timeout(Duration::from_secs(5), stop_flow(flow))
        .await
        .expect("stopping a finished flow returns at once");
}
