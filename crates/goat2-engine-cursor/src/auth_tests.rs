#![cfg(unix)]
use super::*;
use goat2_engine_api::LaunchSpec;
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt};

fn fake(script: &str) -> (tempfile::TempDir, ProviderTarget) {
    fake_program(&format!(
        r#"if [ "$1" = --version ]; then echo 'Cursor Agent 1.0'; exit 0; fi
{script}"#
    ))
}

fn fake_program(script: &str) -> (tempfile::TempDir, ProviderTarget) {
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
    let (_dir, target) = fake(
        "if [ \"$1\" = login ]; then echo https://cursor.com/login; elif [ \"$1\" = status ]; then echo 'Logged in as dev@example.com'; fi\nexit 0",
    );
    let auth = CursorAuth::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = auth.start(&target, None, tx).await.unwrap();
    assert_eq!(
        initial.authorization_url.as_deref(),
        Some("https://cursor.com/login")
    );
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Verifying);
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        auth.logout(&target).await.unwrap().phase,
        ProviderAuthPhase::Idle
    );
}

#[tokio::test]
async fn browser_login_fails_when_status_does_not_confirm_authentication() {
    let (_dir, target) = fake(
        "if [ \"$1\" = login ]; then echo https://cursor.com/login; elif [ \"$1\" = status ]; then echo 'Not logged in'; fi\nexit 0",
    );
    let auth = CursorAuth::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    auth.start(&target, None, tx).await.unwrap();
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Verifying);
    let end = rx.recv().await.unwrap();
    assert_eq!(end.phase, ProviderAuthPhase::Failed);
}

