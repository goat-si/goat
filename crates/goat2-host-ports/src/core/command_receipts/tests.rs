use super::*;

#[test]
fn issue_unknown_receipt_points_to_the_issue() {
    let error = unknown_pr_reply(&serde_json::json!({"type":"issue_write"})).unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(error.message.contains("issue"));
    assert!(!error.retryable);
}

#[test]
fn issue_capability_and_candidate_reads_do_not_reserve_write_receipts() {
    for input in [
        serde_json::json!({"kind":"capabilities"}),
        serde_json::json!({"kind":"candidates"}),
    ] {
        let mut frame = serde_json::json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","issue":{"host":"github.com","repository":"org/repo","number":1},"input":input});
        if frame["input"]["kind"] == "candidates" {
            frame["expectedAccountId"] = serde_json::json!("viewer-1");
        }
        let command: Command = serde_json::from_value(frame).unwrap();
        assert!(!is_durable_receipt_command(&command));
        assert!(!is_pr_write(&command));
    }
}
use crate::api::{CommandValue, Reason, command_error};
use crate::mcp::keys::KeyStore;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn git_pull_reservation_survives_restart_after_real_git_mutation() {
    use goat2_host_testkit as _;
    // Windows sets USERPROFILE, not HOME.
    let root = goat2_engine_api::install_lock::user_home()
        .expect("user home")
        .join(".cache/goat2/scratch/pr_host_methods/pull_receipts");
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    let source = root.join("source");
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    let data = root.join("data");
    for path in [&source, &repo, &remote, &data] {
        std::fs::create_dir_all(path).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let git = |cwd: &std::path::Path, args: &[&str]| {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let output = std::process::Command::new("git")
            .no_console_window()
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&remote, &["init", "--bare", "-q"]);
    git(&source, &["init", "-q"]);
    std::fs::write(source.join("file"), "before").unwrap();
    git(&source, &["add", "file"]);
    git(&source, &["commit", "-qm", "before"]);
    git(
        &source,
        &[
            "push",
            "-q",
            remote.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&repo, &["fetch", "-q", "origin"]);
    git(
        &repo,
        &["switch", "-q", "-c", "main", "--track", "origin/main"],
    );
    std::fs::write(source.join("file"), "after").unwrap();
    git(&source, &["commit", "-qam", "after"]);
    git(
        &source,
        &[
            "push",
            "-q",
            remote.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    let args = json!({"type":"git_pull", "cwd":repo, "threadId":"t"});
    let changed = json!({"type":"git_pull", "cwd":repo, "threadId":"other"});
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(&data, now_ms()).unwrap(),
    )));
    assert!(matches!(
        reserve_git_pull(&keys, "pull-request", &args)
            .await
            .unwrap(),
        CheckoutReservation::Fresh
    ));
    git(&repo, &["pull", "--ff-only", "-q"]);
    assert_eq!(std::fs::read_to_string(repo.join("file")).unwrap(), "after");
    drop(keys);
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(&data, now_ms()).unwrap(),
    )));
    assert!(matches!(
        reserve_git_pull(&keys, "pull-request", &changed)
            .await
            .unwrap(),
        CheckoutReservation::Conflict
    ));
    let CheckoutReservation::Replay(reply) = reserve_git_pull(&keys, "pull-request", &args)
        .await
        .unwrap()
    else {
        panic!("expected unknown pull outcome")
    };
    let error = reply.unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(!error.retryable);
    assert!(error.message.contains("Git pull"));
    keys.durable().unwrap().prune(i64::MAX - 1).unwrap();
    assert!(
        matches!(reserve_git_pull(&keys, "pull-request", &args).await.unwrap(), CheckoutReservation::Replay(found) if found.is_err())
    );
}