#[tokio::test]
async fn api_key_verifies_before_storing_and_managed_logout_forgets_it() {
    use std::sync::Mutex as StdMutex;
    #[derive(Default)]
    struct MemStore(StdMutex<BTreeMap<String, BTreeMap<String, String>>>);
    impl SignInEnvironmentStore for MemStore {
        fn store(&self, instance_id: &str, values: BTreeMap<String, String>) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(instance_id.to_owned(), values);
            Ok(())
        }
        fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .remove(instance_id)
                .map(|m| m.into_keys().collect())
                .unwrap_or_default())
        }
    }

    let (_dir, target) = fake(
        "if [ \"$1\" = status ]; then\n  if [ \"$CURSOR_API_KEY\" = \"valid_cursor_key\" ]; then echo 'Logged in as api@example.com'; exit 0; else echo 'Not logged in'; exit 1; fi\nfi\nexit 0",
    );
    let store = Arc::new(MemStore::default());
    let auth = CursorAuth::new();
    auth.set_environment_store(store.clone());

    // Invalid key must fail verification and NOT touch the store.
    let (tx1, _rx1) = mpsc::unbounded_channel();
    let start1 = auth
        .start(&target, Some(METHOD_API_KEY.into()), tx1)
        .await
        .unwrap();
    let bad = auth
        .respond(
            &target,
            start1.flow_id.as_deref().unwrap(),
            CREDENTIALS_INTERACTION_ID,
            ProviderAuthResponse::Credentials {
                values: [(API_KEY_FIELD.into(), "wrong_cursor_key".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(bad.phase, ProviderAuthPhase::Failed);
    assert!(store.0.lock().unwrap().is_empty());

    // Valid key verifies in-memory first, then persists, and logout forgets it cleanly.
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let start2 = auth
        .start(&target, Some(METHOD_API_KEY.into()), tx2)
        .await
        .unwrap();
    let good = auth
        .respond(
            &target,
            start2.flow_id.as_deref().unwrap(),
            CREDENTIALS_INTERACTION_ID,
            ProviderAuthResponse::Credentials {
                values: [(API_KEY_FIELD.into(), "valid_cursor_key".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(good.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        store.0.lock().unwrap()["cursor-test"]["CURSOR_API_KEY"],
        "valid_cursor_key"
    );
    let out = auth.logout(&target).await.unwrap();
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert!(store.0.lock().unwrap().is_empty());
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

#[tokio::test]
async fn browser_login_clears_legacy_stored_sign_in_after_success() {
    let data_dir = tempfile::tempdir().unwrap();
    let (_bin, target) = fake(
        "if [ \"$1\" = login ]; then echo https://cursor.com/login; elif [ \"$1\" = status ]; then echo 'Logged in as new@example.com'; fi\nexit 0",
    );
    let stored_path = crate::stored_sign_in::path(Some(data_dir.path()), &target).unwrap();
    std::fs::create_dir_all(stored_path.parent().unwrap()).unwrap();
    std::fs::write(
        &stored_path,
        r#"{"version":1,"backendUrl":"https://api2.cursor.sh","apiKey":"old_stored_account_a_key","createdAtMs":1700000000000}"#,
    )
    .unwrap();
    assert_eq!(
        crate::stored_sign_in::read_valid(&stored_path, None).map(|s| s.api_key),
        Some("old_stored_account_a_key".to_owned()),
        "fixture must be a valid v1 stored sign-in before browser login"
    );

    let shared_dir = Arc::new(OnceLock::new());
    let _ = shared_dir.set(data_dir.path().to_path_buf());
    let auth = CursorAuth::new().with_shared_data_dir(shared_dir);
    let (tx, mut rx) = mpsc::unbounded_channel();
    auth.start(&target, None, tx).await.unwrap();
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Verifying);
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Succeeded);
    assert!(
        !stored_path.exists() && crate::stored_sign_in::read_valid(&stored_path, None).is_none(),
        "successful browser sign-in must clear stale stored SDK sign-in"
    );
}

#[tokio::test]
async fn verify_status_times_out_when_grandchild_holds_stdout_open() {
    let dir = tempfile::tempdir().unwrap();
    let gc_pid_file = dir.path().join("gc.pid");
    let (_bin, target) = fake(&format!(
        "if [ \"$1\" = status ]; then\n  sh -c 'echo $$ > \"{gc}\"; exec sleep 30' &\n  while [ ! -s \"{gc}\" ]; do sleep 0.02; done\n  echo 'Logged in as dev@example.com'\n  exit 0\nfi\nexit 0",
        gc = gc_pid_file.display()
    ));
    let (_stop_tx, mut stop_rx) = oneshot::channel::<oneshot::Sender<()>>();
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        verify_cursor_status_with_timeout(
            &target,
            None,
            Duration::from_secs(2),
            Some(&mut stop_rx),
        ),
    )
    .await
    .expect("verify_cursor_status must bound stdout drain inside the timeout");
    assert!(matches!(outcome, VerifyOutcome::Failed));
    let gc_pid: u32 = std::fs::read_to_string(&gc_pid_file)
        .expect("grandchild must have started before parent exited")
        .trim()
        .parse()
        .expect("numeric grandchild pid");
    tokio::time::timeout(Duration::from_secs(5), async {
        while std::process::Command::new("kill")
            .args(["-0", &gc_pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            // discipline-allow: test-fixed-sleep poll interval inside a bounded wait for grandchild process-group reaping
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("verify_cursor_status timeout must kill the grandchild process group");
}

#[tokio::test]
async fn cancel_during_verifying_stops_status_check_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let status_started = dir.path().join("status_started");
    let (_bin, target) = fake(&format!(
        "if [ \"$1\" = login ]; then\n  echo https://cursor.com/login\n  exit 0\nelif [ \"$1\" = status ]; then\n  touch '{started}'\n  exec sleep 30\nfi\nexit 0",
        started = status_started.display()
    ));
    let auth = CursorAuth::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = auth.start(&target, None, tx).await.unwrap();
    let flow_id = initial.flow_id.clone().unwrap();
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Verifying);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !status_started.exists() {
            // discipline-allow: test-fixed-sleep poll interval inside a bounded wait for the child to prove its state
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fake cursor status process started");

    let cancelled = auth
        .cancel(&target, &flow_id)
        .await
        .expect("cancel during Verifying must succeed");
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Cancelled);
    assert!(rx.recv().await.is_none());
}

#[tokio::test]
async fn path_shims_verify_api_key_only_with_the_identified_agent() {
    let (first, mut target) = fake_program(
        r#"if [ -n "$CURSOR_API_KEY" ] || [ "$1" != --version ]; then
    echo leaked > "$0.leaked"
    exit 1
fi
echo 'foreign agent 9.8.7'"#,
    );
    let (last, _) = fake_program(
        r#"case "$1" in
    --version) [ -z "$CURSOR_API_KEY" ] || exit 1; echo 'Cursor Agent 1.0' ;;
    status) [ -n "$CURSOR_API_KEY" ] || exit 1; echo 'Logged in as user@example.test' ;;
esac"#,
    );
    let launch = target.launch.as_mut().unwrap();
    launch.binary = Some("agent".into());
    launch.env.insert(
        "PATH".into(),
        std::env::join_paths([first.path(), last.path()])
            .unwrap()
            .into_string()
            .unwrap(),
    );
    let verified = verify_cursor_status(&target, Some("fixture")).await;
    assert!(!first.path().join("agent.leaked").exists());
    assert!(verified);
}