#[tokio::test]
async fn checkout_reservation_survives_restart_and_crash_after_git_mutation() {
    use goat2_host_testkit as _;
    let root = goat2_engine_api::install_lock::user_home()
        .expect("user home")
        .join(".cache/goat2/scratch/pr_host_methods/review_receipts");
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    let repo = root.join("repo");
    let data = root.join("data");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let git = |args: &[&str]| {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let output = std::process::Command::new("git")
            .no_console_window()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("file"), "before").unwrap();
    git(&["add", "file"]);
    git(&["commit", "-qm", "before"]);
    let args = json!({"type":"git_prepare_pull_request_thread", "cwd":repo, "reference":"7", "mode":"local"});
    let changed = json!({"type":"git_prepare_pull_request_thread", "cwd":repo, "reference":"8", "mode":"local"});
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(&data, now_ms()).unwrap(),
    )));
    assert!(matches!(
        reserve_checkout(&keys, "request", &args).await.unwrap(),
        CheckoutReservation::Fresh
    ));
    std::fs::write(repo.join("file"), "after").unwrap();
    git(&["commit", "-qam", "after"]);
    drop(keys);
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(&data, now_ms()).unwrap(),
    )));
    assert!(matches!(
        reserve_checkout(&keys, "request", &changed).await.unwrap(),
        CheckoutReservation::Conflict
    ));
    let CheckoutReservation::Replay(reply) =
        reserve_checkout(&keys, "request", &args).await.unwrap()
    else {
        panic!("expected unknown reservation")
    };
    let error = reply.unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(!error.retryable);
    assert_eq!(std::fs::read_to_string(repo.join("file")).unwrap(), "after");
    keys.durable().unwrap().prune(i64::MAX - 1).unwrap();
    assert!(
        matches!(reserve_checkout(&keys, "request", &args).await.unwrap(), CheckoutReservation::Replay(found) if found.is_err())
    );
    assert!(matches!(
        reserve_checkout(&keys, "completed", &args).await.unwrap(),
        CheckoutReservation::Fresh
    ));
    let reply: CommandReply = Ok(CommandValue {
        deduped: Some(true),
        ..Default::default()
    });
    finish_checkout(&keys, "completed", &args, reply.as_ref())
        .await
        .unwrap();
    drop(keys);
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(&data, now_ms()).unwrap(),
    )));
    assert!(
        matches!(reserve_checkout(&keys, "completed", &args).await.unwrap(), CheckoutReservation::Replay(found) if *found == reply)
    );
}

#[tokio::test]
async fn command_receipts_round_trip_conflict_expiry_and_memory() {
    let dir = crate::server::test_support::private_tempdir();
    let args = json!({"type":"stop_thread", "threadId":"thread"});
    let other = json!({"type":"stop_thread", "threadId":"other"});
    let reply: CommandReply = Ok(CommandValue {
        thread_id: Some("thread".into()),
        ..Default::default()
    });
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(dir.path(), now_ms()).unwrap(),
    )));
    record(&keys, "request", &args, &reply).await.unwrap();
    drop(keys);
    let store = Arc::new(KeyStore::open(dir.path(), now_ms()).unwrap());
    let keys = KeysHandle(Keys::Durable(store.clone()));
    match lookup(&keys, "request", &args).await.unwrap().unwrap() {
        Found::Replay(found) => assert_eq!(*found, reply),
        Found::Conflict => panic!("unexpected conflict"),
    }
    assert!(matches!(
        lookup(&keys, "request", &other).await.unwrap(),
        Some(Found::Conflict)
    ));
    let error: CommandReply = Err(command_error(Reason::InvalidRequest, "bad request"));
    record(&keys, "error", &args, &error).await.unwrap();
    assert!(
        matches!(lookup(&keys, "error", &args).await.unwrap(), Some(Found::Replay(found)) if *found == error)
    );
    store.prune(now_ms() + RETENTION_MS + 1).unwrap();
    assert!(lookup(&keys, "request", &args).await.unwrap().is_none());
    let memory = KeysHandle(Keys::Memory);
    record(&memory, "request", &args, &reply).await.unwrap();
    assert!(lookup(&memory, "request", &args).await.unwrap().is_none());
}

#[tokio::test]
async fn client_settings_reservation_fails_closed_after_restart() {
    let dir = crate::server::test_support::private_tempdir();
    let args = json!({"type":"client_settings_update","patch":{"onboardingCompletedAt":"2026-12-05T00:00:00Z"}});
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(dir.path(), now_ms()).unwrap(),
    )));
    assert!(matches!(
        reserve_client_settings(&keys, "settings-key", &args)
            .await
            .unwrap(),
        CheckoutReservation::Fresh
    ));
    drop(keys);
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(dir.path(), now_ms()).unwrap(),
    )));
    let CheckoutReservation::Replay(reply) = reserve_client_settings(&keys, "settings-key", &args)
        .await
        .unwrap()
    else {
        panic!("pending receipt must replay");
    };
    assert_eq!(reply.unwrap_err().reason, "unknown_outcome");
    let reply: CommandReply = Ok(CommandValue::default());
    finish_client_settings(&keys, "settings-key", &args, reply.as_ref())
        .await
        .unwrap();
    assert!(
        matches!(reserve_client_settings(&keys, "settings-key", &args).await.unwrap(), CheckoutReservation::Replay(found) if *found == reply)
    );
    assert!(matches!(
        reserve_client_settings(&keys, "settings-key", &json!({"different":true}))
            .await
            .unwrap(),
        CheckoutReservation::Conflict
    ));
}

/// New folder is a reserved write: the key is reserved before the folder is made, so a host that stops in between
/// answers an unknown outcome to the retry (the folder may have been moved away since) instead of making it again;
/// a finished receipt keeps no path, and its replay rebuilds the path from the retry's own arguments.
#[tokio::test]
async fn a_new_folder_is_reserved_before_it_is_made_and_its_receipt_keeps_no_path() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let open = || {
        KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )))
    };
    let made: Command = serde_json::from_value(json!({"type":"workspace_create_directory","reqId":"r","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a/b"})).unwrap();
    assert!(is_reserved_write(&made) && is_durable_receipt_command(&made));
    let stopped = json!({"type":"workspace_create_directory","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a/b"});
    let keys = open();
    assert!(
        reserve_pr_write(&keys, "stopped", &stopped)
            .await
            .unwrap()
            .is_none()
    );
    drop(keys);
    // The host stopped before it answered: the retry never runs the create again.
    let keys = open();
    let Some(Found::Replay(reply)) = reserve_pr_write(&keys, "stopped", &stopped).await.unwrap()
    else {
        panic!("the reservation answers the retry");
    };
    let error = (*reply).unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert_eq!(
        error.message,
        "The folder may have been made. Check the folder before trying again."
    );
    let (parent, full) = if cfg!(windows) {
        (r"C:\srv\", r"C:\srv\app")
    } else {
        ("/srv/", "/srv/app")
    };
    let browsed =
        json!({"type":"create_directory","clientRequestId":"b","parentPath":parent,"name":"app"});
    assert!(
        reserve_pr_write(&keys, "browsed", &browsed)
            .await
            .unwrap()
            .is_none()
    );
    let value = CommandValue {
        directory_created: Some(Box::new(goat2_contracts::browse::DirectoryBrowseEntry {
            name: "app".into(),
            full_path: full.into(),
        })),
        ..Default::default()
    };
    finish_pr_write(&keys, "browsed", &browsed, Ok(&value))
        .await
        .unwrap();
    let saved: String = keys
        .durable()
        .unwrap()
        .with_db(|db| {
            db.query_row(
                "SELECT reply FROM command_receipts WHERE reply LIKE '%directoryCreated%'",
                [],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert!(!saved.contains("srv") && !saved.contains("app"), "{saved}");
    let Some(Found::Replay(replayed)) = lookup(&keys, "browsed", &browsed).await.unwrap() else {
        panic!("the receipt answers the retry");
    };
    assert_eq!(
        (*replayed).unwrap().directory_created,
        value.directory_created
    );
}

#[test]
fn command_receipts_classification() {
    let checkout: Command = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"req", "clientRequestId":"key", "cwd":"/repo", "reference":"7", "mode":"local"})).unwrap();
    assert!(is_durable_receipt_command(&checkout));
    // New folder: a late repeat replays the first answer, never a second folder.
    for frame in [
        json!({"type":"workspace_create_directory","reqId":"r","clientRequestId":"k","cwd":"/repo","threadId":"t","relativePath":"a"}),
        json!({"type":"create_directory","reqId":"r","clientRequestId":"k","parentPath":"/repo","name":"a"}),
    ] {
        let command: Command = serde_json::from_value(frame).unwrap();
        assert!(is_durable_receipt_command(&command));
    }
    let common = || ("req".to_owned(), "key".to_owned(), "thread".into());
    let (req_id, client_request_id, thread_id) = common();
    assert!(is_durable_receipt_command(&Command::ForkThread {
        capabilities: None,
        req_id,
        client_request_id,
        thread_id,
        parent: None,
        run_id: None,
        title: None,
        worktree: None,
        machine: None
    }));
    let (req_id, client_request_id, _) = common();
    assert!(is_durable_receipt_command(&Command::CreateProject {
        req_id,
        client_request_id,
        title: serde_json::from_value(json!("project")).unwrap(),
        workspace_root: None,
        create_workspace_root_if_missing: None,
        default_model_selection: None,
        scripts: None,
        machine: None,
    }));
    let (req_id, client_request_id, thread_id) = common();
    assert!(is_durable_receipt_command(&Command::StopThread {
        machine: None,
        req_id,
        client_request_id,
        thread_id,
        expected_run_id: None,
    }));
    let (req_id, client_request_id, thread_id) = common();
    assert!(is_durable_receipt_command(&Command::PromoteToSteer {
        machine: None,
        req_id,
        client_request_id,
        thread_id,
        input_id: "input".into()
    }));
    let (req_id, client_request_id, thread_id) = common();
    assert!(!is_durable_receipt_command(&Command::StopAgents {
        machine: None,
        req_id,
        client_request_id,
        thread_id,
        targets: vec![]
    }));
    let (req_id, client_request_id, thread_id) = common();
    assert!(!is_durable_receipt_command(&Command::GetTurnItem {
        machine: None,
        req_id,
        client_request_id,
        thread_id,
        item_id: "item".into(),
        run_id: None
    }));
    let send: Command = serde_json::from_value(json!({"type":"send_input", "reqId":"req", "clientRequestId":"key", "threadId":"thread", "text":"hello", "mode":"followup"})).unwrap();
    assert!(!is_durable_receipt_command(&send));
}

#[tokio::test]
async fn reserve_raw_and_finalize_raw_fail_closed_and_replay_exact_value() {
    let unavailable = KeysHandle(Keys::Unavailable);
    assert!(
        reserve_raw(
            &unavailable,
            "k1",
            &json!({"a":1}),
            &json!({"pending":true})
        )
        .await
        .is_err()
    );
    assert!(
        finalize_raw(&unavailable, "k1", &json!({"a":1}), &json!({"ok":true}))
            .await
            .is_err()
    );

    let dir = crate::server::test_support::private_tempdir();
    let keys = KeysHandle(Keys::Durable(Arc::new(
        KeyStore::open(dir.path(), now_ms()).unwrap(),
    )));
    let args = json!({"type":"patch_provider_instance","instanceId":"codex","enabled":false});
    assert!(
        reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
            .await
            .unwrap()
            .is_none()
    );
    // Same key + same args while still pending -> Replay({"pending": true}).
    assert!(matches!(
        reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
            .await
            .unwrap(),
        Some(RawFound::Replay(v)) if v["pending"] == true
    ));
    // Same key + different args -> Conflict.
    assert!(matches!(
        reserve_raw(
            &keys,
            "k1",
            &json!({"type":"patch_provider_instance","instanceId":"codex","enabled":true}),
            &json!({"pending":true})
        )
        .await
        .unwrap(),
        Some(RawFound::Conflict)
    ));
    // Finalize -> subsequent reserve_raw replays finalized value.
    finalize_raw(
        &keys,
        "k1",
        &args,
        &json!({"outcome":"ok","enabled":false,"code_mode":"off"}),
    )
    .await
    .unwrap();
    assert!(matches!(
        reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
            .await
            .unwrap(),
        Some(RawFound::Replay(v)) if v["enabled"] == false && v["code_mode"] == "off"
    ));
}
